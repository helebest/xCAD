use crate::auth::{
    extract_bearer_token, resolve_open_identity, sanitize_display_name, verify_bearer_claims,
    AuthMode, Capability, SessionIdentity,
};
use crate::{is_request_origin_allowed, now_epoch_ms, AppState};
use axum::{
    extract::{
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, Notify};
use uuid::Uuid;
use xcad_storage::normalize_layout_name;

/// Hard per-frame and per-message WebSocket payload cap (`64 KiB`).
pub const WS_MAX_FRAME_BYTES: usize = 64 * 1024;
/// Maximum duration allowed for the initial `hello` authentication frame.
pub const HELLO_AUTH_TIMEOUT: Duration = Duration::from_secs(5);
/// WebSocket application close code for unauthorized, expired, or out-of-scope sessions.
pub const WS_CLOSE_UNAUTHORIZED: u16 = 4401;

const ROOM_BROADCAST_CAPACITY: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceUser {
    pub client_id: String,
    pub sub: String,
    pub display_name: String,
    pub role_label: Option<String>,
}

#[derive(Clone, Debug)]
struct RoomBroadcast {
    exclude_client_id: Option<String>,
    payload: String,
}

struct RoomEntry {
    tx: broadcast::Sender<RoomBroadcast>,
    members: HashMap<String, PresenceUser>,
}

/// Shared room registry for `/ws/v1/collab` real-time collaboration and REST mutation broadcasts.
pub struct CollabHub {
    rooms: Mutex<HashMap<(String, String), RoomEntry>>,
    clock_notify: Arc<Notify>,
}

impl Default for CollabHub {
    fn default() -> Self {
        Self::new()
    }
}

impl CollabHub {
    #[must_use]
    pub fn new() -> Self {
        Self {
            rooms: Mutex::new(HashMap::new()),
            clock_notify: Arc::new(Notify::new()),
        }
    }

    /// Wakes active WebSocket expiry monitors (used by deterministic clock-injection tests).
    pub fn notify_clock_tick(&self) {
        self.clock_notify.notify_waiters();
    }

    /// Broadcasts a JSON event to all subscribers currently in `(doc_id, layout_name)`.
    /// Any payload exceeding `WS_MAX_FRAME_BYTES` (`64 KiB`) is replaced by a bounded
    /// `resync_required` signal so oversized mutations never disconnect peers.
    pub fn broadcast_room_event(&self, doc_id: &str, layout_name: &str, event: &Value) {
        self.broadcast_room_event_excluding(doc_id, layout_name, None, event);
    }

    fn broadcast_room_event_excluding(
        &self,
        doc_id: &str,
        layout_name: &str,
        exclude_client_id: Option<String>,
        event: &Value,
    ) {
        let norm_layout = normalize_layout_name(layout_name);
        let Ok(mut payload) = serde_json::to_string(event) else {
            return;
        };
        let mut effective_exclude = exclude_client_id;
        if payload.len() > WS_MAX_FRAME_BYTES {
            let Ok(fallback) = serde_json::to_string(&json!({
                "type": "resync_required",
                "docId": doc_id,
                "layoutName": norm_layout,
            })) else {
                return;
            };
            payload = fallback;
            effective_exclude = None;
        }
        let tx = {
            let Ok(guard) = self.rooms.lock() else {
                return;
            };
            guard
                .get(&(doc_id.to_string(), norm_layout))
                .map(|r| r.tx.clone())
        };
        if let Some(tx) = tx {
            let _ = tx.send(RoomBroadcast {
                exclude_client_id: effective_exclude,
                payload,
            });
        }
    }

    /// Broadcasts a document-wide JSON event (e.g. `revision.uploaded`) to every active layout room
    /// of `doc_id`, enforcing the `WS_MAX_FRAME_BYTES` cap with `resync_required` fallback.
    pub fn broadcast_doc_event(&self, doc_id: &str, event: &Value) {
        let Ok(payload) = serde_json::to_string(event) else {
            return;
        };
        let oversized = payload.len() > WS_MAX_FRAME_BYTES;
        let targets: Vec<(String, broadcast::Sender<RoomBroadcast>)> = {
            let Ok(guard) = self.rooms.lock() else {
                return;
            };
            guard
                .iter()
                .filter(|((d, _), _)| d == doc_id)
                .map(|((_, layout), entry)| (layout.clone(), entry.tx.clone()))
                .collect()
        };
        for (layout_name, tx) in targets {
            let msg = if oversized {
                match serde_json::to_string(&json!({
                    "type": "resync_required",
                    "docId": doc_id,
                    "layoutName": layout_name,
                })) {
                    Ok(s) => s,
                    Err(_) => continue,
                }
            } else {
                payload.clone()
            };
            let _ = tx.send(RoomBroadcast {
                exclude_client_id: None,
                payload: msg,
            });
        }
    }

    fn join_room(
        &self,
        doc_id: &str,
        layout_name: &str,
        user: PresenceUser,
    ) -> (
        broadcast::Sender<RoomBroadcast>,
        broadcast::Receiver<RoomBroadcast>,
        String,
        Vec<PresenceUser>,
    ) {
        let norm = normalize_layout_name(layout_name);
        let key = (doc_id.to_string(), norm.clone());
        let mut guard = self.rooms.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(key).or_insert_with(|| {
            let (tx, _) = broadcast::channel(ROOM_BROADCAST_CAPACITY);
            RoomEntry {
                tx,
                members: HashMap::new(),
            }
        });
        entry.members.insert(user.client_id.clone(), user);
        let users: Vec<PresenceUser> = entry.members.values().cloned().collect();
        let rx = entry.tx.subscribe();
        (entry.tx.clone(), rx, norm, users)
    }

    fn leave_room(&self, doc_id: &str, norm_layout: &str, client_id: &str) {
        let leave_tx = {
            let mut guard = self.rooms.lock().unwrap_or_else(|e| e.into_inner());
            let key = (doc_id.to_string(), norm_layout.to_string());
            if let Some(entry) = guard.get_mut(&key) {
                entry.members.remove(client_id);
                if entry.members.is_empty() {
                    guard.remove(&key);
                    None
                } else {
                    Some(entry.tx.clone())
                }
            } else {
                None
            }
        };
        if let Some(tx) = leave_tx {
            if let Ok(payload) = serde_json::to_string(&json!({
                "type": "presence.leave",
                "clientId": client_id,
                "docId": doc_id,
                "layoutName": norm_layout,
            })) {
                let _ = tx.send(RoomBroadcast {
                    exclude_client_id: Some(client_id.to_string()),
                    payload,
                });
            }
        }
    }

    /// Returns the count of currently active rooms (for verifying ref-counted cleanup).
    #[must_use]
    pub fn active_room_count(&self) -> usize {
        self.rooms.lock().map(|g| g.len()).unwrap_or(0)
    }
}

struct RoomMembershipGuard {
    hub: Arc<CollabHub>,
    doc_id: String,
    norm_layout: String,
    client_id: String,
}

impl Drop for RoomMembershipGuard {
    fn drop(&mut self) {
        self.hub
            .leave_room(&self.doc_id, &self.norm_layout, &self.client_id);
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelloUserOverride {
    sub: Option<String>,
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelloFrame {
    #[serde(rename = "type")]
    msg_type: String,
    token: Option<String>,
    doc_id: String,
    layout_name: String,
    user: Option<HelloUserOverride>,
}

const MAX_WS_DOC_ID_BYTES: usize = 128;
const MAX_WS_LAYOUT_NAME_BYTES: usize = 256;

fn percent_decode_query_key(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn uri_contains_forbidden_token_query(uri: &Uri) -> bool {
    let Some(query) = uri.query() else {
        return false;
    };
    query.split('&').any(|pair| {
        let raw_key = pair.split('=').next().unwrap_or("");
        let decoded = percent_decode_query_key(raw_key);
        let key = decoded.trim();
        key.eq_ignore_ascii_case("token") || key.eq_ignore_ascii_case("access_token")
    })
}

/// WebSocket upgrade endpoint for `GET /ws/v1/collab`.
/// Strictly enforces 64 KiB frame/message caps, blocks cross-site WebSocket upgrades from
/// disallowed browser `Origin` headers with `403 Forbidden`, rejects any URI carrying `token=` or
/// `access_token=` in the query string with `4401`, and delegates auth to HTTP `Authorization`
/// or first-frame `hello` inside the upgraded session.
pub(crate) async fn ws_collab_handler(
    State(state): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.contains_key(header::ORIGIN) && !is_request_origin_allowed(&headers, &uri, &state) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({
                "error": "forbidden_origin",
                "message": "WebSocket upgrade from disallowed Origin"
            })),
        )
            .into_response();
    }
    let query_has_secret = uri_contains_forbidden_token_query(&uri);
    ws.max_message_size(WS_MAX_FRAME_BYTES)
        .max_frame_size(WS_MAX_FRAME_BYTES)
        .on_upgrade(move |mut socket| async move {
            if query_has_secret {
                close_unauthorized(&mut socket, "token_in_query_forbidden").await;
                return;
            }
            handle_collab_socket(state, headers, socket).await;
        })
}

async fn close_unauthorized(socket: &mut WebSocket, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: WS_CLOSE_UNAUTHORIZED,
            reason: reason.into(),
        })))
        .await;
}

async fn recv_hello_frame(socket: &mut WebSocket) -> Result<HelloFrame, &'static str> {
    let deadline = tokio::time::Instant::now() + HELLO_AUTH_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("hello_timeout");
        }
        let next_msg = tokio::time::timeout(remaining, socket.recv())
            .await
            .map_err(|_| "hello_timeout")?;
        match next_msg {
            Some(Ok(Message::Text(text))) => {
                let parsed: HelloFrame =
                    serde_json::from_str(text.as_str()).map_err(|_| "invalid_hello")?;
                if parsed.msg_type != "hello" {
                    return Err("expected_hello");
                }
                let trimmed_doc = parsed.doc_id.trim();
                let norm_layout = normalize_layout_name(&parsed.layout_name);
                if trimmed_doc.is_empty() || norm_layout.is_empty() {
                    return Err("missing_room_target");
                }
                if trimmed_doc.len() > MAX_WS_DOC_ID_BYTES
                    || norm_layout.len() > MAX_WS_LAYOUT_NAME_BYTES
                {
                    return Err("room_target_too_long");
                }
                return Ok(parsed);
            }
            Some(Ok(Message::Ping(data))) => {
                let _ = socket.send(Message::Pong(data)).await;
            }
            Some(Ok(Message::Pong(_))) => {}
            _ => return Err("closed_before_hello"),
        }
    }
}

fn authenticate_ws_hello(
    state: &AppState,
    headers: &HeaderMap,
    hello: &HelloFrame,
) -> Result<SessionIdentity, &'static str> {
    let now = state.current_unix_secs();
    match &state.auth_mode {
        AuthMode::Bearer { secret } => {
            let http_auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok());
            let token_str = if let Some(raw_hdr) = http_auth {
                extract_bearer_token(Some(raw_hdr)).map_err(|_| "invalid_auth_header")?
            } else if let Some(ref tok) = hello.token {
                let trimmed = tok.trim();
                let stripped = trimmed
                    .strip_prefix("Bearer ")
                    .or_else(|| trimmed.strip_prefix("bearer "))
                    .unwrap_or(trimmed)
                    .trim();
                if stripped.is_empty() {
                    return Err("missing_token");
                }
                stripped
            } else {
                return Err("missing_token");
            };

            let claims =
                verify_bearer_claims(secret, token_str, now).map_err(|_| "unauthorized")?;
            if let Some(ref scoped) = claims.doc_scope {
                if scoped != hello.doc_id.trim() {
                    return Err("forbidden_doc_scope");
                }
            }
            if !claims.capabilities.has(Capability::DrawingRead) {
                return Err("forbidden_capability");
            }
            Ok(SessionIdentity {
                auth_mode: "bearer",
                sub: claims.sub,
                display_name: claims.display_name,
                role_label: claims.role_label,
                capabilities: claims.capabilities,
                watermark_enforced: state.watermark_force || claims.watermark_enforced,
                doc_scope: claims.doc_scope,
                exp_unix_secs: Some(claims.exp_unix_secs),
            })
        }
        AuthMode::Open => {
            let mut id = resolve_open_identity(headers, state.watermark_force);
            if let Some(ref u) = hello.user {
                if let Some(ref s) = u.sub {
                    let clean = sanitize_display_name(s);
                    if !clean.is_empty() {
                        id.sub = clean;
                    }
                }
                if let Some(ref name) = u.display_name {
                    let clean = sanitize_display_name(name);
                    if !clean.is_empty() {
                        id.display_name = clean;
                    }
                }
            }
            Ok(id)
        }
    }
}

async fn wait_for_expiry(state: &AppState, exp_opt: Option<u64>) {
    let Some(exp) = exp_opt else {
        std::future::pending::<()>().await;
        return;
    };
    loop {
        let now = state.current_unix_secs();
        if now >= exp {
            return;
        }
        let remaining_secs = exp.saturating_sub(now).min(60);
        let notified = state.collab.clock_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if state.current_unix_secs() >= exp {
            return;
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(remaining_secs)) => {}
            () = &mut notified => {}
        }
    }
}

async fn handle_collab_socket(state: AppState, headers: HeaderMap, mut socket: WebSocket) {
    let hello = match recv_hello_frame(&mut socket).await {
        Ok(h) => h,
        Err(reason) => {
            close_unauthorized(&mut socket, reason).await;
            return;
        }
    };

    let identity = match authenticate_ws_hello(&state, &headers, &hello) {
        Ok(id) => id,
        Err(reason) => {
            close_unauthorized(&mut socket, reason).await;
            return;
        }
    };

    let doc_id = hello.doc_id.trim().to_string();
    let client_id = Uuid::new_v4().to_string();
    let presence = PresenceUser {
        client_id: client_id.clone(),
        sub: identity.sub.clone(),
        display_name: identity.display_name.clone(),
        role_label: identity.role_label.clone(),
    };

    let (tx, mut rx, norm_layout, users) =
        state
            .collab
            .join_room(&doc_id, &hello.layout_name, presence.clone());
    let _membership_guard = RoomMembershipGuard {
        hub: Arc::clone(&state.collab),
        doc_id: doc_id.clone(),
        norm_layout: norm_layout.clone(),
        client_id: client_id.clone(),
    };

    // Send unicast `presence.sync` to the joining client, capping `users` so the frame stays
    // strictly within `WS_MAX_FRAME_BYTES` (64 KiB).
    let mut sync_users = users;
    let sync_str = loop {
        let candidate = json!({
            "type": "presence.sync",
            "clientId": client_id,
            "docId": doc_id,
            "layoutName": norm_layout,
            "users": sync_users,
        });
        let Ok(encoded) = serde_json::to_string(&candidate) else {
            return;
        };
        if encoded.len() <= WS_MAX_FRAME_BYTES || sync_users.is_empty() {
            break encoded;
        }
        let next_len = sync_users.len() / 2;
        sync_users.truncate(next_len);
    };
    if socket.send(Message::Text(sync_str.into())).await.is_err() {
        return;
    }

    // Announce join to other room members.
    if let Ok(join_str) = serde_json::to_string(&json!({
        "type": "presence.join",
        "docId": doc_id,
        "layoutName": norm_layout,
        "user": presence,
    })) {
        let _ = tx.send(RoomBroadcast {
            exclude_client_id: Some(client_id.clone()),
            payload: join_str,
        });
    }

    let mut expired = false;
    {
        let expiry_fut = wait_for_expiry(&state, identity.exp_unix_secs);
        tokio::pin!(expiry_fut);
        let io_loop = async {
            loop {
                tokio::select! {
                    recv_res = rx.recv() => {
                        if identity.exp_unix_secs.is_some_and(|exp| state.current_unix_secs() >= exp) {
                            expired = true;
                            break;
                        }
                        match recv_res {
                            Ok(msg) => {
                                if msg.exclude_client_id.as_deref() == Some(client_id.as_str()) {
                                    continue;
                                }
                                if socket.send(Message::Text(msg.payload.into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                let resync = json!({
                                    "type": "resync_required",
                                    "docId": doc_id,
                                    "layoutName": norm_layout,
                                });
                                if let Ok(text) = serde_json::to_string(&resync) {
                                    if socket.send(Message::Text(text.into())).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    ws_msg = socket.recv() => {
                        match ws_msg {
                            Some(Ok(Message::Text(text))) => {
                                if identity.exp_unix_secs.is_some_and(|exp| state.current_unix_secs() >= exp) {
                                    expired = true;
                                    break;
                                }
                                let Ok(val) = serde_json::from_str::<Value>(text.as_str()) else {
                                    continue;
                                };
                                let msg_type = val.get("type").and_then(Value::as_str).unwrap_or("");
                                match msg_type {
                                    "cursor.move" => {
                                        let x = val.get("x").and_then(Value::as_f64);
                                        let y = val.get("y").and_then(Value::as_f64);
                                        if let (Some(x), Some(y)) = (x, y) {
                                            if x.is_finite() && y.is_finite() {
                                                let viewport_id = val
                                                    .get("viewportId")
                                                    .and_then(Value::as_u64)
                                                    .unwrap_or(0)
                                                    .min(255) as u8;
                                                state.collab.broadcast_room_event_excluding(
                                                    &doc_id,
                                                    &norm_layout,
                                                    Some(client_id.clone()),
                                                    &json!({
                                                        "type": "cursor.move",
                                                        "clientId": client_id,
                                                        "user": presence,
                                                        "x": x,
                                                        "y": y,
                                                        "viewportId": viewport_id,
                                                    }),
                                                );
                                            }
                                        }
                                    }
                                    "grip.drag" => {
                                        if !(identity.can_create_annotation()
                                            || identity.can_reply_annotation()
                                            || identity.can_manage_annotation())
                                        {
                                            continue;
                                        }
                                        let annotation_id = val
                                            .get("annotationId")
                                            .and_then(Value::as_str)
                                            .unwrap_or("");
                                        if !annotation_id.is_empty() {
                                            let active = val
                                                .get("active")
                                                .and_then(Value::as_bool)
                                                .unwrap_or(true);
                                            let geometry = val.get("geometry").cloned().unwrap_or(Value::Null);
                                            state.collab.broadcast_room_event_excluding(
                                                &doc_id,
                                                &norm_layout,
                                                Some(client_id.clone()),
                                                &json!({
                                                    "type": "grip.drag",
                                                    "clientId": client_id,
                                                    "user": presence,
                                                    "annotationId": annotation_id,
                                                    "geometry": geometry,
                                                    "active": active,
                                                }),
                                            );
                                        }
                                    }
                                    "ping" => {
                                        let pong = json!({
                                            "type": "pong",
                                            "ts": now_epoch_ms(),
                                        });
                                        if let Ok(s) = serde_json::to_string(&pong) {
                                            if socket.send(Message::Text(s.into())).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            Some(Ok(Message::Ping(data))) => {
                                if socket.send(Message::Pong(data)).await.is_err() {
                                    break;
                                }
                            }
                            Some(Ok(Message::Pong(_))) => {}
                            Some(Ok(Message::Binary(_))) => {
                                if identity.exp_unix_secs.is_some_and(|exp| state.current_unix_secs() >= exp) {
                                    expired = true;
                                    break;
                                }
                            }
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                        }
                    }
                }
            }
        };
        tokio::select! {
            () = &mut expiry_fut => {
                expired = true;
            }
            () = io_loop => {}
        }
    }
    if expired {
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            close_unauthorized(&mut socket, "token_expired"),
        )
        .await;
    }
}
