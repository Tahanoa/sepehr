// Author: ahura
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::http::header::{AUTHORIZATION, COOKIE, SET_COOKIE};
use axum::middleware::{from_fn, from_fn_with_state};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::sensitive_headers::SetSensitiveHeadersLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;

use crate::handlers::{auth, chat, education, extensions, health, media, orgs, seo};
use crate::middleware::auth::require_auth_and_csrf;
use crate::middleware::fortress::fortress_shield_middleware;
use crate::middleware::idempotency::idempotency_middleware;
use crate::middleware::request_id::request_id_middleware;
use crate::middleware::security_headers::security_headers_middleware;
use crate::openapi::ApiDoc;
use crate::state::AppState;
use crate::telemetry::{metrics_handler, metrics_middleware};

async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

pub fn build_router(state: AppState) -> Router {
    let protected = Router::new()
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/logout-all", post(auth::logout_all))
        .route("/api/v1/auth/tokens/exchange", post(auth::exchange_tokens))
        .route("/api/v1/system/lockdown", post(auth::set_system_lockdown))
        .route("/api/v1/me", get(auth::me))
        .route("/api/v1/organizations", post(orgs::create_organization))
        .route(
            "/api/v1/organizations/{org_id}",
            get(orgs::get_organization),
        )
        .route(
            "/api/v1/organizations/{org_id}/seo",
            put(seo::update_org_seo),
        )
        .route(
            "/api/v1/organizations/{org_id}/courses/{course_id}/seo",
            put(seo::update_course_seo),
        )
        .route(
            "/api/v1/organizations/{org_id}/memberships",
            post(orgs::create_membership),
        )
        .route(
            "/api/v1/organizations/{org_id}/memberships/{membership_id}",
            patch(orgs::update_membership),
        )
        .route(
            "/api/v1/organizations/{org_id}/guardian-links",
            post(orgs::create_guardian_link),
        )
        .route(
            "/api/v1/organizations/{org_id}/guardian-links/{link_id}",
            patch(orgs::update_guardian_link),
        )
        .route(
            "/api/v1/organizations/{org_id}/guardian/learners/{learner_id}",
            get(orgs::get_learner_guardian_summary),
        )
        .route(
            "/api/v1/organizations/{org_id}/courses",
            post(education::create_course).get(education::list_courses),
        )
        .route(
            "/api/v1/organizations/{org_id}/classes",
            post(education::create_class).get(education::list_classes),
        )
        .route(
            "/api/v1/organizations/{org_id}/classes/{class_id}/enrollments",
            post(education::create_enrollment),
        )
        .route(
            "/api/v1/organizations/{org_id}/channels",
            post(chat::create_channel),
        )
        .route(
            "/api/v1/channels/{channel_id}/messages",
            get(chat::list_messages).post(chat::send_message),
        )
        .route(
            "/api/v1/messages/{message_id}",
            patch(chat::edit_message).delete(chat::delete_message),
        )
        .route(
            "/api/v1/channels/{channel_id}/receipts",
            put(chat::update_read_receipt),
        )
        .route("/api/v1/channels/{channel_id}/ws", get(chat::channel_ws))
        .route("/api/v1/assets/uploads", post(media::initiate_upload))
        .route("/api/v1/assets/{asset_id}", get(media::get_asset))
        .route(
            "/api/v1/assets/{asset_id}/complete",
            post(media::complete_upload),
        )
        .route(
            "/api/v1/assets/{asset_id}/playback",
            get(media::authorize_playback),
        )
        .route("/api/v1/jobs/{job_id}", get(media::get_job_status))
        .route(
            "/api/v1/organizations/{org_id}/settings",
            patch(extensions::update_org_settings),
        )
        .route("/api/v1/p2p/rendezvous", post(extensions::p2p_rendezvous))
        .route(
            "/api/v1/live/sessions/{session_id}/join",
            post(extensions::join_live_session),
        )
        .route_layer(from_fn_with_state(state.clone(), idempotency_middleware))
        .route_layer(from_fn_with_state(state.clone(), require_auth_and_csrf))
        .layer(RequestBodyLimitLayer::new(2 * 1024 * 1024));

    let public_json = Router::new()
        .route("/health/live", get(health::liveness))
        .route("/health/ready", get(health::readiness))
        .route("/metrics", get(metrics_handler))
        .route("/robots.txt", get(seo::robots_txt))
        .route("/sitemap.xml", get(seo::sitemap_xml))
        .route("/.well-known/security.txt", get(seo::security_txt))
        .route(
            "/api/v1/public/seo/organizations/{org_id}",
            get(seo::get_public_org_seo),
        )
        .route(
            "/api/v1/public/seo/organizations/{org_id}/courses/{course_id}",
            get(seo::get_public_course_seo),
        )
        .route("/api/v1/openapi.json", get(openapi_json))
        .route("/api/v1/auth/pow-challenge", get(auth::pow_challenge))
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/tokens/refresh", post(auth::refresh_tokens))
        .layer(RequestBodyLimitLayer::new(2 * 1024 * 1024));

    let media_edge_and_uploads = Router::new()
        .route(
            "/api/v1/assets/{asset_id}/parts/{part_number}",
            put(media::upload_part),
        )
        .route(
            "/media/{org_id}/{asset_id}/{version}/{*rel_path}",
            get(media::serve_cdn_media),
        )
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(RequestBodyLimitLayer::new(64 * 1024 * 1024));

    let compression_predicate = SizeAbove::new(64)
        .and(NotForContentType::const_new("video/iso.segment"))
        .and(NotForContentType::IMAGES);

    Router::new()
        .merge(public_json)
        .merge(protected)
        .merge(media_edge_and_uploads)
        .with_state(state.clone())
        .layer(
            CompressionLayer::new()
                .br(true)
                .gzip(true)
                .compress_when(compression_predicate),
        )
        .layer(from_fn_with_state(
            state.clone(),
            fortress_shield_middleware,
        ))
        .layer(from_fn_with_state(
            state.clone(),
            security_headers_middleware,
        ))
        .layer(from_fn_with_state(state, metrics_middleware))
        .layer(TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(SetSensitiveHeadersLayer::new([
            AUTHORIZATION,
            COOKIE,
            SET_COOKIE,
        ]))
        .layer(TraceLayer::new_for_http())
        .layer(from_fn(request_id_middleware))
}
