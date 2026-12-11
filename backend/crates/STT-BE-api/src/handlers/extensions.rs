// Author: ahura
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::json;
use stt_be_contracts::auth::{OrgDto, UpdateOrgSettingsRequest};
use stt_be_contracts::extensions::{
    JoinLiveSessionResponse, P2pRendezvousRequest, P2pRendezvousResponse,
};
use stt_be_domain::entities::{AuditLogEntry, MembershipStatus, Role};
use stt_be_domain::error::DomainError;
use stt_be_domain::ids::new_id;
use stt_be_domain::policy::require_org_admin;
use uuid::Uuid;

use crate::error::{ApiError, RequestId};
use crate::handlers::mappers::org_to_dto;
use crate::handlers::media::verify_asset_playback_access;
use crate::middleware::auth::AuthContext;
use crate::state::AppState;

/// Update organization feature settings such as enabling or disabling Phase 5 P2P delivery.
#[utoipa::path(
    patch,
    path = "/api/v1/organizations/{org_id}/settings",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    request_body = UpdateOrgSettingsRequest,
    responses(
        (status = 200, body = OrgDto),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
        (status = 404, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn update_org_settings(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Json(req): Json<UpdateOrgSettingsRequest>,
) -> Result<Json<OrgDto>, ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let updated = state
        .repo
        .set_org_p2p_enabled(org_id, req.p2p_enabled)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let audit = AuditLogEntry {
        id: new_id(),
        organization_id: Some(org_id),
        actor_user_id: Some(auth.user.id),
        action: "organization.settings_updated".to_owned(),
        target_type: "organization".to_owned(),
        target_id: Some(org_id),
        metadata_json: json!({ "p2p_enabled": updated.p2p_enabled }).to_string(),
        created_at: Utc::now(),
    };
    let _ = state.repo.append_audit_log(audit).await;

    Ok(Json(org_to_dto(&updated)))
}

/// Issue a short-lived P2P swarm rendezvous token when tenant-level P2P delivery is enabled.
#[utoipa::path(
    post,
    path = "/api/v1/p2p/rendezvous",
    request_body = P2pRendezvousRequest,
    responses(
        (status = 200, body = P2pRendezvousResponse),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
        (status = 422, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn p2p_rendezvous(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<P2pRendezvousRequest>,
) -> Result<Json<P2pRendezvousResponse>, ApiError> {
    let (asset, org) =
        verify_asset_playback_access(&state, &auth, req.asset_id, request_id).await?;

    if !org.p2p_enabled {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "FEATURE_DISABLED",
            "peer-assisted media delivery is disabled for this organization",
            request_id,
        ));
    }

    let expires_at = Utc::now() + Duration::minutes(10);
    let rendezvous_token = state.cdn_signer.sign_p2p_swarm_token(
        org.id,
        asset.id,
        asset.pipeline_version,
        auth.user.id,
        expires_at,
    );

    Ok(Json(P2pRendezvousResponse {
        asset_id: asset.id,
        version: asset.pipeline_version,
        swarm_id: format!("{}:{}:v{}", org.id, asset.id, asset.pipeline_version),
        rendezvous_token,
        tracker_url: "/api/v1/p2p/tracker".to_owned(),
        ice_servers: vec!["stun:stun.stt-be.local:3478".to_owned()],
        expires_at,
    }))
}

/// Issue a Phase 6 interactive live classroom participant grant through the SFU provider adapter.
#[utoipa::path(
    post,
    path = "/api/v1/live/sessions/{session_id}/join",
    params(("session_id" = Uuid, Path, description = "Live session ID")),
    responses(
        (status = 200, body = JoinLiveSessionResponse),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
        (status = 503, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn join_live_session(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(session_id): Path<Uuid>,
) -> Result<Json<JoinLiveSessionResponse>, ApiError> {
    let membership = auth
        .memberships
        .iter()
        .find(|m| m.status == MembershipStatus::Active)
        .ok_or_else(|| {
            ApiError::from_domain(
                DomainError::Forbidden("active organization membership required"),
                request_id,
            )
        })?;

    let participant_role = match membership.role {
        Role::Instructor | Role::OrgAdmin | Role::PlatformOperator => "host",
        Role::Learner | Role::Guardian => "viewer",
    };

    let grant = state
        .live_provider
        .mint_participant_grant(
            membership.organization_id,
            session_id,
            auth.user.id,
            participant_role,
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(JoinLiveSessionResponse {
        session_id,
        provider: grant.provider,
        room_name: grant.room_name,
        endpoint_url: grant.endpoint_url,
        participant_token: grant.participant_token,
        expires_at: grant.expires_at,
    }))
}
