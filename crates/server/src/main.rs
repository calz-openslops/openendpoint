mod alerts;
mod auth;
mod error;
mod routes;
mod state;

use crate::routes::auth::{hash_password, verify_password};
use crate::state::{get_setting, set_setting, SharedState};
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{get, post};
use axum::Router;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "phoenix_server=info,tower_http=warn,sqlx=warn".into()),
        )
        .init();

    let data_dir = PathBuf::from(std::env::var("PHOENIX_DATA_DIR").unwrap_or_else(|_| "./data".into()));
    let web_dir = PathBuf::from(std::env::var("PHOENIX_WEB_DIR").unwrap_or_else(|_| "./web-dist".into()));
    std::fs::create_dir_all(&data_dir)?;
    std::fs::create_dir_all(data_dir.join("agents"))?;

    let db_path = std::env::var("PHOENIX_DB")
        .unwrap_or_else(|_| data_dir.join("phoenix.db").to_string_lossy().to_string());
    let db_url = if db_path.starts_with("sqlite:") {
        db_path.clone()
    } else {
        format!("sqlite://{}", db_path)
    };
    let opts = SqliteConnectOptions::from_str(&db_url)?
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10));
    let db = SqlitePoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(opts)
        .await?;

    // Snapshot the database before migrations touch it. This is cheap (at
    // most once per day), keeps the last few copies, and means an upgrade
    // can never silently leave the user without their collected history.
    if let Some(db_file) = sqlite_file_path(&db_path) {
        if let Err(e) = backup_database(&db, &data_dir, &db_file).await {
            tracing::warn!(error = %e, "pre-update database backup failed; continuing");
        }
    }

    sqlx::migrate!("./migrations").run(&db).await?;

    let jwt_secret = load_jwt_secret(&data_dir)?;
    let (tx, _) = broadcast::channel(512);
    let http = reqwest::Client::builder()
        .user_agent(concat!("PhoenixServer/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()?;

    let state: SharedState = Arc::new(state::AppState {
        db: db.clone(),
        jwt_secret,
        data_dir: data_dir.clone(),
        web_dir: web_dir.clone(),
        http,
        tx,
        started: std::time::Instant::now(),
    });

    bootstrap(&state).await?;
    ensure_env_admin(&state).await?;
    if let Err(e) = routes::downloads::seed_artifacts(&state).await {
        tracing::warn!(error = %e, "failed to seed bundled agent artifacts");
    }

    tokio::spawn(background_tasks(state.clone()));

    let public = Router::new()
        .route("/health", get(routes::auth::health))
        .route("/auth/setup", get(routes::auth::setup_status).post(routes::auth::setup))
        .route("/auth/login", post(routes::auth::login))
        .route("/agent/enroll", post(routes::agent_api::enroll))
        .route("/agent/ingest", post(routes::agent_api::ingest))
        .route("/agent/config", get(routes::agent_api::agent_get_config))
        .route("/agent/download/{platform}/{arch}", get(routes::agent_api::download_agent))
        .route("/agent/update-status", post(routes::agent_api::update_status))
        .route("/ws", get(routes::ws::ws_handler));

    let protected = Router::new()
        .route("/me", get(routes::auth::me))
        .route("/auth/password", post(routes::auth::change_password))
        .route("/users", get(routes::users::list_users).post(routes::users::create_user))
        .route("/users/{id}", axum::routing::patch(routes::users::update_user).delete(routes::users::delete_user))
        .route("/dashboard", get(routes::telemetry::dashboard))
        .route("/agents", get(routes::agents::list_agents))
        .route("/agents/{id}", get(routes::agents::get_agent).patch(routes::agents::update_agent).delete(routes::agents::delete_agent))
        .route("/agents/{id}/metrics", get(routes::telemetry::agent_metrics))
        .route("/agents/{id}/push-update", post(routes::agents::push_update))
        .route("/agents/{id}/logs", get(routes::telemetry::agent_logs))
        .route("/logs", get(routes::telemetry::list_logs))
        .route("/alerts", get(routes::security::list_alerts))
        .route("/alerts/{id}/ack", post(routes::security::ack_alert))
        .route("/alerts/{id}/resolve", post(routes::security::resolve_alert))
        .route("/rules", get(routes::security::list_rules).post(routes::security::create_rule))
        .route("/rules/{id}", axum::routing::patch(routes::security::update_rule).delete(routes::security::delete_rule))
        .route("/reports/power", get(routes::reports::power_report))
        .route("/reports/export", get(routes::reports::export_report))
        .route("/settings", get(routes::settings::get_settings).patch(routes::settings::patch_settings))
        .route("/settings/telegram/test", post(routes::settings::test_telegram))
        .route("/settings/enrollment-key/rotate", post(routes::settings::rotate_enrollment))
        .route("/versions", get(routes::versions::list_versions).post(routes::versions::upload_version))
        .route("/versions/{id}", axum::routing::delete(routes::versions::delete_version))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth::require_auth));

    let api = public.merge(protected).with_state(state.clone());

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let mut app = Router::new()
        .nest("/api", api)
        .merge(routes::downloads::router(state.clone()))
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(cors)
        .layer(TraceLayer::new_for_http());

    let index = web_dir.join("index.html");
    if index.exists() {
        // `.fallback` (not `.not_found_service`) keeps the index response at
        // 200 OK, so deep links such as /agents work on refresh.
        app = app.fallback_service(
            ServeDir::new(&web_dir)
                .precompressed_gzip()
                .fallback(ServeFile::new(index)),
        );
    } else {
        app = app.route(
            "/",
            get(|| async { "Phoenix API is running. Build the web UI with `npm run build` in ./web." }),
        );
        tracing::warn!(?web_dir, "web UI not found; serving API only");
    }

    let bind = std::env::var("PHOENIX_BIND").unwrap_or_else(|_| "0.0.0.0:5555".into());
    let addr: SocketAddr = bind.parse()?;
    tracing::info!(%addr, version = env!("CARGO_PKG_VERSION"), "Phoenix server listening");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

fn load_jwt_secret(data_dir: &PathBuf) -> anyhow::Result<String> {
    if let Ok(s) = std::env::var("PHOENIX_JWT_SECRET") {
        if s.len() >= 16 {
            return Ok(s);
        }
    }
    let path = data_dir.join("jwt_secret");
    if let Ok(s) = std::fs::read_to_string(&path) {
        let s = s.trim().to_string();
        if s.len() >= 32 {
            return Ok(s);
        }
    }
    use rand::RngCore;
    let mut buf = [0u8; 48];
    rand::thread_rng().fill_bytes(&mut buf);
    let secret = hex::encode(buf);
    std::fs::write(&path, &secret)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(secret)
}

/// Turn a SQLite path or URL into a filesystem path when one is available.
/// In-memory databases and URLs without a usable path return `None`.
fn sqlite_file_path(db_path: &str) -> Option<PathBuf> {
    if db_path.contains(":memory:") {
        return None;
    }
    let raw = db_path
        .strip_prefix("sqlite://")
        .or_else(|| db_path.strip_prefix("sqlite:"))
        .unwrap_or(db_path);
    let raw = raw.split('?').next().unwrap_or(raw);
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

fn env_bool(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            other => {
                tracing::warn!(
                    variable = %name,
                    value = %other,
                    "invalid boolean environment variable; using default"
                );
                default
            }
        },
        Err(_) => default,
    }
}

/// Copy the SQLite database into `<data>/backups` once per day. Running this
/// before `sqlx::migrate!` means the snapshot is always pre-upgrade.
async fn backup_database(
    db: &sqlx::SqlitePool,
    data_dir: &Path,
    db_file: &Path,
) -> anyhow::Result<()> {
    if !env_bool("PHOENIX_BACKUP_ENABLED", true) || !db_file.is_file() {
        return Ok(());
    }
    // A brand-new SQLite file is empty (or just a header) until migrations
    // create the schema. Do not count that as the day's backup.
    if db_file.metadata()?.len() < 8192 {
        return Ok(());
    }
    let keep = std::env::var("PHOENIX_BACKUP_KEEP")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(5);
    let backup_dir = data_dir.join("backups");
    std::fs::create_dir_all(&backup_dir)?;

    let now = chrono::Local::now();
    let day = now.format("%Y%m%d").to_string();
    let prefix = format!("phoenix-{day}");
    let mut already_backed_up = false;
    for entry in std::fs::read_dir(&backup_dir)? {
        let name = entry?.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) && name.ends_with(".db") {
            already_backed_up = true;
            break;
        }
    }

    if !already_backed_up {
        // Fold the WAL back into the main file so the copy is a complete,
        // self-contained snapshot.
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(db)
            .await?;
        let dest = backup_dir.join(format!("{prefix}-{}.db", now.format("%H%M%S")));
        let tmp = dest.with_extension("db.tmp");
        if let Err(e) = std::fs::copy(db_file, &tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        tracing::info!(path = %dest.display(), "wrote daily database backup");
    }

    prune_database_backups(&backup_dir, keep)?;
    Ok(())
}

fn prune_database_backups(dir: &Path, keep: usize) -> std::io::Result<()> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().and_then(|ext| ext.to_str()) == Some("db")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.starts_with("phoenix-"))
                    .unwrap_or(false)
        })
        .collect();
    files.sort();
    if files.len() > keep {
        for path in &files[..files.len() - keep] {
            if let Err(e) = std::fs::remove_file(path) {
                tracing::warn!(path = %path.display(), error = %e, "failed to prune old database backup");
            }
        }
    }
    Ok(())
}

/// Create or recover the administrator account from `PHOENIX_ADMIN_*`.
///
/// - If the account does not exist it is created, but only when the database
///   has no users yet unless `PHOENIX_ADMIN_SYNC=true`.
/// - With `PHOENIX_ADMIN_SYNC=true` an existing account is re-enabled,
///   promoted to admin, and its password is reset to the env value. This is
///   the "forgot my password" path.
async fn ensure_env_admin(state: &SharedState) -> anyhow::Result<()> {
    let username = std::env::var("PHOENIX_ADMIN_USERNAME")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "admin".to_string());
    let password = std::env::var("PHOENIX_ADMIN_PASSWORD").unwrap_or_default();
    if password.is_empty() {
        return Ok(());
    }
    if password.len() < 8 {
        anyhow::bail!("PHOENIX_ADMIN_PASSWORD must be at least 8 characters");
    }
    if username.len() < 3
        || username.len() > 64
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        anyhow::bail!(
            "PHOENIX_ADMIN_USERNAME must be 3-64 characters and contain only letters, numbers, dots, dashes and underscores"
        );
    }

    let sync = env_bool("PHOENIX_ADMIN_SYNC", false);
    let existing: Option<(String, String, String, i64)> = sqlx::query_as(
        "SELECT id, password_hash, role, disabled FROM users WHERE username = ?",
    )
    .bind(&username)
    .fetch_optional(&state.db)
    .await?;

    if let Some((id, stored_hash, role, disabled)) = existing {
        if !sync {
            return Ok(());
        }

        let candidate = password.clone();
        let hash = stored_hash.clone();
        let matches = tokio::task::spawn_blocking(move || verify_password(&candidate, &hash))
            .await
            .map_err(|e| anyhow::anyhow!("password verification task failed: {e}"))?;
        if !matches {
            let candidate = password.clone();
            let new_hash = tokio::task::spawn_blocking(move || hash_password(&candidate))
                .await
                .map_err(|e| anyhow::anyhow!("password hashing task failed: {e}"))?
                .map_err(|e| anyhow::anyhow!("password hashing failed: {e}"))?;
            sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
                .bind(new_hash)
                .bind(&id)
                .execute(&state.db)
                .await?;
            tracing::warn!(
                %username,
                "administrator password reset from PHOENIX_ADMIN_PASSWORD"
            );
        }
        if role != "admin" || disabled != 0 {
            sqlx::query("UPDATE users SET role = 'admin', disabled = 0 WHERE id = ?")
                .bind(&id)
                .execute(&state.db)
                .await?;
            tracing::warn!(
                %username,
                "administrator role/enabled state restored from environment"
            );
        }
        return Ok(());
    }

    let total: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await?;
    if total.0 > 0 && !sync {
        tracing::warn!(
            %username,
            "PHOENIX_ADMIN_USERNAME does not exist and PHOENIX_ADMIN_SYNC is false; leaving existing accounts unchanged"
        );
        return Ok(());
    }

    let candidate = password.clone();
    let hash = tokio::task::spawn_blocking(move || hash_password(&candidate))
        .await
        .map_err(|e| anyhow::anyhow!("password hashing task failed: {e}"))?
        .map_err(|e| anyhow::anyhow!("password hashing failed: {e}"))?;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, disabled)
         VALUES (?,?,?,?,?,0)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&hash)
    .bind("admin")
    .bind(phoenix_common::now_ms())
    .execute(&state.db)
    .await?;
    tracing::warn!(%username, "created administrator account from environment");
    Ok(())
}

async fn bootstrap(state: &SharedState) -> anyhow::Result<()> {
    let defaults = [
        ("site_name", "Phoenix"),
        ("electricity_rate", "0.87"),
        ("currency", "USD"),
        ("telegram_enabled", "false"),
        ("telegram_bot_token", ""),
        ("telegram_chat_id", ""),
        ("retention_days", "90"),
        ("alert_cooldown_secs", "600"),
        ("agent_interval_secs", "10"),
        ("agent_log_interval_secs", "60"),
        ("default_cpu_tdp_w", "125"),
        ("default_gpu_tdp_w", "250"),
        ("default_system_base_w", "45"),
        ("collect_security_logs", "true"),
        ("collect_error_logs", "true"),
        ("log_tail_lines", "400"),
        ("fps_file", ""),
        ("telegram_min_severity", "warning"),
    ];
    for (k, v) in defaults {
        if get_setting(&state.db, k).await?.is_none() {
            set_setting(&state.db, k, v).await?;
        }
    }
    if get_setting(&state.db, "enrollment_key").await?.is_none() {
        use rand::RngCore;
        let mut buf = [0u8; 18];
        rand::thread_rng().fill_bytes(&mut buf);
        let key = format!("phx_enroll_{}", hex::encode(buf));
        set_setting(&state.db, "enrollment_key", &key).await?;
        tracing::warn!("generated enrollment key: {key}");
    }

    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM alert_rules")
        .fetch_one(&state.db)
        .await?;
    if count.0 == 0 {
        let now = phoenix_common::now_ms();
        let rules = [
            ("High CPU usage", "cpu", "gt", 90.0, "warning", 900, 1),
            ("High memory usage", "memory", "gt", 90.0, "warning", 900, 1),
            ("CPU temperature critical", "cpu_temp", "gt", 85.0, "critical", 600, 1),
            ("GPU temperature critical", "gpu_temp", "gt", 85.0, "critical", 600, 1),
            ("System power spike", "system_power", "gt", 650.0, "warning", 1800, 1),
            ("Disk almost full", "disk", "gt", 92.0, "warning", 3600, 1),
            ("Suspicious security event", "security_log", "gt", 0.0, "security", 300, 1),
            ("Agent offline", "agent_offline", "gt", 300.0, "critical", 600, 1),
        ];
        for (name, kind, op, threshold, severity, cooldown, enabled) in rules {
            sqlx::query(
                "INSERT INTO alert_rules (id,name,kind,operator,threshold,severity,cooldown_secs,enabled,telegram,created_at)
                 VALUES (?,?,?,?,?,?,?,?,1,?)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(name)
            .bind(kind)
            .bind(op)
            .bind(threshold)
            .bind(severity)
            .bind(cooldown)
            .bind(enabled)
            .bind(now)
            .execute(&state.db)
            .await?;
        }
    }
    Ok(())
}

async fn background_tasks(state: SharedState) {
    let mut cleanup = tokio::time::interval(Duration::from_secs(6 * 3600));
    cleanup.tick().await;
    let mut offline = tokio::time::interval(Duration::from_secs(60));
    offline.tick().await;
    loop {
        tokio::select! {
            _ = cleanup.tick() => {
                let days = state::get_u64(&state.db, "retention_days", 90).await as i64;
                let cutoff = phoenix_common::now_ms() - days * 86_400_000;
                match sqlx::query("DELETE FROM metrics WHERE ts < ?").bind(cutoff).execute(&state.db).await {
                    Ok(r) => tracing::info!(deleted = r.rows_affected(), "metrics retention sweep"),
                    Err(e) => tracing::warn!(error = %e, "metrics cleanup failed"),
                }
                let _ = sqlx::query("DELETE FROM logs WHERE ts < ?").bind(cutoff).execute(&state.db).await;
                let alert_cutoff = phoenix_common::now_ms() - 365 * 86_400_000;
                let _ = sqlx::query("DELETE FROM alerts WHERE created_at < ?").bind(alert_cutoff).execute(&state.db).await;
                let _ = sqlx::query("DELETE FROM notification_log WHERE ts < ?").bind(alert_cutoff).execute(&state.db).await;
            }
            _ = offline.tick() => {
                if let Err(e) = alerts::check_offline_agents(&state).await {
                    tracing::warn!(error = %e, "offline agent check failed");
                }
            }
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.expect("ctrl+c handler");
    };
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutting down");
}
