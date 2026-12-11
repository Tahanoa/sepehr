// Author: ahura
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::json;
use stt_be_contracts::media::{
    AssetDto, CompleteUploadRequest, CompleteUploadResponse, InitiateUploadRequest,
    InitiateUploadResponse, JobStatusDto, LowBandwidthHintsDto, PlaybackAuthorizationResponse,
    UploadPartUrlDto,
};
use stt_be_domain::entities::{Organization, Role};
use stt_be_domain::error::DomainError;
use stt_be_domain::ids::new_id;
use stt_be_domain::media_fsm::AssetState;
use stt_be_domain::policy::{
    has_active_role, is_platform_operator, require_class_instructor_or_admin, require_org_admin,
    require_org_member,
};
use stt_be_infra::queue::{NewJob, QueueName};
use stt_be_infra::repos::media::{AssetRecord, NewAssetInput};
use uuid::Uuid;

use crate::error::{ApiError, RequestId};
use crate::handlers::mappers::{asset_to_dto, job_to_dto};
use crate::middleware::auth::AuthContext;
use crate::state::AppState;

pub const MEDIA_COOKIE_NAME: &str = "stt_be_media";

#[derive(Deserialize)]
pub struct UploadPartQuery {
    pub token: String,
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Initiate a multipart VOD asset upload after checking tenant role and reserving storage quota.
#[utoipa::path(
    post,
    path = "/api/v1/assets/uploads",
    request_body = InitiateUploadRequest,
    responses(
        (status = 201, body = InitiateUploadResponse),
        (status = 422, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn initiate_upload(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<InitiateUploadRequest>,
) -> Result<(StatusCode, Json<InitiateUploadResponse>), ApiError> {
    if req.filename.trim().is_empty()
        || req.size_bytes <= 0
        || !is_valid_sha256_hex(&req.sha256_hex)
    {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput(
                "valid filename, size_bytes > 0, and 64-char sha256_hex required".into(),
            ),
            request_id,
        ));
    }

    if let Some(class_id) = req.class_id {
        let cls = state
            .edu_chat_repo
            .get_class(req.organization_id, class_id)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?
            .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("class"), request_id))?;
        let is_assigned = cls.instructor_user_id == Some(auth.user.id);
        require_class_instructor_or_admin(&auth.memberships, req.organization_id, is_assigned)
            .map_err(|e| ApiError::from_domain(e, request_id))?;
    } else if !has_active_role(&auth.memberships, req.organization_id, Role::OrgAdmin)
        && !has_active_role(&auth.memberships, req.organization_id, Role::Instructor)
        && !is_platform_operator(&auth.memberships)
    {
        return Err(ApiError::from_domain(
            DomainError::Forbidden("instructor or admin role required to upload"),
            request_id,
        ));
    }

    state
        .repo
        .reserve_org_quota(req.organization_id, req.size_bytes)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let asset_id = new_id();
    let upload_id = new_id().to_string();
    let expires_at = Utc::now() + Duration::minutes(60);
    let part_count = req.part_count.unwrap_or(1).clamp(1, 64);
    let raw_object_key = format!("raw/{}/{}.bin", req.organization_id, asset_id);

    let input = NewAssetInput {
        id: asset_id,
        organization_id: req.organization_id,
        owner_user_id: auth.user.id,
        class_id: req.class_id,
        filename: req.filename.trim().to_owned(),
        declared_mime: req.content_type.trim().to_owned(),
        declared_size_bytes: req.size_bytes,
        expected_sha256: req.sha256_hex.to_lowercase(),
        raw_object_key,
        upload_id: upload_id.clone(),
        expires_upload_at: expires_at,
    };

    if let Err(err) = state.media_repo.create_uploading_asset(input).await {
        let _ = state
            .repo
            .release_org_quota(req.organization_id, req.size_bytes)
            .await;
        return Err(ApiError::from_infra(err, request_id));
    }

    let parts = (1..=part_count)
        .map(|part_number| {
            let token = state
                .cdn_signer
                .sign_upload_part(asset_id, part_number, expires_at);
            UploadPartUrlDto {
                part_number,
                upload_url: format!("/api/v1/assets/{asset_id}/parts/{part_number}?token={token}"),
            }
        })
        .collect();

    state.metrics.inc_vod_uploads_initiated();

    Ok((
        StatusCode::CREATED,
        Json(InitiateUploadResponse {
            asset_id,
            upload_id,
            parts,
            expires_at,
        }),
    ))
}

pub async fn upload_part(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Path((asset_id, part_number)): Path<(Uuid, u32)>,
    Query(query): Query<UploadPartQuery>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    if part_number == 0
        || !state
            .cdn_signer
            .verify_upload_part(asset_id, part_number, &query.token, Utc::now())
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCESS_DENIED",
            "invalid or expired upload part token",
            request_id,
        ));
    }

    let asset = state
        .media_repo
        .get_asset(asset_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("asset"), request_id))?;

    if asset.status != AssetState::Uploading {
        return Err(ApiError::from_domain(
            DomainError::Conflict("asset upload is no longer open"),
            request_id,
        ));
    }

    let part_key = format!(
        "raw/{}/{}/part_{part_number:06}",
        asset.organization_id, asset.id
    );
    state
        .storage
        .put_bytes(&part_key, body.to_vec())
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(StatusCode::NO_CONTENT)
}

/// Finalize a multipart VOD upload, assemble the raw object, and enqueue media inspection.
#[utoipa::path(
    post,
    path = "/api/v1/assets/{asset_id}/complete",
    params(("asset_id" = Uuid, Path, description = "Asset ID")),
    request_body = CompleteUploadRequest,
    responses((status = 200, body = CompleteUploadResponse))
)]
pub async fn complete_upload(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(asset_id): Path<Uuid>,
    Json(req): Json<CompleteUploadRequest>,
) -> Result<Json<CompleteUploadResponse>, ApiError> {
    let asset = state
        .media_repo
        .get_asset(asset_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("asset"), request_id))?;

    if asset.owner_user_id != auth.user.id {
        require_org_admin(&auth.memberships, asset.organization_id)
            .map_err(|e| ApiError::from_domain(e, request_id))?;
    }

    if asset.upload_id != req.upload_id {
        return Err(ApiError::from_domain(
            DomainError::Conflict("upload_id mismatch"),
            request_id,
        ));
    }

    let part_prefix = format!("raw/{}/{}/", asset.organization_id, asset.id);
    let part_keys = state
        .storage
        .list_prefix(&part_prefix)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;
    if part_keys.is_empty() {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput("no uploaded parts found for asset".into()),
            request_id,
        ));
    }

    let mut assembled = Vec::new();
    for key in &part_keys {
        let chunk = state
            .storage
            .get_bytes(key)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?;
        assembled.extend_from_slice(&chunk);
    }

    state
        .storage
        .put_bytes(&asset.raw_object_key, assembled)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;
    for key in &part_keys {
        let _ = state.storage.delete(key).await;
    }

    let updated = state
        .media_repo
        .transition_asset_status(asset.id, AssetState::Inspecting, Utc::now())
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let job = state
        .queue
        .enqueue(NewJob {
            queue: QueueName::MediaInspect,
            idempotency_key: format!("asset:{}:v{}:inspect", asset.id, asset.pipeline_version),
            payload: json!({
                "asset_id": asset.id,
                "organization_id": asset.organization_id,
                "actor_user_id": auth.user.id,
                "raw_key": asset.raw_object_key,
                "expected_sha256": req.sha256_hex.to_lowercase(),
                "pipeline_version": asset.pipeline_version
            }),
            max_attempts: 3,
        })
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(CompleteUploadResponse {
        asset_id: updated.id,
        status: crate::handlers::mappers::asset_state_to_dto(updated.status),
        inspect_job_id: job.id,
    }))
}

/// Inspect VOD asset processing metadata and lifecycle status for a tenant member.
#[utoipa::path(
    get,
    path = "/api/v1/assets/{asset_id}",
    params(("asset_id" = Uuid, Path, description = "Asset ID")),
    responses((status = 200, body = AssetDto))
)]
pub async fn get_asset(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(asset_id): Path<Uuid>,
) -> Result<Json<AssetDto>, ApiError> {
    let asset = state
        .media_repo
        .get_asset(asset_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("asset"), request_id))?;

    require_org_member(&auth.memberships, asset.organization_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    Ok(Json(asset_to_dto(&asset)))
}

pub(crate) async fn verify_asset_playback_access(
    state: &AppState,
    auth: &AuthContext,
    asset_id: Uuid,
    request_id: Uuid,
) -> Result<(AssetRecord, Organization), ApiError> {
    let asset = state
        .media_repo
        .get_asset(asset_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("asset"), request_id))?;

    require_org_member(&auth.memberships, asset.organization_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    if let Some(class_id) = asset.class_id
        && !has_active_role(&auth.memberships, asset.organization_id, Role::OrgAdmin)
        && !is_platform_operator(&auth.memberships)
    {
        let cls = state
            .edu_chat_repo
            .get_class(asset.organization_id, class_id)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?;
        let is_instructor = cls.is_some_and(|c| c.instructor_user_id == Some(auth.user.id))
            && has_active_role(&auth.memberships, asset.organization_id, Role::Instructor);
        let is_enrolled = state
            .edu_chat_repo
            .is_user_enrolled_active(asset.organization_id, class_id, auth.user.id)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?;
        if !is_instructor && !is_enrolled {
            return Err(ApiError::from_domain(
                DomainError::Forbidden("class access required for video playback"),
                request_id,
            ));
        }
    }

    if asset.status != AssetState::Ready {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ASSET_NOT_READY",
            "asset has not completed processing",
            request_id,
        ));
    }

    let org = state
        .repo
        .get_organization(asset.organization_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("organization"), request_id))?;

    Ok((asset, org))
}

/// Authorize short-lived path-scoped HLS playback and set the signed media edge cookie.
#[utoipa::path(
    get,
    path = "/api/v1/assets/{asset_id}/playback",
    params(("asset_id" = Uuid, Path, description = "Asset ID")),
    responses(
        (status = 200, body = PlaybackAuthorizationResponse),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
        (status = 422, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn authorize_playback(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    jar: CookieJar,
    Path(asset_id): Path<Uuid>,
) -> Result<(CookieJar, Json<PlaybackAuthorizationResponse>), ApiError> {
    let (asset, org) = verify_asset_playback_access(&state, &auth, asset_id, request_id).await?;

    let prefix = format!(
        "/media/{}/{}/{}/",
        asset.organization_id, asset.id, asset.pipeline_version
    );
    let expires_at = Utc::now() + Duration::minutes(15);
    let signed_token = state.cdn_signer.sign_path_prefix(&prefix, expires_at);

    let media_cookie = Cookie::build((MEDIA_COOKIE_NAME, signed_token))
        .path(prefix.clone())
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(state.security.cookie_secure)
        .build();

    let resp = PlaybackAuthorizationResponse {
        asset_id: asset.id,
        master_playlist_url: format!("{prefix}master.m3u8"),
        p2p_hashes_url: format!("{prefix}hashes.json"),
        p2p_enabled: org.p2p_enabled,
        low_bandwidth_hints: LowBandwidthHintsDto {
            audio_fallback_url: Some(format!("{prefix}audio_only/playlist.m3u8")),
            lowest_video_rendition: "144p".to_owned(),
            recommended_start_bandwidth_bps: 160_000,
            supports_byte_range: true,
            frag_timeout_ms: 20_000,
            target_segment_duration_secs: 2,
        },
        expires_at,
    };

    state.metrics.inc_vod_playback_grants();
    Ok((jar.add(media_cookie), Json(resp)))
}

fn parse_byte_range(range_header: &str, total_len: usize) -> Option<(usize, usize)> {
    let spec = range_header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || total_len == 0 {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    if start_s.is_empty() {
        let suffix_len = end_s.parse::<usize>().ok()?;
        if suffix_len == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix_len);
        return Some((start, total_len - 1));
    }
    let start = start_s.parse::<usize>().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        end_s.parse::<usize>().ok()?.min(total_len - 1)
    };
    if start > end {
        return None;
    }
    Some((start, end))
}

pub async fn serve_cdn_media(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    headers: HeaderMap,
    jar: CookieJar,
    Path((org_id, asset_id, version, rel_path)): Path<(Uuid, Uuid, u32, String)>,
) -> Result<Response, ApiError> {
    if rel_path.contains("..") || rel_path.starts_with('/') {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCESS_DENIED",
            "invalid media path",
            request_id,
        ));
    }

    let Some(cookie) = jar.get(MEDIA_COOKIE_NAME) else {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCESS_DENIED",
            "missing media authorization cookie",
            request_id,
        ));
    };

    let request_path = format!("/media/{org_id}/{asset_id}/{version}/{rel_path}");
    if !state
        .cdn_signer
        .verify_request_path(cookie.value(), &request_path, Utc::now())
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCESS_DENIED",
            "expired or unauthorized media cookie",
            request_id,
        ));
    }

    let object_key = format!("published/{org_id}/{asset_id}/{version}/{rel_path}");
    let raw_vec =
        state.storage.get_bytes(&object_key).await.map_err(|_| {
            ApiError::from_domain(DomainError::NotFound("media segment"), request_id)
        })?;
    let payload = Bytes::from(raw_vec);
    let total_len = payload.len();
    let etag_str = format!("\"{}\"", blake3::hash(&payload).to_hex());

    let is_immutable_segment = rel_path.ends_with(".m4s") || rel_path.ends_with(".mp4");
    let cache_control = if is_immutable_segment {
        "private, max-age=31536000, immutable"
    } else {
        "private, max-age=60, stale-while-revalidate=300"
    };

    if let Some(inm) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        && inm.trim() == etag_str
    {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(etag_val) = HeaderValue::from_str(&etag_str) {
            resp.headers_mut().insert(header::ETAG, etag_val);
        }
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        );
        return Ok(resp);
    }

    let content_type = if rel_path.ends_with(".m3u8") {
        "application/vnd.apple.mpegurl"
    } else if is_immutable_segment {
        "video/iso.segment"
    } else if rel_path.ends_with(".json") {
        "application/json"
    } else {
        "application/octet-stream"
    };

    if let Some(range_hdr) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let Some((start, end)) = parse_byte_range(range_hdr, total_len) else {
            let mut not_sat = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total_len}")) {
                not_sat.headers_mut().insert(header::CONTENT_RANGE, cr);
            }
            return Ok(not_sat);
        };
        let slice = payload.slice(start..=end);
        let mut response = (StatusCode::PARTIAL_CONTENT, slice).into_response();
        let h = response.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        );
        if let Ok(etag_val) = HeaderValue::from_str(&etag_str) {
            h.insert(header::ETAG, etag_val);
        }
        if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total_len}")) {
            h.insert(header::CONTENT_RANGE, cr);
        }
        return Ok(response);
    }

    let mut response = (StatusCode::OK, payload).into_response();
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if let Ok(etag_val) = HeaderValue::from_str(&etag_str) {
        h.insert(header::ETAG, etag_val);
    }
    Ok(response)
}

/// Query the current status of an asynchronous media or maintenance background job.
#[utoipa::path(
    get,
    path = "/api/v1/jobs/{job_id}",
    params(("job_id" = Uuid, Path, description = "Job ID")),
    responses(
        (status = 200, body = JobStatusDto),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn get_job_status(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(job_id): Path<Uuid>,
) -> Result<Json<JobStatusDto>, ApiError> {
    let job = state
        .queue
        .get_job(job_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("job"), request_id))?;

    let actor_ok = job.payload["actor_user_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .is_some_and(|uid| uid == auth.user.id);
    let org_admin_ok = job.payload["organization_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .is_some_and(|oid| require_org_admin(&auth.memberships, oid).is_ok());

    if !actor_ok && !org_admin_ok {
        return Err(ApiError::from_domain(
            DomainError::Forbidden("job ownership or org admin role required"),
            request_id,
        ));
    }

    Ok(Json(job_to_dto(&job)))
}
