//! Redis cache, O(1) deduplication/cooldown store, and multi-instance pub/sub bridge.
//!
//! When `OPENENDPOINT_REDIS_URL` (or `REDIS_URL`) is configured, OpenEndpoint
//! offloads high-frequency hot paths — agent key lookups, log deduplication,
//! alert cooldowns, settings reads, short-TTL dashboard aggregates, and live
//! WebSocket fan-out — from PostgreSQL to Redis. If Redis is temporarily
//! unreachable or disabled, every method degrades gracefully so ingestion and
//! UI queries continue working against PostgreSQL.

use futures_util::StreamExt;
use redis::aio::ConnectionManager;
use redis::AsyncCommands;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::broadcast;

const EVENTS_CHANNEL: &str = "oe:events";

#[derive(Clone)]
pub struct RedisCache {
    manager: Option<ConnectionManager>,
    url: Option<String>,
    instance_id: String,
}

#[derive(Serialize, Deserialize)]
struct PubSubEnvelope {
    origin: String,
    payload: String,
}

impl RedisCache {
    /// Connect to Redis if a URL is provided. Retries briefly during container startup.
    pub async fn connect(url: Option<String>) -> Self {
        let instance_id = uuid::Uuid::new_v4().to_string();
        let Some(url) = url.filter(|u| !u.trim().is_empty()) else {
            tracing::info!("Redis URL not configured; running with PostgreSQL only");
            return Self {
                manager: None,
                url: None,
                instance_id,
            };
        };

        let client = match redis::Client::open(url.as_str()) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = %e, "invalid Redis URL; continuing without Redis cache");
                return Self {
                    manager: None,
                    url: Some(url),
                    instance_id,
                };
            }
        };

        let mut last_err = None;
        for attempt in 1..=6 {
            match ConnectionManager::new(client.clone()).await {
                Ok(mut mgr) => {
                    let pong: Result<String, _> = redis::cmd("PING").query_async(&mut mgr).await;
                    if pong.is_ok() {
                        tracing::info!("connected to Redis cache and pub/sub");
                        return Self {
                            manager: Some(mgr),
                            url: Some(url),
                            instance_id,
                        };
                    }
                    last_err = pong.err();
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
            if attempt < 6 {
                tokio::time::sleep(Duration::from_millis(400 * attempt)).await;
            }
        }

        tracing::warn!(
            error = ?last_err,
            "could not connect to Redis at startup; continuing in degraded PostgreSQL-only mode"
        );
        Self {
            manager: None,
            url: Some(url),
            instance_id,
        }
    }

    pub async fn health_status(&self) -> &'static str {
        if self.url.is_none() {
            return "disabled";
        }
        let Some(mut conn) = self.manager.clone() else {
            return "degraded";
        };
        let res: Result<String, _> = redis::cmd("PING").query_async(&mut conn).await;
        if res.is_ok() {
            "connected"
        } else {
            "degraded"
        }
    }

    pub async fn get_string(&self, key: &str) -> Option<String> {
        let mut conn = self.manager.clone()?;
        conn.get(key).await.ok().flatten()
    }

    pub async fn set_string(&self, key: &str, value: &str, ttl_secs: u64) {
        let Some(mut conn) = self.manager.clone() else {
            return;
        };
        let _: Result<(), _> = conn.set_ex(key, value, ttl_secs).await;
    }

    pub async fn del(&self, key: &str) {
        let Some(mut conn) = self.manager.clone() else {
            return;
        };
        let _: Result<(), _> = conn.del(key).await;
    }

    pub async fn get_json<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let raw = self.get_string(key).await?;
        serde_json::from_str(&raw).ok()
    }

    pub async fn set_json<T: Serialize>(&self, key: &str, value: &T, ttl_secs: u64) {
        if let Ok(raw) = serde_json::to_string(value) {
            self.set_string(key, &raw, ttl_secs).await;
        }
    }

    /// Atomically claim a key once for `ttl_secs` (`SET key 1 NX EX ttl_secs`).
    ///
    /// - `Some(true)`  -> newly claimed (not a duplicate / not in cooldown)
    /// - `Some(false)` -> already exists (duplicate / still in cooldown)
    /// - `None`        -> Redis unavailable; caller should fall back to PostgreSQL
    pub async fn claim_once(&self, key: &str, ttl_secs: u64) -> Option<bool> {
        let mut conn = self.manager.clone()?;
        let res: Result<Option<String>, _> = redis::cmd("SET")
            .arg(key)
            .arg("1")
            .arg("NX")
            .arg("EX")
            .arg(ttl_secs.max(1))
            .query_async(&mut conn)
            .await;
        match res {
            Ok(Some(_)) => Some(true),
            Ok(None) => Some(false),
            Err(_) => None,
        }
    }

    /// Publish a realtime event to Redis Pub/Sub so other server instances forward it.
    pub fn publish_event(&self, payload: String) {
        let Some(mut conn) = self.manager.clone() else {
            return;
        };
        let envelope = PubSubEnvelope {
            origin: self.instance_id.clone(),
            payload,
        };
        let Ok(encoded) = serde_json::to_string(&envelope) else {
            return;
        };
        tokio::spawn(async move {
            let _: Result<i64, _> = conn.publish(EVENTS_CHANNEL, encoded).await;
        });
    }

    /// Spawn a background subscriber that relays events from other server instances
    /// into this process's WebSocket broadcast channel.
    pub fn spawn_pubsub_listener(&self, tx: broadcast::Sender<String>) {
        let Some(url) = self.url.clone() else {
            return;
        };
        let origin = self.instance_id.clone();
        tokio::spawn(async move {
            loop {
                match subscribe_loop(&url, &origin, &tx).await {
                    Ok(()) => {}
                    Err(e) => {
                        tracing::debug!(error = %e, "Redis pub/sub listener disconnected; retrying");
                    }
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
    }
}

async fn subscribe_loop(
    url: &str,
    origin: &str,
    tx: &broadcast::Sender<String>,
) -> anyhow::Result<()> {
    let client = redis::Client::open(url)?;
    let mut pubsub = client.get_async_pubsub().await?;
    pubsub.subscribe(EVENTS_CHANNEL).await?;
    let mut stream = pubsub.on_message();
    while let Some(msg) = stream.next().await {
        if let Ok(raw) = msg.get_payload::<String>() {
            if let Ok(env) = serde_json::from_str::<PubSubEnvelope>(&raw) {
                if env.origin != origin {
                    let _ = tx.send(env.payload);
                }
            }
        }
    }
    Ok(())
}
