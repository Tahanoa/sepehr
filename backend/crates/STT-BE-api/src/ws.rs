// Author: ahura
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use bytes::Bytes;
use chrono::Utc;
use dashmap::DashMap;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use stt_be_contracts::chat::WsEventEnvelope;
use stt_be_infra::error::InfraError;
use stt_be_infra::repos::education_chat::EducationChatRepository;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const CHANNEL_BROADCAST_CAPACITY: usize = 256;
const CLIENT_OUTBOUND_QUEUE_CAPACITY: usize = 128;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(25);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct ActiveWsHandle {
    org_id: Uuid,
    revoke_token: CancellationToken,
}

pub struct WsHub {
    channels: DashMap<Uuid, broadcast::Sender<Arc<String>>>,
    user_handles: DashMap<Uuid, Vec<ActiveWsHandle>>,
}

impl Default for WsHub {
    fn default() -> Self {
        Self::new()
    }
}

impl WsHub {
    #[must_use]
    pub fn new() -> Self {
        Self {
            channels: DashMap::new(),
            user_handles: DashMap::new(),
        }
    }

    pub fn publish_event(&self, envelope: &WsEventEnvelope) {
        let Some(sender) = self.channels.get(&envelope.channel_id) else {
            return;
        };
        if let Ok(json_text) = serde_json::to_string(envelope) {
            let _ = sender.send(Arc::new(json_text));
        }
    }

    pub fn publish_ephemeral_typing(&self, org_id: Uuid, channel_id: Uuid, user_id: Uuid) {
        let _ = org_id;
        let Some(sender) = self.channels.get(&channel_id) else {
            return;
        };
        let frame = json!({
            "version": 1,
            "event_id": stt_be_domain::ids::new_id(),
            "type": "presence.typing",
            "channel_id": channel_id,
            "seq": 0,
            "occurred_at": Utc::now(),
            "payload": {
                "user_id": user_id,
                "ttl_ms": 4000
            }
        });
        if let Ok(text) = serde_json::to_string(&frame) {
            let _ = sender.send(Arc::new(text));
        }
    }

    pub fn subscribe(&self, channel_id: Uuid) -> broadcast::Receiver<Arc<String>> {
        let sender = self
            .channels
            .entry(channel_id)
            .or_insert_with(|| broadcast::channel(CHANNEL_BROADCAST_CAPACITY).0);
        sender.subscribe()
    }

    fn register_connection(&self, user_id: Uuid, org_id: Uuid) -> CancellationToken {
        let token = CancellationToken::new();
        let mut entry = self.user_handles.entry(user_id).or_default();
        entry.retain(|h| !h.revoke_token.is_cancelled());
        entry.push(ActiveWsHandle {
            org_id,
            revoke_token: token.clone(),
        });
        token
    }

    /// Terminates active WebSocket subscriptions for a user immediately on logout or
    /// tenant membership revocation/downgrade (Blueprint Section 11).
    pub fn evict_user(&self, user_id: Uuid, org_id: Option<Uuid>) {
        if let Some(mut handles) = self.user_handles.get_mut(&user_id) {
            handles.retain(|h| {
                let should_revoke = org_id.is_none_or(|oid| h.org_id == oid);
                if should_revoke {
                    h.revoke_token.cancel();
                    false
                } else {
                    !h.revoke_token.is_cancelled()
                }
            });
        }
    }

    #[must_use]
    pub fn active_connections(&self) -> usize {
        self.user_handles
            .iter()
            .map(|entry| {
                entry
                    .value()
                    .iter()
                    .filter(|h| !h.revoke_token.is_cancelled())
                    .count()
            })
            .sum()
    }

    /// Terminates all active WebSocket streams across every organization immediately.
    pub fn evict_all(&self) {
        for mut entry in self.user_handles.iter_mut() {
            for handle in entry.value_mut().drain(..) {
                handle.revoke_token.cancel();
            }
        }
    }
}

#[derive(Deserialize)]
struct ClientWsInput {
    #[serde(rename = "type")]
    msg_type: String,
}

pub async fn run_channel_socket(
    socket: WebSocket,
    hub: Arc<WsHub>,
    org_id: Uuid,
    channel_id: Uuid,
    user_id: Uuid,
) {
    let revoke_token = hub.register_connection(user_id, org_id);
    let slow_token = CancellationToken::new();
    let mut rx_broadcast = hub.subscribe(channel_id);
    let (tx_out, mut rx_out) = mpsc::channel::<Arc<String>>(CLIENT_OUTBOUND_QUEUE_CAPACITY);

    let slow_flag = slow_token.clone();
    let rev_flag = revoke_token.clone();
    let forwarder = tokio::spawn(async move {
        loop {
            tokio::select! {
                () = rev_flag.cancelled() => break,
                () = slow_flag.cancelled() => break,
                msg = rx_broadcast.recv() => {
                    match msg {
                        Ok(frame) => {
                            if tx_out.try_send(frame).is_err() {
                                slow_flag.cancel();
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            slow_flag.cancel();
                            break;
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let (mut ws_sender, mut ws_receiver) = socket.split();
    let reader_stop = CancellationToken::new();
    let reader_stop_clone = reader_stop.clone();
    let hub_for_reader = Arc::clone(&hub);

    let mut reader = tokio::spawn(async move {
        while let Some(Ok(msg)) = ws_receiver.next().await {
            match msg {
                Message::Text(text) => {
                    if let Ok(parsed) = serde_json::from_str::<ClientWsInput>(&text)
                        && parsed.msg_type == "typing"
                    {
                        hub_for_reader.publish_ephemeral_typing(org_id, channel_id, user_id);
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        reader_stop_clone.cancel();
    });

    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.tick().await;
    let mut initiated_close = false;

    loop {
        tokio::select! {
            biased;
            () = revoke_token.cancelled() => {
                send_close_frame(&mut ws_sender, 4001, "SESSION_OR_MEMBERSHIP_REVOKED").await;
                initiated_close = true;
                break;
            }
            () = slow_token.cancelled() => {
                send_close_frame(&mut ws_sender, 4008, "SLOW_CONSUMER_RESYNC_REQUIRED").await;
                initiated_close = true;
                break;
            }
            () = reader_stop.cancelled() => {
                break;
            }
            _ = heartbeat.tick() => {
                if tokio::time::timeout(WRITE_TIMEOUT, ws_sender.send(Message::Ping(Bytes::new()))).await.is_err() {
                    break;
                }
            }
            maybe_frame = rx_out.recv() => {
                let Some(frame) = maybe_frame else { break; };
                if tokio::time::timeout(
                    WRITE_TIMEOUT,
                    ws_sender.send(Message::Text((*frame).clone().into())),
                ).await.is_err() {
                    break;
                }
            }
        }
    }

    revoke_token.cancel();
    forwarder.abort();
    if initiated_close {
        let _ = tokio::time::timeout(Duration::from_millis(500), &mut reader).await;
    }
    reader.abort();
}

async fn send_close_frame(
    ws_sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    code: u16,
    reason: &'static str,
) {
    let _ = tokio::time::timeout(WRITE_TIMEOUT, async {
        let _ = ws_sender
            .send(Message::Close(Some(CloseFrame {
                code,
                reason: reason.into(),
            })))
            .await;
        let _ = ws_sender.flush().await;
    })
    .await;
}

pub struct OutboxDispatcher;

impl OutboxDispatcher {
    pub async fn dispatch_batch(
        edu_repo: &dyn EducationChatRepository,
        ws_hub: &WsHub,
        limit: usize,
    ) -> Result<usize, InfraError> {
        let pending = edu_repo.claim_unpublished_outbox(limit).await?;
        if pending.is_empty() {
            return Ok(0);
        }

        let mut ids = Vec::with_capacity(pending.len());
        for ev in &pending {
            let envelope = WsEventEnvelope {
                version: 1,
                event_id: ev.id,
                event_type: ev.event_type.clone(),
                channel_id: ev.channel_id,
                seq: ev.seq,
                occurred_at: ev.created_at,
                payload: ev.payload.clone(),
            };
            ws_hub.publish_event(&envelope);
            ids.push(ev.id);
        }

        edu_repo.mark_outbox_published(&ids, Utc::now()).await?;
        Ok(ids.len())
    }
}
