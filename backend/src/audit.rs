use crate::auth::AuthContext;
use crate::state::AppState;
use crate::util::{doc_to_json, gen_id, json_to_bson, now_ms, truncate_str};
use futures::TryStreamExt;
use mongodb::bson::{doc, Bson, DateTime};
use mongodb::Collection;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::interval;

#[derive(Debug, Clone, Default)]
pub struct ActorInfo {
    pub actor_type: String,
    pub actor_sub: Option<String>,
    pub actor_username: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

impl ActorInfo {
    pub fn user(ctx: &AuthContext) -> Self {
        Self {
            actor_type: "user".to_string(),
            actor_sub: Some(ctx.user.sub.clone()),
            actor_username: Some(ctx.user.username.clone()),
            ip: ctx.ip.clone(),
            user_agent: ctx.user_agent.clone(),
        }
    }

    pub fn system() -> Self {
        Self {
            actor_type: "system".to_string(),
            ..Default::default()
        }
    }
}

pub struct AuditRecord<'a> {
    pub action: &'a str,
    pub outcome: &'a str,
    pub target_type: Option<&'a str>,
    pub target_id: Option<&'a str>,
    pub detail: Value,
    pub reason: Option<&'a str>,
    pub request_id: Option<&'a str>,
}

/// 同时写入本地 audit_logs 与 audit_outbox（由后台 worker 批量上报门户）。
pub async fn record(state: &AppState, actor: &ActorInfo, record: AuditRecord<'_>) {
    let event_id = gen_id();
    let ts = now_ms();
    let detail = if record.detail.is_null() {
        json!({})
    } else {
        record.detail
    };
    let local_doc = doc! {
        "_id": mongodb::bson::oid::ObjectId::new(),
        "event_id": &event_id,
        "ts": DateTime::from_millis(ts),
        "actor_type": &actor.actor_type,
        "actor_sub": actor.actor_sub.clone().map(Bson::String).unwrap_or(Bson::Null),
        "actor_username": actor.actor_username.clone().map(Bson::String).unwrap_or(Bson::Null),
        "action": record.action,
        "target_type": record.target_type.map(|s| Bson::String(s.to_string())).unwrap_or(Bson::Null),
        "target_id": record.target_id.map(|s| Bson::String(s.to_string())).unwrap_or(Bson::Null),
        "outcome": record.outcome,
        "detail": json_to_bson(&detail),
        "reason": record.reason.map(|s| Bson::String(s.to_string())).unwrap_or(Bson::Null),
        "client_ip": actor.ip.clone().map(Bson::String).unwrap_or(Bson::Null),
        "user_agent": actor.user_agent.clone().map(Bson::String).unwrap_or(Bson::Null),
        "request_id": record.request_id.map(|s| Bson::String(s.to_string())).unwrap_or(Bson::Null),
    };
    let logs: Collection<mongodb::bson::Document> = state.db.collection("audit_logs");
    if let Err(err) = logs.insert_one(local_doc).await {
        tracing::error!(error = %err, "写入本地审计日志失败");
    }

    let payload = doc! {
        "event_id": &event_id,
        "occurred_at": ts,
        "actor_type": &actor.actor_type,
        "actor_sub": actor.actor_sub.clone().map(Bson::String).unwrap_or(Bson::Null),
        "action": record.action,
        "target_type": record.target_type.map(|s| Bson::String(s.to_string())).unwrap_or(Bson::Null),
        "target_id": record.target_id.map(|s| Bson::String(s.to_string())).unwrap_or(Bson::Null),
        "outcome": record.outcome,
        "detail": json_to_bson(&detail),
        "request_id": record.request_id.map(|s| Bson::String(s.to_string())).unwrap_or(Bson::Null),
        "ip": actor.ip.clone().map(Bson::String).unwrap_or(Bson::Null),
        "user_agent": actor.user_agent.clone().map(Bson::String).unwrap_or(Bson::Null),
    };
    let outbox_doc = doc! {
        "_id": &event_id,
        "payload": payload,
        "status": "pending",
        "attempts": 0i32,
        "next_retry_at": ts,
        "created_at": ts,
    };
    let outbox: Collection<mongodb::bson::Document> = state.db.collection("audit_outbox");
    if let Err(err) = outbox.insert_one(outbox_doc).await {
        tracing::error!(error = %err, "写入 audit_outbox 失败");
    }
}

pub async fn outbox_health_async(state: &AppState) -> (i64, Option<i64>) {
    let outbox: Collection<mongodb::bson::Document> = state.db.collection("audit_outbox");
    let pending = outbox
        .count_documents(doc! { "status": "pending" })
        .await
        .unwrap_or(0) as i64;
    let oldest = match outbox
        .find(doc! { "status": "pending" })
        .sort(doc! { "created_at": 1 })
        .limit(1)
        .await
    {
        Ok(mut cursor) => cursor
            .try_next()
            .await
            .ok()
            .flatten()
            .and_then(|d| d.get("created_at").and_then(|v| v.as_i64())),
        Err(_) => None,
    };
    (pending, oldest)
}

pub async fn run_outbox_worker(state: Arc<AppState>) {
    let flush_ms = state.cfg.audit.flush_interval_ms.max(500);
    let mut ticker = interval(Duration::from_millis(flush_ms));
    let mut cleanup_ticker = interval(Duration::from_secs(3600));
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if let Err(err) = flush_once(&state).await {
                    tracing::warn!(error = %err, "审计 outbox 上报循环异常");
                }
            }
            _ = cleanup_ticker.tick() => {
                cleanup_sent(&state).await;
            }
        }
    }
}

async fn flush_once(state: &AppState) -> Result<(), String> {
    let outbox: Collection<mongodb::bson::Document> = state.db.collection("audit_outbox");
    let limit = state.cfg.audit.batch_size.max(1).min(100) as i64;
    let now = now_ms();
    let mut cursor = outbox
        .find(doc! { "status": "pending", "next_retry_at": { "$lte": now } })
        .sort(doc! { "created_at": 1 })
        .limit(limit)
        .await
        .map_err(|e| e.to_string())?;
    let mut docs = Vec::new();
    while let Some(d) = cursor.try_next().await.map_err(|e| e.to_string())? {
        docs.push(d);
    }
    if docs.is_empty() {
        return Ok(());
    }

    let mut ids = Vec::new();
    let mut events = Vec::new();
    for d in &docs {
        if let Some(id) = d.get("_id").and_then(|v| v.as_str()) {
            ids.push(id.to_string());
        }
        if let Some(payload) = d.get("payload") {
            events.push(crate::util::bson_to_json(payload));
        }
    }
    if events.is_empty() {
        return Ok(());
    }

    let now = now_ms();
    if let Ok(mut guard) = state.outbox_status.lock() {
        guard.last_attempt_at = Some(now);
    }

    match state.sso.report_audit(events).await {
        Ok((accepted, duplicates)) => {
            let sent_at = now_ms();
            let _ = outbox
                .update_many(
                    doc! { "_id": { "$in": &ids } },
                    doc! { "$set": { "status": "sent", "sent_at": sent_at, "last_error": Bson::Null } },
                )
                .await;
            if let Ok(mut guard) = state.outbox_status.lock() {
                guard.last_success_at = Some(sent_at);
                guard.last_error = None;
            }
            tracing::debug!(accepted, duplicates, "审计事件已上报门户");
            Ok(())
        }
        Err(err) => {
            let message = truncate_str(&err, 300);
            tracing::warn!(error = %message, "审计事件上报失败，稍后重试");
            if let Ok(mut guard) = state.outbox_status.lock() {
                guard.last_error = Some(message.clone());
                guard.last_error_at = Some(now);
            }
            for d in &docs {
                let id = match d.get("_id").and_then(|v| v.as_str()) {
                    Some(id) => id.to_string(),
                    None => continue,
                };
                let attempts = d.get("attempts").and_then(|v| v.as_i64()).unwrap_or(0) + 1;
                let exp = 1u64 << (attempts.min(10) as u32);
                let delay_secs = exp.min(state.cfg.audit.retry_max_seconds.max(1));
                let next_retry = now + (delay_secs as i64) * 1000;
                let _ = outbox
                    .update_one(
                        doc! { "_id": &id },
                        doc! {
                            "$set": {
                                "attempts": attempts as i32,
                                "next_retry_at": next_retry,
                                "last_error": &message,
                            }
                        },
                    )
                    .await;
            }
            Ok(())
        }
    }
}

async fn cleanup_sent(state: &AppState) {
    let days = state.cfg.audit.sent_retention_days.max(1);
    let cutoff = now_ms() - days * 24 * 3600 * 1000;
    let outbox: Collection<mongodb::bson::Document> = state.db.collection("audit_outbox");
    let _ = outbox
        .delete_many(doc! { "status": "sent", "sent_at": { "$lt": cutoff } })
        .await;
}

pub async fn list_logs(
    state: &AppState,
    filter: mongodb::bson::Document,
    page: i64,
    page_size: i64,
) -> Result<(Vec<Value>, i64), mongodb::error::Error> {
    let logs: Collection<mongodb::bson::Document> = state.db.collection("audit_logs");
    let total = logs.count_documents(filter.clone()).await? as i64;
    let skip = ((page.max(1) - 1) * page_size) as u64;
    let mut cursor = logs
        .find(filter)
        .sort(doc! { "ts": -1 })
        .skip(skip)
        .limit(page_size)
        .await?;
    let mut items = Vec::new();
    while let Some(d) = cursor.try_next().await? {
        items.push(doc_to_json(&d));
    }
    Ok((items, total))
}
