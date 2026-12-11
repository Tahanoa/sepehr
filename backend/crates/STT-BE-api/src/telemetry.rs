// Author: ahura
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use axum::{
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::Utc;

use crate::state::AppState;

#[derive(Default)]
pub struct TelemetryMetrics {
    http_requests_total: AtomicU64,
    http_4xx_total: AtomicU64,
    http_5xx_total: AtomicU64,
    http_duration_ms_sum: AtomicU64,
    vod_uploads_initiated_total: AtomicU64,
    vod_playback_grants_total: AtomicU64,
    canary_triggers_total: AtomicU64,
}

impl TelemetryMetrics {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_http(&self, status: StatusCode, duration_ms: u64) {
        self.http_requests_total.fetch_add(1, Ordering::Relaxed);
        self.http_duration_ms_sum
            .fetch_add(duration_ms, Ordering::Relaxed);
        if status.is_client_error() {
            self.http_4xx_total.fetch_add(1, Ordering::Relaxed);
        } else if status.is_server_error() {
            self.http_5xx_total.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn inc_vod_uploads_initiated(&self) {
        self.vod_uploads_initiated_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_vod_playback_grants(&self) {
        self.vod_playback_grants_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_canary_triggers(&self) {
        self.canary_triggers_total.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn render_prometheus(
        &self,
        ws_active_connections: usize,
        outbox_unpublished_events: u64,
        outbox_oldest_age_ms: u64,
    ) -> String {
        let http_total = self.http_requests_total.load(Ordering::Relaxed);
        let http_4xx = self.http_4xx_total.load(Ordering::Relaxed);
        let http_5xx = self.http_5xx_total.load(Ordering::Relaxed);
        let http_dur = self.http_duration_ms_sum.load(Ordering::Relaxed);
        let vod_uploads = self.vod_uploads_initiated_total.load(Ordering::Relaxed);
        let vod_grants = self.vod_playback_grants_total.load(Ordering::Relaxed);
        let canary_hits = self.canary_triggers_total.load(Ordering::Relaxed);

        format!(
            "# HELP stt_be_http_requests_total Total HTTP requests handled by stt-be-api.\n\
# TYPE stt_be_http_requests_total counter\n\
stt_be_http_requests_total {http_total}\n\
# HELP stt_be_http_4xx_total Total HTTP 4xx client responses.\n\
# TYPE stt_be_http_4xx_total counter\n\
stt_be_http_4xx_total {http_4xx}\n\
# HELP stt_be_http_5xx_total Total HTTP 5xx server responses.\n\
# TYPE stt_be_http_5xx_total counter\n\
stt_be_http_5xx_total {http_5xx}\n\
# HELP stt_be_http_duration_ms_sum Cumulative HTTP handling duration in milliseconds.\n\
# TYPE stt_be_http_duration_ms_sum counter\n\
stt_be_http_duration_ms_sum {http_dur}\n\
# HELP stt_be_vod_uploads_initiated_total Total VOD upload sessions initiated.\n\
# TYPE stt_be_vod_uploads_initiated_total counter\n\
stt_be_vod_uploads_initiated_total {vod_uploads}\n\
# HELP stt_be_vod_playback_grants_total Total short-lived VOD playback cookie grants issued.\n\
# TYPE stt_be_vod_playback_grants_total counter\n\
stt_be_vod_playback_grants_total {vod_grants}\n\
# HELP stt_be_canary_triggers_total Total active-deception canary trap hits.\n\
# TYPE stt_be_canary_triggers_total counter\n\
stt_be_canary_triggers_total {canary_hits}\n\
# HELP stt_be_ws_active_connections Current count of active WebSocket channel connections.\n\
# TYPE stt_be_ws_active_connections gauge\n\
stt_be_ws_active_connections {ws_active_connections}\n\
# HELP stt_be_outbox_unpublished_events Count of unpublished real-time outbox events.\n\
# TYPE stt_be_outbox_unpublished_events gauge\n\
stt_be_outbox_unpublished_events {outbox_unpublished_events}\n\
# HELP stt_be_outbox_oldest_age_ms Age in milliseconds of the oldest unpublished outbox event.\n\
# TYPE stt_be_outbox_oldest_age_ms gauge\n\
stt_be_outbox_oldest_age_ms {outbox_oldest_age_ms}\n"
        )
    }
}

pub async fn metrics_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let start = Instant::now();
    let response = next.run(req).await;
    let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    state.metrics.record_http(response.status(), elapsed_ms);
    response
}

/// Prometheus text exposition endpoint reporting Golden Signals without PII or secrets.
pub async fn metrics_handler(State(state): State<AppState>) -> impl IntoResponse {
    let ws_active = state.ws_hub.active_connections();
    let (outbox_count, outbox_age_ms) = state
        .edu_chat_repo
        .outbox_backlog_stats(Utc::now())
        .await
        .unwrap_or((0, 0));

    let body = state
        .metrics
        .render_prometheus(ws_active, outbox_count, outbox_age_ms);

    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
        )],
        body,
    )
}
