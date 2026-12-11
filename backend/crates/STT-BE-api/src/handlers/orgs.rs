// Author: ahura
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use chrono::Utc;
use stt_be_contracts::auth::{
    CreateGuardianLinkRequest, CreateMembershipRequest, CreateOrgRequest, GuardianLinkDto,
    LearnerGuardianSummaryDto, MembershipDto, OrgDto, UpdateGuardianLinkStatusRequest,
    UpdateMembershipRoleRequest,
};
use stt_be_domain::entities::{
    AuditLogEntry, GuardianLink, GuardianLinkStatus, Membership, MembershipStatus, Organization,
    Role,
};
use stt_be_domain::error::DomainError;
use stt_be_domain::ids::new_id;
use stt_be_domain::policy::{
    require_guardian_access, require_org_admin, require_org_member, requires_session_revocation,
};
use uuid::Uuid;

use crate::error::{ApiError, RequestId};
use crate::handlers::mappers::{
    dto_to_guardian_status, dto_to_membership_status, dto_to_role, guardian_link_to_dto,
    membership_to_dto, org_to_dto, summary_to_dto,
};
use crate::middleware::auth::AuthContext;
use crate::state::AppState;

async fn write_org_audit(
    state: &AppState,
    org_id: Uuid,
    actor_user_id: Uuid,
    action: &str,
    target_type: &str,
    target_id: Uuid,
    metadata_json: String,
) {
    let entry = AuditLogEntry {
        id: new_id(),
        organization_id: Some(org_id),
        actor_user_id: Some(actor_user_id),
        action: action.to_owned(),
        target_type: target_type.to_owned(),
        target_id: Some(target_id),
        metadata_json,
        created_at: Utc::now(),
    };
    let _ = state.repo.append_audit_log(entry).await;
}

/// Create a new educational organization and enroll the caller as its initial OrgAdmin.
#[utoipa::path(
    post,
    path = "/api/v1/organizations",
    request_body = CreateOrgRequest,
    responses((status = 201, body = OrgDto))
)]
pub async fn create_organization(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<CreateOrgRequest>,
) -> Result<(StatusCode, Json<OrgDto>), ApiError> {
    let org = Organization::new_with_defaults(
        req.name,
        req.storage_quota_bytes,
        req.max_video_height,
        req.audit_retention_days,
    )
    .map_err(|e| ApiError::from_domain(e, request_id))?;

    let created = state
        .repo
        .create_organization(org)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let admin_membership = Membership {
        id: new_id(),
        organization_id: created.id,
        user_id: auth.user.id,
        role: Role::OrgAdmin,
        status: MembershipStatus::Active,
        created_at: Utc::now(),
    };
    state
        .repo
        .create_membership(admin_membership)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    write_org_audit(
        &state,
        created.id,
        auth.user.id,
        "org.created",
        "organization",
        created.id,
        "{}".to_owned(),
    )
    .await;

    Ok((StatusCode::CREATED, Json(org_to_dto(&created))))
}

/// Fetch organization metadata and quota status for an active tenant member.
#[utoipa::path(
    get,
    path = "/api/v1/organizations/{org_id}",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    responses(
        (status = 200, body = OrgDto),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn get_organization(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
) -> Result<Json<OrgDto>, ApiError> {
    require_org_member(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let org = state
        .repo
        .get_organization(org_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("organization"), request_id))?;

    Ok(Json(org_to_dto(&org)))
}

/// Grant a user an organization-scoped role membership within a tenant.
#[utoipa::path(
    post,
    path = "/api/v1/organizations/{org_id}/memberships",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    request_body = CreateMembershipRequest,
    responses((status = 201, body = MembershipDto))
)]
pub async fn create_membership(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Json(req): Json<CreateMembershipRequest>,
) -> Result<(StatusCode, Json<MembershipDto>), ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let membership = Membership {
        id: new_id(),
        organization_id: org_id,
        user_id: req.user_id,
        role: dto_to_role(req.role),
        status: MembershipStatus::Active,
        created_at: Utc::now(),
    };

    let created = state
        .repo
        .create_membership(membership)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    write_org_audit(
        &state,
        org_id,
        auth.user.id,
        "membership.created",
        "membership",
        created.id,
        format!(r#"{{"role":"{}"}}"#, created.role.as_str()),
    )
    .await;

    Ok((StatusCode::CREATED, Json(membership_to_dto(&created))))
}

/// Update a member role or status and evict active sessions on privilege downgrade.
#[utoipa::path(
    patch,
    path = "/api/v1/organizations/{org_id}/memberships/{membership_id}",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        ("membership_id" = Uuid, Path, description = "Membership ID")
    ),
    request_body = UpdateMembershipRoleRequest,
    responses((status = 200, body = MembershipDto))
)]
pub async fn update_membership(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path((org_id, membership_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<UpdateMembershipRoleRequest>,
) -> Result<Json<MembershipDto>, ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let current = state
        .repo
        .get_membership(org_id, membership_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("membership"), request_id))?;

    let new_role = dto_to_role(req.role);
    let new_status = dto_to_membership_status(req.status);
    let revoke_sessions =
        requires_session_revocation(current.role, current.status, new_role, new_status);

    let updated = state
        .repo
        .update_membership_role_and_status(
            org_id,
            membership_id,
            new_role,
            new_status,
            revoke_sessions,
            Utc::now(),
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    if revoke_sessions {
        state.ws_hub.evict_user(updated.user_id, Some(org_id));
    }

    write_org_audit(
        &state,
        org_id,
        auth.user.id,
        "membership.updated",
        "membership",
        updated.id,
        format!(
            r#"{{"role":"{}","status":"{}","sessions_revoked":{revoke_sessions}}}"#,
            updated.role.as_str(),
            updated.status.as_str()
        ),
    )
    .await;

    Ok(Json(membership_to_dto(&updated)))
}

/// Create a pending guardian-to-learner supervision link within an organization.
#[utoipa::path(
    post,
    path = "/api/v1/organizations/{org_id}/guardian-links",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    request_body = CreateGuardianLinkRequest,
    responses((status = 201, body = GuardianLinkDto))
)]
pub async fn create_guardian_link(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Json(req): Json<CreateGuardianLinkRequest>,
) -> Result<(StatusCode, Json<GuardianLinkDto>), ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let guardian_membership = state
        .repo
        .find_user_membership_in_org(org_id, req.guardian_user_id, Some(Role::Guardian))
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .filter(|m| m.status == MembershipStatus::Active)
        .ok_or_else(|| {
            ApiError::from_domain(
                DomainError::InvalidInput(
                    "guardian user lacks active guardian membership in org".into(),
                ),
                request_id,
            )
        })?;

    let learner_membership = state
        .repo
        .find_user_membership_in_org(org_id, req.learner_user_id, Some(Role::Learner))
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .filter(|m| m.status == MembershipStatus::Active)
        .ok_or_else(|| {
            ApiError::from_domain(
                DomainError::InvalidInput(
                    "learner user lacks active learner membership in org".into(),
                ),
                request_id,
            )
        })?;

    let link = GuardianLink {
        id: new_id(),
        organization_id: org_id,
        guardian_user_id: req.guardian_user_id,
        learner_user_id: req.learner_user_id,
        status: GuardianLinkStatus::Pending,
        updated_at: Utc::now(),
    };

    let created = state
        .repo
        .create_guardian_link(link, guardian_membership.id, learner_membership.id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    write_org_audit(
        &state,
        org_id,
        auth.user.id,
        "guardian_link.created",
        "guardian_link",
        created.id,
        "{}".to_owned(),
    )
    .await;

    Ok((StatusCode::CREATED, Json(guardian_link_to_dto(&created))))
}

/// Activate or revoke a guardian-to-learner supervision link.
#[utoipa::path(
    patch,
    path = "/api/v1/organizations/{org_id}/guardian-links/{link_id}",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        ("link_id" = Uuid, Path, description = "Guardian link ID")
    ),
    request_body = UpdateGuardianLinkStatusRequest,
    responses((status = 200, body = GuardianLinkDto))
)]
pub async fn update_guardian_link(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path((org_id, link_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<UpdateGuardianLinkStatusRequest>,
) -> Result<Json<GuardianLinkDto>, ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let status = dto_to_guardian_status(req.status);
    let updated = state
        .repo
        .update_guardian_link_status(org_id, link_id, status, Utc::now())
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    write_org_audit(
        &state,
        org_id,
        auth.user.id,
        "guardian_link.updated",
        "guardian_link",
        updated.id,
        format!(r#"{{"status":"{}"}}"#, updated.status.as_str()),
    )
    .await;

    Ok(Json(guardian_link_to_dto(&updated)))
}

/// Retrieve a redacted academic progress summary for a linked learner without chat transcripts.
#[utoipa::path(
    get,
    path = "/api/v1/organizations/{org_id}/guardian/learners/{learner_id}",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        ("learner_id" = Uuid, Path, description = "Learner user ID")
    ),
    responses(
        (status = 200, body = LearnerGuardianSummaryDto),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn get_learner_guardian_summary(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path((org_id, learner_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<LearnerGuardianSummaryDto>, ApiError> {
    let link = state
        .repo
        .find_guardian_link_for_pair(org_id, auth.user.id, learner_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    require_guardian_access(&auth.memberships, org_id, link.as_ref(), learner_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let mut summary = state
        .repo
        .get_learner_guardian_summary(org_id, learner_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("learner"), request_id))?;

    let (active_courses, active_titles) = state
        .edu_chat_repo
        .list_learner_active_class_titles(org_id, learner_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;
    summary.active_course_count = active_courses;
    summary.active_class_titles = active_titles;

    Ok(Json(summary_to_dto(summary)))
}
