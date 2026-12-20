use crate::audit;
use crate::auth::AuthContext;
use crate::sso::IntrospectOutcome;
use crate::state::AppState;
use crate::util::now_ms;
use async_stream::stream;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Extension;
use futures::Stream;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::interval;

async fn build_tick(state: &AppState) -> Value {
    let health = state.health_snapshot();
    let slots = state.slots_snapshot();
    let busy = slots
        .slots
        .iter()
        .filter(|s| s.get("is_processing").and_then(|v| v.as_bool()).unwrap_or(false))
        .count();
    let total_slots = slots.slots.len();
    let (outbox_pending, outbox_oldest) = audit::outbox_health_async(state).await;
    let now = now_ms();
    let gpu = state.gpu.current();
    json!({
        "overview": {
            "service": state.service_snapshot(),
            "health": health,
            "model": {
                "name": state.cfg.llama.model_name,
                "upstream": state.cfg.server.upstream,
            },
            "slots": {
                "total": total_slots,
                "busy": busy,
                "available": slots.available,
                "ts_ms": slots.ts_ms,
            },
            "active_count": state.registry.len(),
            "queue_len": state.registry.queued_count(),
            "gateway_started_at": state.started_at_ms,
            "uptime_ms": (now - state.started_at_ms).max(0),
            "audit_outbox_pending": outbox_pending,
            "audit_outbox_oldest_pending_at": outbox_oldest,
        },
        "gpu": gpu,
        "slots": slots,
        "active_requests": state.registry.snapshot_json(false),
        "audit_outbox_pending": outbox_pending,
        "now": now,
    })
}

pub async fn stream_sse(
    State(state): State<Arc<AppState>>,
    Extension(ctx): Extension<AuthContext>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let output = stream! {
        let mut ticker = interval(Duration::from_secs(1));
        let mut last_check = Instant::now();
        loop {
            ticker.tick().await;
            if last_check.elapsed() >= Duration::from_secs(30) {
                last_check = Instant::now();
                match state.sso.introspect(&ctx.token).await {
                    IntrospectOutcome::Active(_) => {}
                    _ => {
                        yield Ok(Event::default().event("auth_expired").data("{}"));
                        break;
                    }
                }
            }
            let payload = build_tick(&state).await;
            yield Ok(Event::default().event("tick").data(payload.to_string()));
        }
    };
    Sse::new(output).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}
