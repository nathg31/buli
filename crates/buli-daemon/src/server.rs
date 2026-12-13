//! Loopback HTTP + WebSocket server: `/rpc` for commands, `/ws` for events, `/sim/<session>` for a
//! simulator's screen and input, `/mcp/<session>` for agents.

use crate::Core;
use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};

fn authorized(buli: &Core, headers: &HeaderMap, query: Option<&HashMap<String, String>>) -> bool {
    let expected = &buli.cfg.token;
    let header_ok = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).is_some_and(|t| t == expected);
    header_ok || query.and_then(|q| q.get("token")).is_some_and(|t| t == expected)
}

async fn rpc(State(buli): State<Core>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if !authorized(&buli, &headers, None) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "unauthorized" }))).into_response();
    }
    let method = body["method"].as_str().unwrap_or("").to_string();
    let params = body.get("params").cloned().unwrap_or(json!({}));
    match crate::api::dispatch(&buli, &method, &params).await {
        Ok(result) => Json(json!({ "result": result })).into_response(),
        Err(e) => Json(json!({ "error": e.to_string() })).into_response(),
    }
}

async fn ws(State(buli): State<Core>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>, up: WebSocketUpgrade) -> Response {
    if !authorized(&buli, &headers, Some(&q)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    up.on_upgrade(move |socket| pump(buli, socket))
}

async fn pump(buli: Core, mut socket: WebSocket) {
    let mut rx = buli.bus.subscribe();
    let _ = socket.send(Message::Text(json!({ "type": "hello", "version": env!("CARGO_PKG_VERSION"), "startedAt": buli.started_at }).to_string().into())).await;
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(v) => {
                    if socket.send(Message::Text(v.to_string().into())).await.is_err() { break; }
                }
                // Slow client: tell it to resync from the store instead of silently dropping events.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if socket.send(Message::Text(json!({ "type": "resync" }).to_string().into())).await.is_err() { break; }
                }
                Err(_) => break,
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            }
        }
    }
}

/// `/sim/<session>`: the simulator panel's screen stream and input.
async fn sim(State(buli): State<Core>, Path(session_id): Path<String>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>, up: WebSocketUpgrade) -> Response {
    if !authorized(&buli, &headers, Some(&q)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    up.on_upgrade(move |socket| crate::sim::socket(buli, session_id, socket))
}

async fn mcp(State(buli): State<Core>, Path(session_id): Path<String>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if !authorized(&buli, &headers, None) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match buli.mcp_handle_async(&session_id, &body).await {
        Some(v) => Json(v).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

async fn hook(State(buli): State<Core>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if !authorized(&buli, &headers, None) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(crate::gates::hook_answer(&body)).into_response()
}

/// Where the browser lands after an OAuth sign-in. No bearer token here: the one-time `state`
/// issued when the sign-in started is what proves the request is ours.
async fn oauth_callback(State(buli): State<Core>, Query(q): Query<HashMap<String, String>>) -> Response {
    let (status, title, text) = match buli.oauth_callback(&q).await {
        Ok(text) => (StatusCode::OK, "Connected", text.to_string()),
        Err(e) => (StatusCode::BAD_REQUEST, "Not connected", e.to_string()),
    };
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>Buli</title>\
         <body style=\"font:15px/1.5 -apple-system,system-ui,sans-serif;display:grid;place-items:center;height:100vh;margin:0;color:#171717\">\
         <div style=\"max-width:420px;text-align:center\"><h1 style=\"font-size:18px\">{}</h1><p style=\"color:#525252\">{}</p></div>",
        escape(title),
        escape(&text)
    );
    (status, Html(page)).into_response()
}

/// Relays a session's Sentry MCP traffic, adding the token the daemon keeps.
async fn sentry_proxy(State(buli): State<Core>, Path(session_id): Path<String>, method: Method, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&buli, &headers, None) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    buli.sentry_proxy(&session_id, method, &headers, body).await
}

/// `POST /upload?name=<file name>` with the raw bytes: stores them for attaching to a message.
async fn upload(State(buli): State<Core>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    if !authorized(&buli, &headers, None) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "unauthorized" }))).into_response();
    }
    let name = q.get("name").map(String::as_str).unwrap_or("");
    match buli.upload(name, &body) {
        Ok(v) => Json(json!({ "result": v })).into_response(),
        Err(e) => Json(json!({ "error": e.to_string() })).into_response(),
    }
}

async fn health(State(buli): State<Core>) -> Json<Value> {
    Json(json!({ "ok": true, "name": "buli-daemon", "version": env!("CARGO_PKG_VERSION"), "startedAt": buli.started_at }))
}

pub fn router(buli: Core) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/rpc", post(rpc))
        .route("/ws", get(ws))
        .route("/sim/{session_id}", get(sim))
        // A little headroom over the limit so oversize uploads get a readable error, not a bare 413.
        .route("/upload", post(upload).layer(DefaultBodyLimit::max(crate::attachments::MAX_UPLOAD_BYTES + 1024 * 1024)))
        .route("/mcp/{session_id}", post(mcp).get(|| async { StatusCode::METHOD_NOT_ALLOWED }))
        .route("/hook/{session_id}", post(hook))
        .route("/mcp-proxy/sentry/{session_id}", axum::routing::any(sentry_proxy))
        .route("/oauth/callback", get(oauth_callback))
        .layer(CorsLayer::new().allow_origin(Any).allow_headers(Any).allow_methods(Any))
        .with_state(buli)
}

/// Bind, record where we listen, and start the background ticks. Returns the bound address.
pub async fn serve(buli: Core, port: u16) -> Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let addr = listener.local_addr()?;
    *buli.base_url.write() = format!("http://127.0.0.1:{}", addr.port());
    let info = json!({ "port": addr.port(), "token": buli.cfg.token, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION"), "build": std::env::current_exe().ok().and_then(|p| crate::util::build_id(&p)) });
    let info_path = buli.data_dir.join("buli-daemon.json");
    std::fs::write(&info_path, info.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&info_path, std::fs::Permissions::from_mode(0o600));
    }

    let ticker = buli.clone();
    tokio::spawn(async move {
        let mut n: u64 = 0;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            n += 1;
            ticker.automations_tick().await;
            if n % 3 == 0 {
                ticker.reap_idle();
            }
        }
    });

    let app = router(buli);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, handle))
}
