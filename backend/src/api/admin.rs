use crate::audit::{self, ActorInfo, AuditRecord};
use crate::auth::AuthContext;
use crate::control;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::{doc_to_json, now_ms, regex_escape, truncate_str};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures::{StreamExt, TryStreamExt};
use mongodb::bson::{doc, Bson, DateTime, Document};
use mongodb::Collection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Debug, Deserialize, Clone, Default)]
pub struct HistoryQuery {
    pub status: Option<String>,
    pub ip: Option<String>,
    pub model: Option<String>,
    pub via: Option<String>,
    pub q: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

fn build_history_filter(q: &HistoryQuery) -> Document {
    let mut filter = Document::new();
    if let Some(status) = q.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if status != "all" && status != "active" && status != "history" {
            filter.insert("status", status);
        }
    }
    if let Some(ip) = q.ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        filter.insert(
            "client_ip",
            doc! { "$regex": regex_escape(ip), "$options": "i" },
        );
    }
    if let Some(model) = q.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        filter.insert("model", model);
    }
    if let Some(via) = q.via.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        filter.insert("via", via);
    }
    let mut ts_filter = Document::new();
    if let Some(from) = q.from {
        ts_filter.insert("$gte", DateTime::from_millis(from));
    }
    if let Some(to) = q.to {
        ts_filter.insert("$lte", DateTime::from_millis(to));
    }
    if !ts_filter.is_empty() {
        filter.insert("ts_start", ts_filter);
    }
    if let Some(keyword) = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = regex_escape(keyword);
        filter.insert(
            "$or",
            vec![
                Bson::Document(doc! { "prompt_text": { "$regex": &pattern, "$options": "i" } }),
                Bson::Document(doc! { "response_text": { "$regex": &pattern, "$options": "i" } }),
            ],
        );
    }
    filter
}

fn strip_heavy_fields(mut doc: Document) -> Value {
    doc.remove("request_body");
    doc.remove("response_body");
    doc.remove("raw_sse");
    doc_to_json(&doc)
}

fn filter_summary(q: &HistoryQuery) -> Value {
    json!({
        "status": q.status,
        "ip": q.ip,
        "model": q.model,
        "via": q.via,
        "from": q.from,
        "to": q.to,
        "has_keyword": q.q.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false),
    })
}

async fn query_history(state: &AppState, q: &HistoryQuery) -> ApiResult<Value> {
    let filter = build_history_filter(q);
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 100);
    let requests: Collection<Document> = state.db.collection("requests");
    let total = requests.count_documents(filter.clone()).await? as i64;
    let skip = ((page - 1) * page_size) as u64;
    let mut cursor = requests
        .find(filter)
        .sort(doc! { "ts_start": -1 })
        .skip(skip)
        .limit(page_size)
        .await?;
    let mut items = Vec::new();
    while let Some(d) = cursor.try_next().await? {
        items.push(strip_heavy_fields(d));
    }
    Ok(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
    }))
}

pub async fn overview(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let service = if let Some(cached) = state.service_snapshot() {
        cached
    } else {
        control::status(&state).await
    };
    let health = state.health_snapshot();
    let slots = state.slots_snapshot();
    let busy = slots
        .slots
        .iter()
        .filter(|s| s.get("is_processing").and_then(|v| v.as_bool()).unwrap_or(false))
        .count();
    let total_slots = slots.slots.len();
    let (outbox_pending, outbox_oldest) = audit::outbox_health_async(&state).await;
    let now = now_ms();
    let events: Collection<Document> = state.db.collection("service_events");
    let mut recent_events = Vec::new();
    if let Ok(mut cursor) = events.find(doc! {}).sort(doc! { "ts": -1 }).limit(20).await {
        while let Ok(Some(d)) = cursor.try_next().await {
            recent_events.push(doc_to_json(&d));
        }
    }
    Ok(Json(json!({
        "service": service,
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
        "recent_events": recent_events,
        "now": now,
    })))
}

#[derive(Debug, Deserialize)]
pub struct GpuQuery {
    pub range: Option<String>,
}

pub async fn gpu(
    State(state): State<Arc<AppState>>,
    Query(q): Query<GpuQuery>,
) -> Json<Value> {
    let range = q.range.unwrap_or_else(|| "1m".to_string());
    let range_ms = match range.as_str() {
        "10m" => 600_000,
        _ => 60_000,
    };
    let current = state.gpu.current();
    let history = state.gpu.history(range_ms);
    Json(json!({
        "range": if range == "10m" { "10m" } else { "1m" },
        "current": current,
        "history": history,
        "available": current.is_some(),
    }))
}

pub async fn slots(State(state): State<Arc<AppState>>) -> Json<crate::state::SlotSnapshot> {
    Json(state.slots_snapshot())
}

pub async fn list_requests(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Json<Value>> {
    let status = q.status.as_deref().unwrap_or("active");
    if status == "active" || status.is_empty() {
        let items = state.registry.snapshot_json(false);
        return Ok(Json(json!({
            "items": items,
            "total": items.len(),
            "mode": "active",
        })));
    }
    let mut value = query_history(&state, &q).await?;
    value["mode"] = json!("history");
    Ok(Json(value))
}

pub async fn history(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(query_history(&state, &q).await?))
}

pub async fn request_detail(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if let Some(active) = state.registry.get(&id) {
        return Ok(Json(active.to_json(now_ms(), true)));
    }
    let requests: Collection<Document> = state.db.collection("requests");
    let found = requests
        .find_one(doc! { "request_id": &id })
        .await?;
    match found {
        Some(doc) => Ok(Json(doc_to_json(&doc))),
        None => Err(ApiError::NotFound("请求记录不存在".to_string())),
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct CancelInput {
    pub reason: Option<String>,
}

fn parse_cancel_reason(body: &Bytes) -> Option<String> {
    if body.is_empty() {
        return None;
    }
    serde_json::from_slice::<CancelInput>(body)
        .ok()
        .and_then(|v| v.reason)
        .map(|s| truncate_str(s.trim(), 200))
        .filter(|s| !s.is_empty())
}

pub async fn cancel_request(
    State(state): State<Arc<AppState>>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let reason = parse_cancel_reason(&body);
    let actor = ActorInfo::user(&ctx);
    if let Some(previous_status) = state.registry.cancel(&id, Some(&ctx.user.username), reason.as_deref()) {
        audit::record(
            &state,
            &actor,
            AuditRecord {
                action: "request.cancel",
                outcome: "success",
                target_type: Some("request"),
                target_id: Some(&id),
                detail: json!({ "reason": reason, "status_before": previous_status }),
                reason: reason.as_deref(),
                request_id: Some(&id),
            },
        )
        .await;
        return Ok(Json(json!({
            "ok": true,
            "request_id": id,
            "status": "cancelling",
            "previous_status": previous_status,
            "idempotent": false,
        })));
    }
    let requests: Collection<Document> = state.db.collection("requests");
    let existing = requests.find_one(doc! { "request_id": &id }).await?;
    match existing {
        Some(doc) => {
            let current_status = doc.get_str("status").unwrap_or("unknown").to_string();
            let endpoint = doc.get_str("endpoint").unwrap_or("").to_string();
            audit::record(
                &state,
                &actor,
                AuditRecord {
                    action: "request.cancel",
                    outcome: "success",
                    target_type: Some("request"),
                    target_id: Some(&id),
                    detail: json!({
                        "reason": reason,
                        "noop": true,
                        "status": current_status,
                        "endpoint": endpoint,
                    }),
                    reason: reason.as_deref(),
                    request_id: Some(&id),
                },
            )
            .await;
            Ok(Json(json!({
                "ok": true,
                "request_id": id,
                "status": current_status,
                "idempotent": true,
            })))
        }
        None => {
            audit::record(
                &state,
                &actor,
                AuditRecord {
                    action: "request.cancel",
                    outcome: "failure",
                    target_type: Some("request"),
                    target_id: Some(&id),
                    detail: json!({ "reason": reason, "error": "not_found" }),
                    reason: reason.as_deref(),
                    request_id: Some(&id),
                },
            )
            .await;
            Err(ApiError::NotFound("请求不存在".to_string()))
        }
    }
}

pub async fn cancel_all(
    State(state): State<Arc<AppState>>,
    Extension(ctx): Extension<AuthContext>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let reason = parse_cancel_reason(&body);
    let cancelled = state
        .registry
        .cancel_all(Some(&ctx.user.username), reason.as_deref());
    let ids: Vec<String> = cancelled.iter().map(|(id, _)| id.clone()).collect();
    let actor = ActorInfo::user(&ctx);
    audit::record(
        &state,
        &actor,
        AuditRecord {
            action: "request.cancel_all",
            outcome: "success",
            target_type: Some("requests"),
            target_id: None,
            detail: json!({
                "reason": reason,
                "count": cancelled.len(),
                "request_ids": ids.iter().take(100).collect::<Vec<_>>(),
            }),
            reason: reason.as_deref(),
            request_id: None,
        },
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "count": cancelled.len(),
        "request_ids": ids,
    })))
}

pub async fn history_export(
    State(state): State<Arc<AppState>>,
    Extension(ctx): Extension<AuthContext>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Response> {
    let filter = build_history_filter(&q);
    let requests: Collection<Document> = state.db.collection("requests");
    let mut cursor = requests
        .find(filter)
        .sort(doc! { "ts_start": -1 })
        .limit(5000)
        .await?;
    let mut items = Vec::new();
    while let Some(d) = cursor.try_next().await? {
        items.push(doc_to_json(&d));
    }
    let export = json!({
        "exported_at": now_ms(),
        "count": items.len(),
        "filters": filter_summary(&q),
        "items": items,
    });
    let actor = ActorInfo::user(&ctx);
    audit::record(
        &state,
        &actor,
        AuditRecord {
            action: "history.export",
            outcome: "success",
            target_type: Some("history"),
            target_id: None,
            detail: json!({
                "count": export["count"],
                "filters": filter_summary(&q),
            }),
            reason: None,
            request_id: None,
        },
    )
    .await;
    let filename = format!("llm-console-history-{}.json", now_ms());
    let payload = serde_json::to_string_pretty(&export).unwrap_or_else(|_| "{}".to_string());
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .body(axum::body::Body::from(payload))
        .map_err(|e| ApiError::Internal(e.to_string()))
}

#[derive(Debug, Deserialize, Default)]
pub struct AuditQuery {
    pub action: Option<String>,
    pub outcome: Option<String>,
    pub username: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

pub async fn audit_logs(
    State(state): State<Arc<AppState>>,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Json<Value>> {
    let mut filter = Document::new();
    if let Some(action) = q.action.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        filter.insert("action", action);
    }
    if let Some(outcome) = q.outcome.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        filter.insert("outcome", outcome);
    }
    if let Some(username) = q.username.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        filter.insert("actor_username", username);
    }
    let mut ts_filter = Document::new();
    if let Some(from) = q.from {
        ts_filter.insert("$gte", DateTime::from_millis(from));
    }
    if let Some(to) = q.to {
        ts_filter.insert("$lte", DateTime::from_millis(to));
    }
    if !ts_filter.is_empty() {
        filter.insert("ts", ts_filter);
    }
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 100);
    let (items, total) = audit::list_logs(&state, filter, page, page_size).await?;
    let (pending, oldest) = audit::outbox_health_async(&state).await;
    let outbox_status = state
        .outbox_status
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
        "outbox_pending": pending,
        "outbox_oldest_pending_at": oldest,
        "outbox_status": outbox_status,
    })))
}

pub async fn playground_chat(
    State(state): State<Arc<AppState>>,
    Extension(ctx): Extension<AuthContext>,
    Json(mut payload): Json<Value>,
) -> Response {
    let actor = ActorInfo::user(&ctx);
    if !payload.is_object() {
        return ApiError::BadRequest("请求体必须为 JSON 对象".to_string()).into_response();
    }
    let messages = payload
        .get("messages")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if messages.is_empty() {
        return ApiError::BadRequest("messages 不能为空".to_string()).into_response();
    }
    let model = payload
        .get("model")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| state.cfg.llama.model_name.clone());
    let stream = payload
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("model".to_string(), json!(model));
        obj.insert("stream".to_string(), json!(stream));
    }
    let Some(api_key) = state.cfg.read_api_key() else {
        audit::record(
            &state,
            &actor,
            AuditRecord {
                action: "playground.chat",
                outcome: "failure",
                target_type: Some("model"),
                target_id: Some(&model),
                detail: json!({ "error": "api_key_unavailable", "stream": stream }),
                reason: None,
                request_id: None,
            },
        )
        .await;
        return ApiError::ServiceUnavailable("无法读取 llama-server API Key".to_string())
            .into_response();
    };
    let url = format!("{}/v1/chat/completions", state.cfg.server.gateway_url);
    let mut req = state
        .proxy_http
        .post(&url)
        .bearer_auth(&api_key)
        .header("x-llm-console-internal", &state.internal_token)
        .header("x-llm-console-via", "playground")
        .header("x-llm-console-actor-sub", &ctx.user.sub)
        .header("x-llm-console-actor-username", &ctx.user.username)
        .header("user-agent", "llm-console-playground");
    if let Some(ip) = &ctx.ip {
        req = req.header("x-forwarded-for", ip);
    }
    let resp = match req.json(&payload).send().await {
        Ok(r) => r,
        Err(err) => {
            let message = truncate_str(&err.to_string(), 200);
            audit::record(
                &state,
                &actor,
                AuditRecord {
                    action: "playground.chat",
                    outcome: "failure",
                    target_type: Some("model"),
                    target_id: Some(&model),
                    detail: json!({ "error": message, "stream": stream }),
                    reason: None,
                    request_id: None,
                },
            )
            .await;
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"code": "upstream_error", "error": "网关暂不可用"})),
            )
                .into_response();
        }
    };
    let status = resp.status();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    audit::record(
        &state,
        &actor,
        AuditRecord {
            action: "playground.chat",
            outcome: if status.is_success() { "success" } else { "failure" },
            target_type: Some("model"),
            target_id: Some(&model),
            detail: json!({
                "stream": stream,
                "model": model,
                "messages": messages.len(),
                "http_status": status.as_u16(),
            }),
            reason: None,
            request_id: None,
        },
    )
    .await;

    if content_type.contains("text/event-stream") && status.is_success() {
        let stream_body = resp.bytes_stream().map(|item| {
            item.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
        });
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CACHE_CONTROL, "no-cache")
            .header("x-accel-buffering", "no")
            .body(axum::body::Body::from_stream(stream_body))
            .unwrap_or_else(|_| {
                (StatusCode::BAD_GATEWAY, "构造响应失败").into_response()
            });
    }
    match resp.bytes().await {
        Ok(bytes) => Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, content_type)
            .body(axum::body::Body::from(bytes.to_vec()))
            .unwrap_or_else(|_| (StatusCode::BAD_GATEWAY, "构造响应失败").into_response()),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"code": "upstream_error", "error": format!("读取上游响应失败: {err}")})),
        )
            .into_response(),
    }
}

pub async fn control_status(State(state): State<Arc<AppState>>) -> Json<Value> {
    let st = control::status(&state).await;
    state.set_service_snapshot(st.clone());
    Json(json!({ "service": st }))
}

pub async fn control_action(
    State(state): State<Arc<AppState>>,
    Extension(ctx): Extension<AuthContext>,
    Path(action): Path<String>,
) -> ApiResult<Json<Value>> {
    if !matches!(action.as_str(), "start" | "stop" | "restart") {
        return Err(ApiError::BadRequest("不支持的服务操作".to_string()));
    }
    let actor = ActorInfo::user(&ctx);
    let action_name = format!("service.{}", action);
    let unit = state.cfg.llama.unit.clone();
    match control::run_action(&state, &action).await {
        Ok(status) => {
            audit::record(
                &state,
                &actor,
                AuditRecord {
                    action: &action_name,
                    outcome: "success",
                    target_type: Some("service"),
                    target_id: Some(&unit),
                    detail: json!({
                        "action": action,
                        "active": status.active,
                        "state": status.state,
                    }),
                    reason: None,
                    request_id: None,
                },
            )
            .await;
            let event = match action.as_str() {
                "start" => "started",
                "stop" => "stopped",
                _ => "restarted",
            };
            control::record_event(&state, "llama-server", event, Some(&format!("by {}", ctx.user.username))).await;
            Ok(Json(json!({ "ok": true, "action": action, "service": status })))
        }
        Err(err) => {
            let message = truncate_str(&err, 300);
            audit::record(
                &state,
                &actor,
                AuditRecord {
                    action: &action_name,
                    outcome: "failure",
                    target_type: Some("service"),
                    target_id: Some(&unit),
                    detail: json!({ "action": action, "error": message }),
                    reason: None,
                    request_id: None,
                },
            )
            .await;
            Err(ApiError::Upstream {
                status: StatusCode::BAD_GATEWAY,
                message,
            })
        }
    }
}
