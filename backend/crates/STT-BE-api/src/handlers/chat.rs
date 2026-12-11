// Author: ahura
use std::sync::Arc;

use axum::Json;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::Utc;
use stt_be_contracts::chat::{
    ChannelDto, CreateChannelRequest, EditMessageRequest, MessageDto, MessageHistoryQuery,
    ReadReceiptDto, SendMessageRequest, UpdateReadReceiptRequest,
};
use stt_be_domain::chat_rules::sanitize_message_body;
use stt_be_domain::entities::{MembershipStatus, Role};
use stt_be_domain::error::DomainError;
use stt_be_domain::media_fsm::AssetState;
use stt_be_domain::policy::{
    has_active_role, is_platform_operator, require_class_instructor_or_admin, require_org_admin,
    require_org_member,
};
use stt_be_infra::repos::education_chat::{ChannelRecord, ChannelVisibility};
use uuid::Uuid;

use crate::error::{ApiError, RequestId};
use crate::handlers::mappers::{
    channel_to_dto, dto_to_channel_visibility, message_to_dto, receipt_to_dto,
};
use crate::middleware::auth::{AuthContext, verify_origin_if_present};
use crate::state::AppState;
use crate::ws::run_channel_socket;

async fn authorize_channel_access(
    state: &AppState,
    auth: &AuthContext,
    channel: &ChannelRecord,
    request_id: Uuid,
) -> Result<(), ApiError> {
    require_org_member(&auth.memberships, channel.organization_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    if has_active_role(&auth.memberships, channel.organization_id, Role::OrgAdmin)
        || is_platform_operator(&auth.memberships)
    {
        return Ok(());
    }

    match channel.visibility {
        ChannelVisibility::OrgPublic => Ok(()),
        ChannelVisibility::Private => {
            let is_member = state
                .edu_chat_repo
                .is_channel_member(channel.id, auth.user.id)
                .await
                .map_err(|e| ApiError::from_infra(e, request_id))?;
            if is_member {
                Ok(())
            } else {
                Err(ApiError::from_domain(
                    DomainError::Forbidden("private channel membership required"),
                    request_id,
                ))
            }
        }
        ChannelVisibility::ClassScoped => {
            if state
                .edu_chat_repo
                .is_channel_member(channel.id, auth.user.id)
                .await
                .map_err(|e| ApiError::from_infra(e, request_id))?
            {
                return Ok(());
            }

            let Some(class_id) = channel.class_id else {
                return Err(ApiError::from_domain(
                    DomainError::Forbidden("channel class binding missing"),
                    request_id,
                ));
            };

            let cls = state
                .edu_chat_repo
                .get_class(channel.organization_id, class_id)
                .await
                .map_err(|e| ApiError::from_infra(e, request_id))?;
            let is_instructor = cls.is_some_and(|c| c.instructor_user_id == Some(auth.user.id))
                && has_active_role(&auth.memberships, channel.organization_id, Role::Instructor);
            if is_instructor {
                return Ok(());
            }

            let enrolled = state
                .edu_chat_repo
                .is_user_enrolled_active(channel.organization_id, class_id, auth.user.id)
                .await
                .map_err(|e| ApiError::from_infra(e, request_id))?;
            if enrolled
                && has_active_role(&auth.memberships, channel.organization_id, Role::Learner)
            {
                return Ok(());
            }

            Err(ApiError::from_domain(
                DomainError::Forbidden("class enrollment or assignment required"),
                request_id,
            ))
        }
    }
}

/// Create a durable real-time messaging channel scoped to an organization or class.
#[utoipa::path(
    post,
    path = "/api/v1/organizations/{org_id}/channels",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    request_body = CreateChannelRequest,
    responses((status = 201, body = ChannelDto))
)]
pub async fn create_channel(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Json(req): Json<CreateChannelRequest>,
) -> Result<(StatusCode, Json<ChannelDto>), ApiError> {
    let name = req.name.trim();
    if name.is_empty() || name.len() > 160 {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput("channel name must be between 1 and 160 characters".into()),
            request_id,
        ));
    }

    if let Some(class_id) = req.class_id {
        let cls = state
            .edu_chat_repo
            .get_class(org_id, class_id)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?
            .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("class"), request_id))?;
        let is_assigned = cls.instructor_user_id == Some(auth.user.id);
        require_class_instructor_or_admin(&auth.memberships, org_id, is_assigned)
            .map_err(|e| ApiError::from_domain(e, request_id))?;
    } else {
        require_org_admin(&auth.memberships, org_id)
            .map_err(|e| ApiError::from_domain(e, request_id))?;
    }

    let mut member_pairs = Vec::new();
    let mut candidate_users = req.member_user_ids;
    if !candidate_users.contains(&auth.user.id) {
        candidate_users.push(auth.user.id);
    }

    for uid in candidate_users {
        let mem = state
            .repo
            .find_user_membership_in_org(org_id, uid, None)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?
            .filter(|m| m.status == MembershipStatus::Active)
            .ok_or_else(|| {
                ApiError::from_domain(
                    DomainError::InvalidInput(
                        "all channel members must belong to organization".into(),
                    ),
                    request_id,
                )
            })?;
        member_pairs.push((uid, mem.id));
    }

    let channel = state
        .edu_chat_repo
        .create_channel(
            org_id,
            req.class_id,
            name,
            dto_to_channel_visibility(req.visibility),
            member_pairs,
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok((StatusCode::CREATED, Json(channel_to_dto(&channel))))
}

/// List durable messages in a channel using sequence cursor bounds.
#[utoipa::path(
    get,
    path = "/api/v1/channels/{channel_id}/messages",
    params(
        ("channel_id" = Uuid, Path, description = "Channel ID"),
        MessageHistoryQuery
    ),
    responses((status = 200, body = Vec<MessageDto>))
)]
pub async fn list_messages(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(channel_id): Path<Uuid>,
    Query(query): Query<MessageHistoryQuery>,
) -> Result<Json<Vec<MessageDto>>, ApiError> {
    let channel = state
        .edu_chat_repo
        .get_channel(channel_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("channel"), request_id))?;

    authorize_channel_access(&state, &auth, &channel, request_id).await?;

    let items = state
        .edu_chat_repo
        .list_messages(
            channel_id,
            query.before_seq,
            query.after_seq,
            query.limit.unwrap_or(50),
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(items.iter().map(message_to_dto).collect()))
}

/// Persist a sanitized message with monotonic per-channel sequence assignment and transactional outbox event.
#[utoipa::path(
    post,
    path = "/api/v1/channels/{channel_id}/messages",
    params(("channel_id" = Uuid, Path, description = "Channel ID")),
    request_body = SendMessageRequest,
    responses((status = 201, body = MessageDto))
)]
pub async fn send_message(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(channel_id): Path<Uuid>,
    Json(req): Json<SendMessageRequest>,
) -> Result<(StatusCode, Json<MessageDto>), ApiError> {
    let channel = state
        .edu_chat_repo
        .get_channel(channel_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("channel"), request_id))?;

    authorize_channel_access(&state, &auth, &channel, request_id).await?;

    let clean_body =
        sanitize_message_body(&req.body).map_err(|e| ApiError::from_domain(e, request_id))?;

    if let Some(asset_id) = req.attachment_asset_id {
        let asset = state
            .media_repo
            .get_asset_in_org(channel.organization_id, asset_id)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?
            .filter(|a| a.status == AssetState::Ready);
        if asset.is_none() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "ATTACHMENT_NOT_READY",
                "attachment must belong to this organization and pass security inspection",
                request_id,
            ));
        }
    }

    let msg = state
        .edu_chat_repo
        .append_message_with_outbox(
            channel.organization_id,
            channel_id,
            auth.user.id,
            &clean_body,
            req.attachment_asset_id,
            Utc::now(),
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok((StatusCode::CREATED, Json(message_to_dto(&msg))))
}

/// Edit an existing message using optimistic concurrency control on expected_version.
#[utoipa::path(
    patch,
    path = "/api/v1/messages/{message_id}",
    params(("message_id" = Uuid, Path, description = "Message ID")),
    request_body = EditMessageRequest,
    responses(
        (status = 200, body = MessageDto),
        (status = 409, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn edit_message(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(message_id): Path<Uuid>,
    Json(req): Json<EditMessageRequest>,
) -> Result<Json<MessageDto>, ApiError> {
    let existing = state
        .edu_chat_repo
        .get_message(message_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("message"), request_id))?;

    require_org_member(&auth.memberships, existing.organization_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let is_admin = has_active_role(&auth.memberships, existing.organization_id, Role::OrgAdmin)
        || is_platform_operator(&auth.memberships);

    let clean_body =
        sanitize_message_body(&req.body).map_err(|e| ApiError::from_domain(e, request_id))?;

    let updated = state
        .edu_chat_repo
        .edit_message_with_outbox(
            message_id,
            auth.user.id,
            is_admin,
            &clean_body,
            req.expected_version,
            Utc::now(),
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(message_to_dto(&updated)))
}

/// Soft-delete a message by its sender or an organization administrator and emit an outbox tombstone.
#[utoipa::path(
    delete,
    path = "/api/v1/messages/{message_id}",
    params(("message_id" = Uuid, Path, description = "Message ID")),
    responses((status = 200, body = MessageDto))
)]
pub async fn delete_message(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(message_id): Path<Uuid>,
) -> Result<Json<MessageDto>, ApiError> {
    let existing = state
        .edu_chat_repo
        .get_message(message_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("message"), request_id))?;

    require_org_member(&auth.memberships, existing.organization_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let is_admin = has_active_role(&auth.memberships, existing.organization_id, Role::OrgAdmin)
        || is_platform_operator(&auth.memberships);

    let deleted = state
        .edu_chat_repo
        .delete_message_with_outbox(message_id, auth.user.id, is_admin, Utc::now())
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(message_to_dto(&deleted)))
}

/// Advance the caller high-water read receipt sequence monotonically for a channel.
#[utoipa::path(
    put,
    path = "/api/v1/channels/{channel_id}/receipts",
    params(("channel_id" = Uuid, Path, description = "Channel ID")),
    request_body = UpdateReadReceiptRequest,
    responses((status = 200, body = ReadReceiptDto))
)]
pub async fn update_read_receipt(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(channel_id): Path<Uuid>,
    Json(req): Json<UpdateReadReceiptRequest>,
) -> Result<Json<ReadReceiptDto>, ApiError> {
    if req.last_read_seq < 0 {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput("last_read_seq cannot be negative".into()),
            request_id,
        ));
    }

    let channel = state
        .edu_chat_repo
        .get_channel(channel_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("channel"), request_id))?;

    authorize_channel_access(&state, &auth, &channel, request_id).await?;

    let receipt = state
        .edu_chat_repo
        .update_read_receipt_monotonic(channel_id, auth.user.id, req.last_read_seq, Utc::now())
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(receipt_to_dto(&receipt)))
}

pub async fn channel_ws(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    headers: HeaderMap,
    Path(channel_id): Path<Uuid>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    verify_origin_if_present(&headers, &state.security, request_id)?;

    let channel = state
        .edu_chat_repo
        .get_channel(channel_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("channel"), request_id))?;

    authorize_channel_access(&state, &auth, &channel, request_id).await?;

    let hub = Arc::clone(&state.ws_hub);
    let org_id = channel.organization_id;
    let user_id = auth.user.id;

    Ok(ws.on_upgrade(move |socket| run_channel_socket(socket, hub, org_id, channel_id, user_id)))
}
