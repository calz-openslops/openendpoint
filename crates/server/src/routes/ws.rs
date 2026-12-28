use crate::auth::verify_token;
use crate::error::AppError;
use crate::state::SharedState;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct WsQuery {
    pub token: Option<String>,
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<SharedState>,
    Query(q): Query<WsQuery>,
) -> Result<Response, AppError> {
    let token = q
        .token
        .ok_or_else(|| AppError::Unauthorized("missing token".into()))?;
    let claims = verify_token(&state.jwt_secret, &token)?;
    let mut rx = state.tx.subscribe();
    Ok(ws.on_upgrade(move |socket| async move {
        let _ = handle(socket, &mut rx, &claims.username).await;
    }))
}

async fn handle(
    socket: WebSocket,
    rx: &mut tokio::sync::broadcast::Receiver<String>,
    username: &str,
) -> anyhow::Result<()> {
    let (mut sender, mut receiver) = socket.split();
    let hello = serde_json::json!({
        "type": "hello",
        "user": username,
        "server_time": openendpoint_common::now_ms(),
    });
    sender.send(Message::Text(hello.to_string().into())).await?;
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(msg) => {
                        if sender.send(Message::Text(msg.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(Message::Text(t))) if t == "ping" => {
                        let _ = sender.send(Message::Text("{\"type\":\"pong\"}".into())).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
