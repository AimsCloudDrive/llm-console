mod api;
mod audit;
mod auth;
mod config;
mod control;
mod error;
mod gateway;
mod registry;
mod sampler;
mod sso;
mod state;
mod util;

use crate::config::Config;
use crate::state::AppState;
use crate::sso::SsoClient;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use mongodb::bson::doc;
use mongodb::options::IndexOptions;
use mongodb::{Client, Database, IndexModel};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tower_http::services::{ServeDir, ServeFile};

async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    let (pending, oldest) = audit::outbox_health_async(&state).await;
    Json(json!({
        "ok": true,
        "audit_outbox_pending": pending,
        "audit_outbox_oldest_pending_at": oldest,
        "now": util::now_ms(),
    }))
}

async fn api_not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"code": "not_found", "error": "接口不存在"})),
    )
}

async fn ensure_indexes(db: &Database, cfg: &Config) -> anyhow::Result<()> {
    let requests: mongodb::Collection<mongodb::bson::Document> = db.collection("requests");
    let _ = requests
        .create_index(
            IndexModel::builder()
                .keys(doc! { "request_id": 1 })
                .options(IndexOptions::builder().unique(true).build())
                .build(),
        )
        .await;
    for key in [
        doc! { "ts_start": -1 },
        doc! { "status": 1 },
        doc! { "client_ip": 1 },
        doc! { "model": 1 },
        doc! { "ts_start": -1, "status": 1 },
    ] {
        let _ = requests
            .create_index(IndexModel::builder().keys(key).build())
            .await;
    }

    let audit_logs: mongodb::Collection<mongodb::bson::Document> = db.collection("audit_logs");
    for key in [
        doc! { "ts": -1 },
        doc! { "event_id": 1 },
        doc! { "action": 1 },
        doc! { "outcome": 1 },
    ] {
        let _ = audit_logs
            .create_index(IndexModel::builder().keys(key).build())
            .await;
    }

    let outbox: mongodb::Collection<mongodb::bson::Document> = db.collection("audit_outbox");
    for key in [
        doc! { "status": 1, "next_retry_at": 1 },
        doc! { "created_at": 1 },
        doc! { "sent_at": 1 },
    ] {
        let _ = outbox
            .create_index(IndexModel::builder().keys(key).build())
            .await;
    }

    let gpu_samples: mongodb::Collection<mongodb::bson::Document> = db.collection("gpu_samples");
    let ttl_secs = cfg.gpu.retention_days.max(1) as u64 * 24 * 3600;
    let _ = gpu_samples
        .create_index(
            IndexModel::builder()
                .keys(doc! { "ts": 1 })
                .options(
                    IndexOptions::builder()
                        .expire_after(Some(Duration::from_secs(ttl_secs)))
                        .build(),
                )
                .build(),
        )
        .await;

    let service_events: mongodb::Collection<mongodb::bson::Document> =
        db.collection("service_events");
    let _ = service_events
        .create_index(IndexModel::builder().keys(doc! { "ts": -1 }).build())
        .await;

    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    let mut config_path = "/opt/llm-console/config/llm-console.toml".to_string();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--config" && i + 1 < args.len() {
            config_path = args[i + 1].clone();
            i += 2;
        } else {
            i += 1;
        }
    }
    let cfg = Config::load(&config_path)?;
    tracing::info!(
        gateway = %cfg.server.gateway_listen,
        admin = %cfg.server.admin_listen,
        upstream = %cfg.server.upstream,
        "启动 llm-console"
    );

    let mongo_client = Client::with_uri_str(&cfg.mongo.uri).await?;
    let db = mongo_client.database(&cfg.mongo.db);
    if let Err(err) = ensure_indexes(&db, &cfg).await {
        tracing::warn!(error = %err, "创建索引失败");
    }
    let sso = SsoClient::from_config(&cfg);
    let state = Arc::new(AppState::new(cfg.clone(), db, sso));

    {
        let state_bg = state.clone();
        tokio::spawn(async move { audit::run_outbox_worker(state_bg).await });
    }
    {
        let state_bg = state.clone();
        tokio::spawn(async move { sampler::run(state_bg).await });
    }

    let public_api = Router::new()
        .route("/health", get(health))
        .route("/auth/sso/config", get(api::auth::sso_config))
        .route("/auth/sso/callback", post(api::auth::sso_callback))
        .route("/auth/sso/refresh", post(api::auth::sso_refresh))
        .with_state(state.clone());

    let protected_api = Router::new()
        .route("/auth/me", get(api::auth::me))
        .route("/overview", get(api::admin::overview))
        .route("/gpu", get(api::admin::gpu))
        .route("/slots", get(api::admin::slots))
        .route("/requests", get(api::admin::list_requests))
        .route("/requests/cancel-all", post(api::admin::cancel_all))
        .route("/requests/:id", get(api::admin::request_detail))
        .route("/requests/:id/cancel", post(api::admin::cancel_request))
        .route("/history", get(api::admin::history))
        .route("/history/export", get(api::admin::history_export))
        .route("/audit", get(api::admin::audit_logs))
        .route("/playground/chat", post(api::admin::playground_chat))
        .route("/control/llama/status", get(api::admin::control_status))
        .route("/control/llama/:action", post(api::admin::control_action))
        .route("/stream", get(api::stream::stream_sse))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_sso,
        ))
        .with_state(state.clone());

    let api_router = Router::new()
        .merge(public_api)
        .merge(protected_api)
        .fallback(api_not_found);

    let web_dir = state.cfg.server.web_dir.clone();
    let index_file = format!("{}/index.html", web_dir.trim_end_matches('/'));
    let static_service = ServeDir::new(&web_dir).fallback(ServeFile::new(index_file));

    let admin_app = Router::new()
        .nest("/api", api_router)
        .fallback_service(static_service)
        .with_state(state.clone());

    let gateway_app = Router::new()
        .fallback(gateway::handler)
        .with_state(state.clone());

    let admin_addr: SocketAddr = cfg
        .server
        .admin_listen
        .parse()
        .map_err(|e| anyhow::anyhow!("admin_listen 地址无效: {e}"))?;
    let gateway_addr: SocketAddr = cfg
        .server
        .gateway_listen
        .parse()
        .map_err(|e| anyhow::anyhow!("gateway_listen 地址无效: {e}"))?;

    let admin_listener = tokio::net::TcpListener::bind(admin_addr).await?;
    let gateway_listener = tokio::net::TcpListener::bind(gateway_addr).await?;
    tracing::info!(%admin_addr, %gateway_addr, "监听已就绪");

    let admin_task = tokio::spawn(async move {
        if let Err(err) = axum::serve(
            admin_listener,
            admin_app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        {
            tracing::error!(error = %err, "Admin 服务异常退出");
        }
    });
    let gateway_task = tokio::spawn(async move {
        if let Err(err) = axum::serve(
            gateway_listener,
            gateway_app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        {
            tracing::error!(error = %err, "Gateway 服务异常退出");
        }
    });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("收到退出信号");
        }
        _ = admin_task => {}
        _ = gateway_task => {}
    }
    Ok(())
}
