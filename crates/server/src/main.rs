mod alerts;
mod auth;
mod cache;
mod error;
mod log_buffer;
mod routes;
mod state;
mod totp;

use crate::routes::auth::{hash_password, verify_password};
use crate::state::{get_setting, set_setting, SharedState};
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{get, post};
use axum::Router;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::net::SocketAddr;
use std::path::PathBuf;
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
    let log_buffer = log_buffer::ServerLogBuffer::new();
    {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "openendpoint_server=info,tower_http=warn,sqlx=warn".into());
        tracing_subscriber::registry()
            .with(filter)
            .with(tracing_subscriber::fmt::layer())
            .with(log_buffer::RingBufferLayer::new(log_buffer.clone()))
            .init();
    }

    let data_dir = PathBuf::from(
        std::env::var("OPENENDPOINT_DATA_DIR").unwrap_or_else(|_| "./data".into()),
    );
    let web_dir = PathBuf::from(
        std::env::var("OPENENDPOINT_WEB_DIR").unwrap_or_else(|_| "./web-dist".into()),
    );
    std::fs::create_dir_all(&data_dir)?;
    std::fs::create_dir_all(data_dir.join("agents"))?;

    let pg_opts = build_pg_connect_options()?;
    let max_conns = std::env::var("OPENENDPOINT_DB_MAX_CONNS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|v| *v >= 2)
        .unwrap_or(32);

    let db = connect_postgres(pg_opts, max_conns).await?;
    sqlx::migrate!("./migrations").run(&db).await?;
    tracing::info!("PostgreSQL connected and migrations applied");

    let redis_url = std::env::var("OPENENDPOINT_REDIS_URL")
        .or_else(|_| std::env::var("REDIS_URL"))
        .ok();
    let cache = cache::RedisCache::connect(redis_url).await;

    let jwt_secret = load_jwt_secret(&data_dir)?;
    let (tx, _) = broadcast::channel(1024);
    cache.spawn_pubsub_listener(tx.clone());

    let http = reqwest::Client::builder()
        .user_agent(concat!("OpenEndpointServer/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()?;

    let state: SharedState = Arc::new(state::AppState {
        db: db.clone(),
        cache,
        jwt_secret,
        data_dir: data_dir.clone(),
        web_dir: web_dir.clone(),
        http,
        tx,
        logs: log_buffer,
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
        .route(
            "/auth/setup",
            get(routes::auth::setup_status).post(routes::auth::setup),
        )
        .route("/auth/login", post(routes::auth::login))
        .route("/auth/login/2fa", post(routes::auth::login_2fa))
        .route("/agent/enroll", post(routes::agent_api::enroll))
        .route("/agent/ingest", post(routes::agent_api::ingest))
        .route("/agent/config", get(routes::agent_api::agent_get_config))
        .route("/agent/latest", get(routes::agent_api::agent_latest_version))
        .route(
            "/agent/download/{platform}/{arch}",
            get(routes::agent_api::download_agent),
        )
        .route(
            "/agent/package/{id}",
            get(routes::agent_api::download_package),
        )
        .route(
            "/agent/task-result",
            post(routes::agent_api::report_task_result),
        )
        .route(
            "/agent/emergency-ack",
            post(routes::agent_api::ack_emergency),
        )
        .route(
            "/agent/self-destruct-ack",
            post(routes::agent_api::ack_self_destruct),
        )
        .route(
            "/agent/update-status",
            post(routes::agent_api::update_status),
        )
        .route("/ws", get(routes::ws::ws_handler));

    let protected = Router::new()
        .route("/me", get(routes::auth::me))
        .route("/auth/password", post(routes::auth::change_password))
        .route("/auth/2fa/setup", post(routes::auth::setup_2fa))
        .route("/auth/2fa/verify", post(routes::auth::verify_2fa_setup))
        .route("/auth/2fa/disable", post(routes::auth::disable_2fa))
        .route(
            "/auth/2fa/recovery/regenerate",
            post(routes::auth::regenerate_recovery_codes),
        )
        .route(
            "/users",
            get(routes::users::list_users).post(routes::users::create_user),
        )
        .route(
            "/users/{id}",
            axum::routing::patch(routes::users::update_user).delete(routes::users::delete_user),
        )
        .route(
            "/users/{id}/reset-2fa",
            post(routes::users::reset_user_2fa),
        )
        .route("/dashboard", get(routes::telemetry::dashboard))
        .route("/agents", get(routes::agents::list_agents))
        .route("/agents/trash", get(routes::agents::list_trashed_agents))
        .route(
            "/agents/{id}",
            get(routes::agents::get_agent)
                .patch(routes::agents::update_agent)
                .delete(routes::agents::delete_agent),
        )
        .route("/agents/{id}/trash", post(routes::agents::trash_agent))
        .route("/agents/{id}/restore", post(routes::agents::restore_agent))
        .route(
            "/agents/{id}/metrics",
            get(routes::telemetry::agent_metrics),
        )
        .route(
            "/agents/push-update-batch",
            post(routes::agents::push_update_batch),
        )
        .route(
            "/agents/{id}/push-update",
            post(routes::agents::push_update).delete(routes::agents::cancel_pending_update),
        )
        .route(
            "/agents/{id}/logs",
            get(routes::telemetry::agent_logs),
        )
        .route(
            "/agents/{id}/hardware-history",
            get(routes::hw_history::get_hardware_history),
        )
        .route(
            "/agents/{id}/hardware-history/pending/{part_id}/confirm",
            post(routes::hw_history::confirm_pending_change),
        )
        .route(
            "/agents/{id}/hardware-history/{history_id}",
            axum::routing::patch(routes::hw_history::update_history_note),
        )
        .route("/logs", get(routes::telemetry::list_logs))
        .route(
            "/logs/templates",
            get(routes::log_rules::list_templates).post(routes::log_rules::create_template),
        )
        .route(
            "/logs/templates/{id}",
            axum::routing::patch(routes::log_rules::update_template)
                .delete(routes::log_rules::delete_template),
        )
        .route(
            "/logs/ignores",
            get(routes::log_rules::list_ignores).post(routes::log_rules::create_ignore),
        )
        .route(
            "/logs/ignores/{id}",
            axum::routing::patch(routes::log_rules::update_ignore)
                .delete(routes::log_rules::delete_ignore),
        )
        .route("/alerts", get(routes::security::list_alerts))
        .route("/alerts/{id}/ack", post(routes::security::ack_alert))
        .route("/alerts/{id}/resolve", post(routes::security::resolve_alert))
        .route(
            "/rules",
            get(routes::security::list_rules).post(routes::security::create_rule),
        )
        .route("/rules/bulk", post(routes::security::bulk_toggle_rules))
        .route(
            "/rules/{id}",
            axum::routing::patch(routes::security::update_rule)
                .delete(routes::security::delete_rule),
        )
        .route("/reports/power", get(routes::reports::power_report))
        .route("/reports/export", get(routes::reports::export_report))
        .route(
            "/settings",
            get(routes::settings::get_settings).patch(routes::settings::patch_settings),
        )
        .route(
            "/settings/telegram/test",
            post(routes::settings::test_telegram),
        )
        .route(
            "/settings/public-url/test",
            post(routes::settings::test_public_url),
        )
        .route(
            "/settings/enrollment-key/rotate",
            post(routes::settings::rotate_enrollment),
        )
        .route(
            "/settings/logs",
            get(routes::settings::get_server_logs).delete(routes::settings::clear_server_logs),
        )
        .route(
            "/versions",
            get(routes::versions::list_versions).post(routes::versions::upload_version),
        )
        .route(
            "/versions/sync-github",
            post(routes::versions::sync_github_release),
        )
        .route(
            "/versions/{id}",
            axum::routing::delete(routes::versions::delete_version),
        )
        .route("/inventory/columns", get(routes::inventory::list_columns).post(routes::inventory::insert_column))
        .route("/inventory/columns/reset", post(routes::inventory::reset_columns))
        .route("/inventory/columns/reorder", post(routes::inventory::reorder_columns))
        .route(
            "/inventory/columns/{id}",
            axum::routing::patch(routes::inventory::update_column)
                .delete(routes::inventory::delete_column),
        )
        .route("/inventory/cell", axum::routing::patch(routes::inventory::update_cell))
        .route(
            "/inventory/rules",
            get(routes::inventory::list_rules).post(routes::inventory::create_rule),
        )
        .route(
            "/inventory/rules/apply",
            post(routes::inventory::apply_rules),
        )
        .route(
            "/inventory/rules/{id}",
            axum::routing::patch(routes::inventory::update_rule)
                .delete(routes::inventory::delete_rule),
        )
        .route(
            "/inventory/bulk-assign",
            post(routes::inventory::bulk_assign),
        )
        .route(
            "/inventory/disposals",
            get(routes::inventory::list_disposals).post(routes::inventory::create_manual_disposal),
        )
        .route(
            "/inventory/disposals/{id}",
            axum::routing::patch(routes::inventory::update_disposal)
                .delete(routes::inventory::delete_disposal),
        )
        .route(
            "/inventory/disposals/{id}/approve",
            post(routes::inventory::approve_disposal),
        )
        .route(
            "/inventory/disposals/{id}/return",
            post(routes::inventory::return_disposal_to_inventory),
        )
        .route(
            "/inventory/agents/{id}/dispose",
            post(routes::inventory::dispose_agent),
        )
        .route(
            "/remote/packages",
            get(routes::remote::list_packages).post(routes::remote::create_package),
        )
        .route(
            "/remote/packages/upload",
            post(routes::remote::upload_package),
        )
        .route(
            "/remote/packages/{id}",
            axum::routing::delete(routes::remote::delete_package),
        )
        .route(
            "/remote/deployments",
            get(routes::remote::list_deployments).post(routes::remote::create_deployment),
        )
        .route(
            "/remote/deployments/{id}/cancel",
            post(routes::remote::cancel_deployment),
        )
        .route(
            "/remote/actions",
            get(routes::remote::list_actions).post(routes::remote::create_action),
        )
        .route(
            "/remote/software/{agent_id}",
            get(routes::remote::get_installed_software),
        )
        .route(
            "/remote/software/{agent_id}/scan",
            post(routes::remote::trigger_software_scan),
        )
        .route(
            "/remote/software/{agent_id}/uninstall",
            post(routes::remote::uninstall_software),
        )
        .route("/remote/isolate", post(routes::remote::isolate_agent))
        .route("/remote/unisolate", post(routes::remote::unisolate_agent))
        .route(
            "/remote/emergency",
            get(routes::remote::list_emergencies).post(routes::remote::trigger_emergency),
        )
        .route(
            "/remote/emergency/{id}/clear",
            post(routes::remote::clear_emergency),
        )
        .route("/tasks", get(routes::remote::list_tasks))
        .route("/tasks/summary", get(routes::remote::tasks_summary))
        .route("/tasks/retry", post(routes::remote::retry_task))
        .route("/tasks/retry-failed", post(routes::remote::retry_all_failed_tasks))
        .route("/tasks/cancel", post(routes::remote::cancel_task))
        .route(
            "/reporting/reports",
            get(routes::reporting::list_reports).post(routes::reporting::create_report),
        )
        .route(
            "/reporting/reports/{id}",
            axum::routing::patch(routes::reporting::update_report)
                .delete(routes::reporting::delete_report),
        )
        .route("/reporting/run", post(routes::reporting::run_report))
        .route(
            "/reporting/dashboards",
            get(routes::reporting::list_dashboards).post(routes::reporting::create_dashboard),
        )
        .route(
            "/reporting/dashboards/{id}",
            axum::routing::patch(routes::reporting::update_dashboard)
                .delete(routes::reporting::delete_dashboard),
        )
        .route("/map/devices", get(routes::map::list_map_devices))
        .route(
            "/map/devices/{id}/history",
            get(routes::map::device_location_history),
        )
        .route(
            "/map/devices/{id}/missing",
            axum::routing::patch(routes::map::set_device_missing),
        )
        .route(
            "/map/devices/{id}/location",
            axum::routing::patch(routes::map::set_device_location),
        )
        .route(
            "/map/devices/{id}/locate-ip",
            post(routes::map::locate_device_ip),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ));

    let api = public.merge(protected).with_state(state.clone());

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let mut app = Router::new()
        .nest("/api", api)
        .merge(routes::downloads::router(state.clone()))
        .layer(DefaultBodyLimit::max(260 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(cors)
        .layer(TraceLayer::new_for_http());

    let index = web_dir.join("index.html");
    if index.exists() {
        app = app.fallback_service(
            ServeDir::new(&web_dir)
                .precompressed_gzip()
                .fallback(ServeFile::new(index)),
        );
    } else {
        app = app.route(
            "/",
            get(|| async {
                "OpenEndpoint API is running. Build the web UI with `npm run build` in ./web."
            }),
        );
        tracing::warn!(?web_dir, "web UI not found; serving API only");
    }

    let bind = std::env::var("OPENENDPOINT_BIND").unwrap_or_else(|_| "0.0.0.0:5555".into());
    let addr: SocketAddr = bind.parse()?;
    tracing::info!(
        %addr,
        version = env!("CARGO_PKG_VERSION"),
        "OpenEndpoint server listening"
    );

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

fn build_pg_connect_options() -> anyhow::Result<PgConnectOptions> {
    if let Ok(host) = std::env::var("OPENENDPOINT_PGHOST").or_else(|_| std::env::var("PGHOST")) {
        if !host.trim().is_empty() {
            let port = std::env::var("OPENENDPOINT_PGPORT")
                .or_else(|_| std::env::var("PGPORT"))
                .ok()
                .and_then(|v| v.parse::<u16>().ok())
                .unwrap_or(5432);
            let user = std::env::var("OPENENDPOINT_PGUSER")
                .or_else(|_| std::env::var("PGUSER"))
                .unwrap_or_else(|_| "openendpoint".into());
            let password = std::env::var("OPENENDPOINT_PGPASSWORD")
                .or_else(|_| std::env::var("PGPASSWORD"))
                .unwrap_or_default();
            let database = std::env::var("OPENENDPOINT_PGDATABASE")
                .or_else(|_| std::env::var("PGDATABASE"))
                .unwrap_or_else(|_| "openendpoint".into());
            return Ok(PgConnectOptions::new()
                .host(host.trim())
                .port(port)
                .username(&user)
                .password(&password)
                .database(&database));
        }
    }

    let db_url = std::env::var("OPENENDPOINT_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .unwrap_or_else(|_| {
            "postgres://openendpoint:openendpoint@127.0.0.1:5432/openendpoint".into()
        });
    Ok(PgConnectOptions::from_str(&db_url)?)
}

async fn connect_postgres(opts: PgConnectOptions, max_conns: u32) -> anyhow::Result<sqlx::PgPool> {
    let mut last_err = None;
    for attempt in 1..=12 {
        match PgPoolOptions::new()
            .max_connections(max_conns)
            .acquire_timeout(Duration::from_secs(10))
            .idle_timeout(Duration::from_secs(300))
            .connect_with(opts.clone())
            .await
        {
            Ok(pool) => return Ok(pool),
            Err(e) => {
                tracing::warn!(
                    attempt,
                    error = %e,
                    "waiting for PostgreSQL to become available"
                );
                last_err = Some(e);
                tokio::time::sleep(Duration::from_millis(500 * attempt as u64)).await;
            }
        }
    }
    Err(anyhow::anyhow!(
        "failed to connect to PostgreSQL: {}",
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

fn load_jwt_secret(data_dir: &PathBuf) -> anyhow::Result<String> {
    if let Ok(s) = std::env::var("OPENENDPOINT_JWT_SECRET") {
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

/// Create or recover the administrator account from `OPENENDPOINT_ADMIN_*`.
async fn ensure_env_admin(state: &SharedState) -> anyhow::Result<()> {
    let username = std::env::var("OPENENDPOINT_ADMIN_USERNAME")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "admin".to_string());
    let password = std::env::var("OPENENDPOINT_ADMIN_PASSWORD").unwrap_or_default();
    if password.is_empty() {
        return Ok(());
    }
    if password.len() < 8 {
        anyhow::bail!("OPENENDPOINT_ADMIN_PASSWORD must be at least 8 characters");
    }
    if username.len() < 3
        || username.len() > 64
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        anyhow::bail!(
            "OPENENDPOINT_ADMIN_USERNAME must be 3-64 characters and contain only letters, numbers, dots, dashes and underscores"
        );
    }

    let sync = env_bool("OPENENDPOINT_ADMIN_SYNC", false);
    let existing: Option<(String, String, String, bool)> = sqlx::query_as(
        "SELECT id, password_hash, role, disabled FROM users WHERE username = $1",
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
            sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
                .bind(new_hash)
                .bind(&id)
                .execute(&state.db)
                .await?;
            tracing::warn!(
                %username,
                "administrator password reset from OPENENDPOINT_ADMIN_PASSWORD"
            );
        }
        if role != "admin" || disabled {
            sqlx::query("UPDATE users SET role = 'admin', disabled = FALSE WHERE id = $1")
                .bind(&id)
                .execute(&state.db)
                .await?;
            state.cache.del(&format!("oe:user:{id}")).await;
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
            "OPENENDPOINT_ADMIN_USERNAME does not exist and OPENENDPOINT_ADMIN_SYNC is false; leaving existing accounts unchanged"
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
         VALUES ($1, $2, $3, $4, $5, FALSE)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&hash)
    .bind("admin")
    .bind(openendpoint_common::now_ms())
    .execute(&state.db)
    .await?;
    tracing::warn!(%username, "created administrator account from environment");
    Ok(())
}

async fn bootstrap(state: &SharedState) -> anyhow::Result<()> {
    let env_public_url = std::env::var("OPENENDPOINT_PUBLIC_URL")
        .ok()
        .and_then(|v| openendpoint_common::normalize_server_url(&v).ok())
        .unwrap_or_default();
    let defaults = [
        ("site_name", "openendpoint"),
        ("public_url", env_public_url.as_str()),
        ("auto_migrate_agents", "false"),
        ("agent_auto_update", "false"),
        ("alerting_enabled", "true"),
        ("electricity_rate", "0.87"),
        ("currency", "USD"),
        ("telegram_enabled", "false"),
        ("telegram_bot_token", ""),
        ("telegram_chat_id", ""),
        ("retention_days", "90"),
        ("trash_auto_destruct_days", "30"),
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
        if get_setting(state, k).await?.is_none() {
            set_setting(state, k, v).await?;
        }
    }
    if get_setting(state, "enrollment_key").await?.is_none() {
        use rand::RngCore;
        let mut buf = [0u8; 18];
        rand::thread_rng().fill_bytes(&mut buf);
        let key = format!("oe_enroll_{}", hex::encode(buf));
        set_setting(state, "enrollment_key", &key).await?;
        tracing::warn!("generated enrollment key: {key}");
    }

    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM alert_rules")
        .fetch_one(&state.db)
        .await?;
    if count.0 == 0 {
        let now = openendpoint_common::now_ms();
        let rules = [
            ("High CPU usage", "cpu", "gt", 90.0, "warning", 900i64, true),
            ("High memory usage", "memory", "gt", 90.0, "warning", 900, true),
            ("CPU temperature critical", "cpu_temp", "gt", 85.0, "critical", 600, true),
            ("GPU temperature critical", "gpu_temp", "gt", 85.0, "critical", 600, true),
            ("System power spike", "system_power", "gt", 650.0, "warning", 1800, true),
            ("Disk almost full", "disk", "gt", 92.0, "warning", 3600, true),
            ("Suspicious security event", "security_log", "gt", 0.0, "security", 300, true),
            ("Agent offline", "agent_offline", "gt", 300.0, "critical", 600, true),
        ];
        for (name, kind, op, threshold, severity, cooldown, enabled) in rules {
            sqlx::query(
                "INSERT INTO alert_rules (id, name, kind, operator, threshold, severity, cooldown_secs, enabled, telegram, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, TRUE, $9)",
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
    routes::log_rules::seed_builtin_templates(state).await?;
    routes::inventory::seed_default_columns(state).await?;
    routes::hw_history::seed_initial_hardware_parts(state).await?;
    Ok(())
}

async fn background_tasks(state: SharedState) {
    let mut cleanup = tokio::time::interval(Duration::from_secs(6 * 3600));
    cleanup.tick().await;
    let mut offline = tokio::time::interval(Duration::from_secs(60));
    offline.tick().await;
    let mut hw_sweep = tokio::time::interval(Duration::from_secs(15 * 60));
    hw_sweep.tick().await;
    let mut trash_sweep = tokio::time::interval(Duration::from_secs(5 * 60));
    trash_sweep.tick().await;
    loop {
        tokio::select! {
            _ = trash_sweep.tick() => {
                match routes::agents::sweep_trashed_auto_destruct(&state).await {
                    Ok(n) if n > 0 => tracing::info!(count = n, "auto-triggered self-destruct for expired trashed devices"),
                    Err(e) => tracing::warn!(error = %e, "trash auto-destruct sweep failed"),
                    _ => {}
                }
            }
            _ = hw_sweep.tick() => {
                if let Ok(promoted) = routes::hw_history::promote_all_expired(&state).await {
                    if promoted > 0 {
                        tracing::info!(promoted, "archived hardware changes past 24h confirmation window");
                    }
                }
            }
            _ = cleanup.tick() => {
                let days = state::get_u64(&state, "retention_days", 90).await as i64;
                let cutoff = openendpoint_common::now_ms() - days * 86_400_000;
                match sqlx::query("DELETE FROM metrics WHERE ts < $1").bind(cutoff).execute(&state.db).await {
                    Ok(r) => tracing::info!(deleted = r.rows_affected(), "metrics retention sweep"),
                    Err(e) => tracing::warn!(error = %e, "metrics cleanup failed"),
                }
                let _ = sqlx::query("DELETE FROM logs WHERE ts < $1").bind(cutoff).execute(&state.db).await;
                let alert_cutoff = openendpoint_common::now_ms() - 365 * 86_400_000;
                let _ = sqlx::query("DELETE FROM alerts WHERE created_at < $1").bind(alert_cutoff).execute(&state.db).await;
                let _ = sqlx::query("DELETE FROM notification_log WHERE ts < $1").bind(alert_cutoff).execute(&state.db).await;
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
