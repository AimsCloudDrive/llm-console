use crate::registry::{ActiveRequest, CancelHandle};
use crate::state::AppState;
use crate::util::{client_ip_from_headers, header_string, json_to_bson, now_ms};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use futures::StreamExt;
use mongodb::bson::{doc, Bson, DateTime, Document};
use mongodb::Collection;
use serde_json::{json, Map, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

const SKIP_REQUEST_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "upgrade",
    "proxy-connection",
    "accept-encoding",
    "te",
    "trailer",
];

const SKIP_RESPONSE_HEADERS: &[&str] = &[
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "content-encoding",
    "upgrade",
    "trailer",
];

#[derive(Clone)]
struct GatewayMeta {
    request_id: String,
    ts_start_ms: i64,
    endpoint: String,
    method: String,
    model: String,
    stream: bool,
    client_ip: Option<String>,
    via: String,
    actor_sub: Option<String>,
    actor_username: Option<String>,
    user_agent: Option<String>,
    params: Value,
    prompt_text: Option<String>,
    request_body: Value,
}

fn opt_str(v: Option<String>) -> Bson {
    v.map(Bson::String).unwrap_or(Bson::Null)
}

fn opt_i64(v: Option<i64>) -> Bson {
    v.map(Bson::Int64).unwrap_or(Bson::Null)
}

fn opt_i32(v: Option<i32>) -> Bson {
    v.map(Bson::Int32).unwrap_or(Bson::Null)
}

fn opt_f64(v: Option<f64>) -> Bson {
    v.map(Bson::Double).unwrap_or(Bson::Null)
}

fn apply_forward_headers(mut builder: reqwest::RequestBuilder, headers: &HeaderMap) -> reqwest::RequestBuilder {
    for (name, value) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if SKIP_REQUEST_HEADERS.contains(&lower.as_str()) || lower.starts_with("x-llm-console-") {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            builder = builder.header(n, v);
        }
    }
    builder
}

fn response_with_headers(status: u16, headers: &reqwest::header::HeaderMap, body: Body) -> Response {
    let mut builder = Response::builder().status(
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
    );
    for (name, value) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if SKIP_RESPONSE_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if let Ok(v) = axum::http::HeaderValue::from_bytes(value.as_bytes()) {
            builder = builder.header(name.as_str(), v);
        }
    }
    builder.body(body).unwrap_or_else(|_| {
        (StatusCode::BAD_GATEWAY, Json(json!({"error":"构造响应失败"}))).into_response()
    })
}

fn is_tracked_endpoint(method: &str, path: &str) -> bool {
    if method != "POST" {
        return false;
    }
    matches!(
        path,
        "/v1/chat/completions" | "/v1/completions" | "/v1/responses" | "/v1/embeddings" | "/completion"
    )
}

fn extract_text_from_content(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let mut out = String::new();
            for part in parts {
                if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                    out.push_str(t);
                } else if let Some(s) = part.as_str() {
                    out.push_str(s);
                }
            }
            out
        }
        _ => String::new(),
    }
}

fn extract_prompt(body: &Value) -> Option<String> {
    if let Some(messages) = body.get("messages").and_then(|v| v.as_array()) {
        let mut lines = Vec::new();
        for msg in messages {
            let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("user");
            let text = msg
                .get("content")
                .map(extract_text_from_content)
                .unwrap_or_default();
            lines.push(format!("{role}: {text}"));
        }
        if !lines.is_empty() {
            return Some(lines.join("\n"));
        }
    }
    if let Some(prompt) = body.get("prompt") {
        match prompt {
            Value::String(s) => return Some(s.clone()),
            Value::Array(items) => {
                let joined: Vec<String> = items
                    .iter()
                    .map(|v| v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string()))
                    .collect();
                return Some(joined.join("\n"));
            }
            _ => {}
        }
    }
    if let Some(input) = body.get("input") {
        match input {
            Value::String(s) => return Some(s.clone()),
            Value::Array(items) => {
                let joined: Vec<String> = items
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| v.to_string())
                    })
                    .collect();
                return Some(joined.join("\n"));
            }
            _ => {}
        }
    }
    None
}

fn extract_params(body: &Value) -> Value {
    let keys = [
        "temperature",
        "top_p",
        "top_k",
        "max_tokens",
        "max_completion_tokens",
        "presence_penalty",
        "frequency_penalty",
        "repeat_penalty",
        "seed",
        "stop",
        "n",
        "min_p",
        "typical_p",
    ];
    let mut map = Map::new();
    for key in keys {
        if let Some(v) = body.get(key) {
            if !v.is_null() {
                map.insert(key.to_string(), v.clone());
            }
        }
    }
    Value::Object(map)
}

fn extract_response_text(body: &Value) -> (String, String) {
    if let Some(choice) = body.get("choices").and_then(|c| c.as_array()).and_then(|a| a.get(0)) {
        if let Some(msg) = choice.get("message") {
            let content = msg
                .get("content")
                .map(extract_text_from_content)
                .unwrap_or_default();
            let reasoning = msg
                .get("reasoning_content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            return (content, reasoning);
        }
        if let Some(text) = choice.get("text").and_then(|v| v.as_str()) {
            return (text.to_string(), String::new());
        }
    }
    if let Some(text) = body.get("output_text").and_then(|v| v.as_str()) {
        return (text.to_string(), String::new());
    }
    if let Some(output) = body.get("output").and_then(|v| v.as_array()) {
        let mut out = String::new();
        for item in output {
            if let Some(content) = item.get("content").and_then(|v| v.as_array()) {
                for part in content {
                    if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                        out.push_str(t);
                    }
                }
            }
        }
        return (out, String::new());
    }
    (String::new(), String::new())
}

fn extract_error_message(status: u16, body: &Value, raw: &str) -> String {
    if let Some(msg) = body
        .get("error")
        .and_then(|e| e.get("message").and_then(|m| m.as_str()).or_else(|| e.as_str()))
    {
        return format!("HTTP {status}: {msg}");
    }
    if let Some(msg) = body.get("message").and_then(|m| m.as_str()) {
        return format!("HTTP {status}: {msg}");
    }
    let snippet: String = raw.chars().take(300).collect();
    format!("HTTP {status}: {snippet}")
}

fn compute_tps(completion_tokens: Option<i64>, duration_ms: i64, ttft_ms: Option<i64>) -> Option<f64> {
    let tokens = completion_tokens?;
    if tokens <= 0 {
        return None;
    }
    let gen_ms = match ttft_ms {
        Some(t) if duration_ms > t => duration_ms - t,
        _ => duration_ms,
    };
    if gen_ms <= 0 {
        return None;
    }
    Some((tokens as f64 / gen_ms as f64 * 1000.0 * 100.0).round() / 100.0)
}

pub async fn handler(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri.clone();
    let headers = parts.headers.clone();
    let connect_addr = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    let body_bytes = match axum::body::to_bytes(body, 64 * 1024 * 1024).await {
        Ok(b) => b,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": {"message": format!("读取请求体失败: {err}")}})),
            )
                .into_response();
        }
    };

    let path = uri.path().to_string();
    let upstream_path = uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| path.clone());
    let upstream_url = format!("{}{}", state.cfg.server.upstream, upstream_path);

    if !is_tracked_endpoint(method.as_str(), &path) {
        return proxy_simple(&state, method.as_str(), &upstream_url, &headers, body_bytes).await;
    }

    let internal_ok = header_string(&headers, "x-llm-console-internal")
        .map(|v| v == state.internal_token)
        .unwrap_or(false);
    let actor_sub = if internal_ok {
        header_string(&headers, "x-llm-console-actor-sub")
    } else {
        None
    };
    let actor_username = if internal_ok {
        header_string(&headers, "x-llm-console-actor-username")
    } else {
        None
    };
    let via = if internal_ok
        && header_string(&headers, "x-llm-console-via").as_deref() == Some("playground")
    {
        "playground".to_string()
    } else if client_ip_from_headers(&headers).is_some() {
        "caddy".to_string()
    } else if connect_addr.map(|a| a.ip().is_loopback()).unwrap_or(false) {
        "frp".to_string()
    } else {
        "lan".to_string()
    };
    let client_ip = client_ip_from_headers(&headers).or_else(|| {
        connect_addr.map(|a| a.ip().to_string()).filter(|ip| {
            // frp/caddy 本机转发时保留来源缺失标记为 127.0.0.1
            !ip.is_empty()
        })
    });
    let user_agent = header_string(&headers, "user-agent").map(|s| s.chars().take(512).collect());

    let body_json: Value = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body_bytes).unwrap_or(Value::Null)
    };
    let stream_flag = body_json
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let model = body_json
        .get("model")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| state.cfg.llama.model_name.clone());
    let prompt_text = extract_prompt(&body_json);
    let params = extract_params(&body_json);

    let request_id = uuid::Uuid::new_v4().to_string();
    let ts_start_ms = now_ms();
    let cancel = CancelHandle::new();
    let meta = GatewayMeta {
        request_id: request_id.clone(),
        ts_start_ms,
        endpoint: path.clone(),
        method: method.as_str().to_string(),
        model: model.clone(),
        stream: stream_flag,
        client_ip: client_ip.clone(),
        via: via.clone(),
        actor_sub: actor_sub.clone(),
        actor_username: actor_username.clone(),
        user_agent: user_agent.clone(),
        params: params.clone(),
        prompt_text: prompt_text.clone(),
        request_body: body_json.clone(),
    };

    state.registry.register(ActiveRequest {
        request_id: request_id.clone(),
        ts_start_ms,
        ts_first_byte_ms: None,
        status: "queued".to_string(),
        endpoint: path.clone(),
        method: method.as_str().to_string(),
        model: Some(model.clone()),
        stream: stream_flag,
        client_ip: client_ip.clone(),
        via: via.clone(),
        actor_sub: actor_sub.clone(),
        actor_username: actor_username.clone(),
        user_agent: user_agent.clone(),
        params: params.clone(),
        prompt_text: prompt_text.clone(),
        request_body: body_json.clone(),
        response_text: String::new(),
        reasoning_text: String::new(),
        completion_tokens: None,
        prompt_tokens: None,
        finish_reason: None,
        http_status: None,
        error: None,
        slot_id: None,
        cancelled_at_ms: None,
        cancelled_by: None,
        cancel: cancel.clone(),
    });

    let requests: Collection<Document> = state.db.collection("requests");
    let initial_doc = doc! {
        "_id": mongodb::bson::oid::ObjectId::new(),
        "request_id": &request_id,
        "ts_start": DateTime::from_millis(ts_start_ms),
        "ts_first_byte": Bson::Null,
        "ts_end": Bson::Null,
        "status": "queued",
        "endpoint": &path,
        "method": method.as_str(),
        "model": &model,
        "stream": stream_flag,
        "client_ip": opt_str(client_ip.clone()),
        "via": &via,
        "actor_sub": opt_str(actor_sub.clone()),
        "actor_username": opt_str(actor_username.clone()),
        "user_agent": opt_str(user_agent.clone()),
        "params": json_to_bson(&params),
        "prompt_text": opt_str(prompt_text.clone()),
        "request_body": json_to_bson(&body_json),
        "response_text": Bson::Null,
        "response_body": Bson::Null,
        "raw_sse": Bson::Null,
        "prompt_tokens": Bson::Null,
        "completion_tokens": Bson::Null,
        "total_tokens": Bson::Null,
        "ttft_ms": Bson::Null,
        "duration_ms": Bson::Null,
        "tokens_per_second": Bson::Null,
        "finish_reason": Bson::Null,
        "http_status": Bson::Null,
        "error": Bson::Null,
        "slot_id": Bson::Null,
        "slot_match_confidence": Bson::Null,
        "cancelled_at": Bson::Null,
        "cancelled_by": Bson::Null,
        "timings": Bson::Null,
        "metrics_source": Bson::Null,
    };
    if let Err(err) = requests.insert_one(initial_doc).await {
        tracing::error!(error = %err, request_id = %request_id, "写入请求初始记录失败");
    }

    let reqwest_method =
        reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::POST);
    let upstream_req = apply_forward_headers(
        state.proxy_http.request(reqwest_method, &upstream_url),
        &headers,
    )
    .body(body_bytes.to_vec());

    let send_fut = upstream_req.send();
    tokio::pin!(send_fut);
    let upstream_resp = tokio::select! {
        result = &mut send_fut => {
            match result {
                Ok(resp) => resp,
                Err(err) => {
                    let ts_end = now_ms();
                    let message = format!("上游请求失败: {err}");
                    finalize_request(
                        &state,
                        &meta,
                        &cancel,
                        "failed",
                        None,
                        ts_end,
                        502,
                        Some(message.clone()),
                        None,
                        None,
                    )
                    .await;
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({"error": {"message": "llama-server 暂不可用", "detail": message}})),
                    )
                        .into_response();
                }
            }
        }
        _ = cancel.wait() => {
            let ts_end = now_ms();
            finalize_request(
                &state,
                &meta,
                &cancel,
                "cancelled",
                None,
                ts_end,
                499,
                Some("cancelled before upstream response".to_string()),
                None,
                None,
            )
            .await;
            return cancelled_response();
        }
    };

    let upstream_status = upstream_resp.status().as_u16();
    let content_type = upstream_resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let is_sse = content_type.contains("text/event-stream") && upstream_status == 200;

    if is_sse {
        return handle_streaming(state, meta, upstream_resp, cancel, upstream_status).await;
    }

    // 非流式：缓冲完整响应体（支持取消）
    let resp_headers = upstream_resp.headers().clone();
    let mut stream = upstream_resp.bytes_stream();
    let mut collected: Vec<u8> = Vec::with_capacity(4096);
    let mut first_byte_ms: Option<i64> = None;
    loop {
        tokio::select! {
            _ = cancel.wait() => {
                drop(stream);
                let ts_end = now_ms();
                finalize_request(
                    &state,
                    &meta,
                    &cancel,
                    "cancelled",
                    first_byte_ms,
                    ts_end,
                    499,
                    Some("cancelled while reading upstream response".to_string()),
                    None,
                    None,
                )
                .await;
                return cancelled_response();
            }
            item = stream.next() => {
                match item {
                    None => break,
                    Some(Err(err)) => {
                        let ts_end = now_ms();
                        let message = format!("读取上游响应失败: {err}");
                        finalize_request(
                            &state,
                            &meta,
                            &cancel,
                            "failed",
                            first_byte_ms,
                            ts_end,
                            upstream_status,
                            Some(message.clone()),
                            None,
                            None,
                        )
                        .await;
                        return (
                            StatusCode::BAD_GATEWAY,
                            Json(json!({"error": {"message": "读取上游响应失败", "detail": message}})),
                        )
                            .into_response();
                    }
                    Some(Ok(bytes)) => {
                        if first_byte_ms.is_none() && !bytes.is_empty() {
                            first_byte_ms = Some(now_ms());
                        }
                        collected.extend_from_slice(&bytes);
                    }
                }
            }
        }
    }

    let ts_end = now_ms();
    let success = (200..300).contains(&upstream_status);
    let parsed: Option<Value> = serde_json::from_slice(&collected).ok();
    let raw_text = String::from_utf8_lossy(&collected).to_string();
    let (response_text, reasoning, prompt_tokens, completion_tokens, total_tokens, finish_reason, timings, error, status) =
        if success {
            let body_val = parsed.clone().unwrap_or(Value::Null);
            let (text, reasoning) = extract_response_text(&body_val);
            let usage = body_val.get("usage");
            let prompt_tokens = usage
                .and_then(|u| u.get("prompt_tokens"))
                .and_then(|v| v.as_i64());
            let completion_tokens = usage
                .and_then(|u| u.get("completion_tokens"))
                .and_then(|v| v.as_i64());
            let total_tokens = usage
                .and_then(|u| u.get("total_tokens"))
                .and_then(|v| v.as_i64())
                .or_else(|| match (prompt_tokens, completion_tokens) {
                    (Some(p), Some(c)) => Some(p + c),
                    _ => None,
                });
            let finish_reason = body_val
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|a| a.get(0))
                .and_then(|c| c.get("finish_reason"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let timings = body_val.get("timings").cloned();
            (
                text,
                reasoning,
                prompt_tokens,
                completion_tokens,
                total_tokens,
                finish_reason,
                timings,
                None,
                "completed",
            )
        } else {
            let body_val = parsed.clone().unwrap_or(Value::Null);
            let message = extract_error_message(upstream_status, &body_val, &raw_text);
            (
                String::new(),
                String::new(),
                None,
                None,
                None,
                None,
                None,
                Some(message),
                "failed",
            )
        };

    let response_body = parsed.clone().unwrap_or_else(|| json!({ "raw": raw_text }));
    let duration_ms = (ts_end - meta.ts_start_ms).max(0);
    let ttft_ms = first_byte_ms.map(|t| (t - meta.ts_start_ms).max(0));
    let tps = timings
        .as_ref()
        .and_then(|t| t.get("predicted_per_second"))
        .and_then(|v| v.as_f64())
        .or_else(|| compute_tps(completion_tokens, duration_ms, ttft_ms));
    let metrics_source = if completion_tokens.is_some() {
        Some("usage".to_string())
    } else {
        None
    };

    let final_fields = doc! {
        "ts_first_byte": first_byte_ms.map(DateTime::from_millis).map(Bson::DateTime).unwrap_or(Bson::Null),
        "ts_end": DateTime::from_millis(ts_end),
        "status": status,
        "response_text": opt_str(if response_text.is_empty() { None } else { Some(response_text.clone()) }),
        "response_body": json_to_bson(&response_body),
        "prompt_tokens": opt_i64(prompt_tokens),
        "completion_tokens": opt_i64(completion_tokens),
        "total_tokens": opt_i64(total_tokens),
        "ttft_ms": opt_i64(ttft_ms),
        "duration_ms": opt_i64(Some(duration_ms)),
        "tokens_per_second": opt_f64(tps),
        "finish_reason": opt_str(finish_reason),
        "http_status": Bson::Int32(upstream_status as i32),
        "error": opt_str(error),
        "timings": timings.as_ref().map(json_to_bson).unwrap_or(Bson::Null),
        "metrics_source": opt_str(metrics_source),
    };
    let slot_id = state.registry.get(&meta.request_id).and_then(|r| r.slot_id);
    update_request_doc(&state, &meta.request_id, final_fields, &slot_id).await;
    if status == "completed" {
        if let Some(tps_val) = tps {
            if let Ok(mut guard) = state.last_tps.write() {
                *guard = Some(tps_val);
            }
        }
    }
    state.registry.remove(&meta.request_id);

    let mut builder = Response::builder().status(
        StatusCode::from_u16(upstream_status).unwrap_or(StatusCode::BAD_GATEWAY),
    );
    for (name, value) in resp_headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if SKIP_RESPONSE_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if let Ok(v) = axum::http::HeaderValue::from_bytes(value.as_bytes()) {
            builder = builder.header(name.as_str(), v);
        }
    }
    builder
        .body(Body::from(collected))
        .unwrap_or_else(|_| (StatusCode::BAD_GATEWAY, Json(json!({"error":"构造响应失败"}))).into_response())
}

async fn proxy_simple(
    state: &Arc<AppState>,
    method: &str,
    upstream_url: &str,
    headers: &HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let reqwest_method =
        reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut builder = apply_forward_headers(
        state.proxy_http.request(reqwest_method, upstream_url),
        headers,
    );
    if !body_bytes.is_empty() {
        builder = builder.body(body_bytes.to_vec());
    }
    match builder.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let resp_headers = resp.headers().clone();
            let stream = resp.bytes_stream().map(|r| {
                r.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
            });
            response_with_headers(status, &resp_headers, Body::from_stream(stream))
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": {"message": "llama-server 暂不可用", "detail": err.to_string()}})),
        )
            .into_response(),
    }
}

fn cancelled_response() -> Response {
    let status = StatusCode::from_u16(499).unwrap_or(StatusCode::BAD_REQUEST);
    (
        status,
        Json(json!({"error": {"message": "请求已被取消", "type": "cancelled"}})),
    )
        .into_response()
}

async fn update_request_doc(
    state: &AppState,
    request_id: &str,
    mut fields: Document,
    slot_id: &Option<i64>,
) {
    if let Some(slot) = slot_id {
        fields.insert("slot_id", Bson::Int64(*slot));
        fields.insert("slot_match_confidence", Bson::String("heuristic".to_string()));
    }
    let requests: Collection<Document> = state.db.collection("requests");
    if let Err(err) = requests
        .update_one(doc! { "request_id": request_id }, doc! { "$set": fields })
        .await
    {
        tracing::error!(error = %err, request_id = %request_id, "更新请求记录失败");
    }
}

/// 终态写入（无完整响应时使用，如取消/上游错误）。
#[allow(clippy::too_many_arguments)]
async fn finalize_request(
    state: &AppState,
    meta: &GatewayMeta,
    cancel: &CancelHandle,
    status: &str,
    first_byte_ms: Option<i64>,
    ts_end: i64,
    http_status: u16,
    error: Option<String>,
    response_text: Option<String>,
    response_body: Option<Value>,
) {
    let duration_ms = (ts_end - meta.ts_start_ms).max(0);
    let ttft_ms = first_byte_ms.map(|t| (t - meta.ts_start_ms).max(0));
    let (cancel_by, cancel_reason) = cancel.meta();
    let cancelled_by = if status == "cancelled" {
        Some(cancel_by.unwrap_or_else(|| "client".to_string()))
    } else {
        None
    };
    let error_final = if status == "cancelled" {
        Some(cancel_reason.unwrap_or_else(|| "cancelled".to_string()))
    } else {
        error
    };
    let slot_id = state.registry.get(&meta.request_id).and_then(|r| r.slot_id);
    let fields = doc! {
        "ts_first_byte": first_byte_ms.map(DateTime::from_millis).map(Bson::DateTime).unwrap_or(Bson::Null),
        "ts_end": DateTime::from_millis(ts_end),
        "status": status,
        "response_text": opt_str(response_text),
        "response_body": response_body.as_ref().map(json_to_bson).unwrap_or(Bson::Null),
        "ttft_ms": opt_i64(ttft_ms),
        "duration_ms": opt_i64(Some(duration_ms)),
        "http_status": Bson::Int32(http_status as i32),
        "error": opt_str(error_final),
        "cancelled_at": if status == "cancelled" { Bson::DateTime(DateTime::from_millis(ts_end)) } else { Bson::Null },
        "cancelled_by": opt_str(cancelled_by),
        "slot_id": slot_id.map(Bson::Int64).unwrap_or(Bson::Null),
        "slot_match_confidence": slot_id.map(|_| Bson::String("heuristic".to_string())).unwrap_or(Bson::Null),
    };
    update_request_doc(state, &meta.request_id, fields, &slot_id).await;
    state.registry.remove(&meta.request_id);
}

#[derive(Default)]
struct StreamAccum {
    id: Option<String>,
    model: Option<String>,
    text: String,
    reasoning: String,
    prompt_tokens: Option<i64>,
    completion_tokens: Option<i64>,
    total_tokens: Option<i64>,
    finish_reason: Option<String>,
    timings: Option<Value>,
    usage_seen: bool,
    chunk_count: i64,
    first_effective_ms: Option<i64>,
}

impl StreamAccum {
    fn feed_line(&mut self, line: &str, now: i64) -> bool {
        let trimmed = line.trim();
        let Some(payload) = trimmed.strip_prefix("data:") else {
            return false;
        };
        let payload = payload.trim_start();
        if payload.is_empty() || payload == "[DONE]" {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            return false;
        };
        let mut changed = false;
        if let Some(id) = value.get("id").and_then(|v| v.as_str()) {
            if self.id.is_none() {
                self.id = Some(id.to_string());
            }
        }
        if let Some(model) = value.get("model").and_then(|v| v.as_str()) {
            if self.model.is_none() {
                self.model = Some(model.to_string());
            }
        }
        if let Some(choices) = value.get("choices").and_then(|c| c.as_array()) {
            if let Some(choice) = choices.get(0) {
                if let Some(delta) = choice.get("delta") {
                    if let Some(content) = delta.get("content").and_then(|v| v.as_str()) {
                        if !content.is_empty() {
                            self.text.push_str(content);
                            self.chunk_count += 1;
                            changed = true;
                        }
                    }
                    if let Some(reasoning) = delta.get("reasoning_content").and_then(|v| v.as_str()) {
                        if !reasoning.is_empty() {
                            self.reasoning.push_str(reasoning);
                            changed = true;
                        }
                    }
                    if delta.get("role").and_then(|v| v.as_str()).is_some() {
                        changed = true;
                    }
                } else if let Some(text) = choice.get("text").and_then(|v| v.as_str()) {
                    if !text.is_empty() {
                        self.text.push_str(text);
                        self.chunk_count += 1;
                        changed = true;
                    }
                }
                if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                    if !fr.is_empty() {
                        self.finish_reason = Some(fr.to_string());
                        changed = true;
                    }
                }
            }
        }
        if let Some(usage) = value.get("usage").filter(|v| v.is_object()) {
            if let Some(p) = usage.get("prompt_tokens").and_then(|v| v.as_i64()) {
                self.prompt_tokens = Some(p);
            }
            if let Some(c) = usage.get("completion_tokens").and_then(|v| v.as_i64()) {
                self.completion_tokens = Some(c);
            }
            if let Some(t) = usage.get("total_tokens").and_then(|v| v.as_i64()) {
                self.total_tokens = Some(t);
            }
            self.usage_seen = true;
            changed = true;
        }
        if let Some(timings) = value.get("timings").filter(|v| v.is_object()) {
            self.timings = Some(timings.clone());
            changed = true;
        }
        if changed && self.first_effective_ms.is_none() {
            self.first_effective_ms = Some(now);
        }
        changed
    }

    fn live_completion_tokens(&self) -> Option<i64> {
        self.completion_tokens.or_else(|| {
            if self.chunk_count > 0 {
                Some(self.chunk_count)
            } else {
                None
            }
        })
    }
}

async fn handle_streaming(
    state: Arc<AppState>,
    meta: GatewayMeta,
    upstream_resp: reqwest::Response,
    cancel: CancelHandle,
    upstream_status: u16,
) -> Response {
    let resp_headers = upstream_resp.headers().clone();
    let content_type = resp_headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/event-stream")
        .to_string();
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    let state_clone = state.clone();
    let meta_clone = meta.clone();
    let cancel_clone = cancel.clone();
    tokio::spawn(async move {
        run_stream_task(
            state_clone,
            meta_clone,
            upstream_resp,
            cancel_clone,
            upstream_status,
            tx,
        )
        .await;
    });

    let mut builder = Response::builder()
        .status(StatusCode::from_u16(upstream_status).unwrap_or(StatusCode::OK))
        .header("content-type", content_type)
        .header("cache-control", "no-cache")
        .header("x-accel-buffering", "no");
    for (name, value) in resp_headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "content-type"
            || SKIP_RESPONSE_HEADERS.contains(&lower.as_str())
            || lower == "cache-control"
        {
            continue;
        }
        if let Ok(v) = axum::http::HeaderValue::from_bytes(value.as_bytes()) {
            builder = builder.header(name.as_str(), v);
        }
    }
    builder
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .unwrap_or_else(|_| (StatusCode::BAD_GATEWAY, Json(json!({"error":"构造流式响应失败"}))).into_response())
}

async fn run_stream_task(
    state: Arc<AppState>,
    meta: GatewayMeta,
    upstream_resp: reqwest::Response,
    cancel: CancelHandle,
    upstream_status: u16,
    tx: mpsc::Sender<Result<Bytes, std::io::Error>>,
) {
    let mut upstream_stream = upstream_resp.bytes_stream();
    let mut sse_buf: Vec<u8> = Vec::new();
    let mut acc = StreamAccum::default();
    let mut raw_sse = String::new();
    let mut first_byte_ms: Option<i64> = None;
    let mut read_error: Option<String> = None;
    let mut cancelled = false;

    loop {
        tokio::select! {
            _ = cancel.wait() => {
                cancelled = true;
                break;
            }
            item = upstream_stream.next() => {
                match item {
                    None => break,
                    Some(Err(err)) => {
                        read_error = Some(format!("读取上游流失败: {err}"));
                        break;
                    }
                    Some(Ok(bytes)) => {
                        let now = now_ms();
                        if first_byte_ms.is_none() && !bytes.is_empty() {
                            first_byte_ms = Some(now);
                        }
                        if state.cfg.gateway.raw_sse {
                            raw_sse.push_str(&String::from_utf8_lossy(&bytes));
                        }
                        if tx.send(Ok(bytes.clone())).await.is_err() {
                            cancel.cancel(None, Some("client_disconnected"));
                            cancelled = true;
                            break;
                        }
                        sse_buf.extend_from_slice(&bytes);
                        let mut changed = false;
                        loop {
                            let Some(pos) = sse_buf.iter().position(|b| *b == b'\n') else {
                                break;
                            };
                            let line_bytes: Vec<u8> = sse_buf.drain(..=pos).collect();
                            let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1]);
                            if acc.feed_line(line.trim(), now) {
                                changed = true;
                            }
                        }
                        if changed {
                            let live_text = acc.text.clone();
                            let live_reasoning = acc.reasoning.clone();
                            let comp = acc.live_completion_tokens();
                            let prompt = acc.prompt_tokens;
                            let finish = acc.finish_reason.clone();
                            let first_eff = acc.first_effective_ms;
                            state.registry.update(&meta.request_id, |entry| {
                                entry.status = "processing".to_string();
                                if entry.ts_first_byte_ms.is_none() {
                                    entry.ts_first_byte_ms = first_eff;
                                }
                                entry.response_text = live_text;
                                entry.reasoning_text = live_reasoning;
                                entry.completion_tokens = comp;
                                entry.prompt_tokens = prompt;
                                entry.finish_reason = finish;
                                entry.http_status = Some(upstream_status as u16);
                            });
                        }
                    }
                }
            }
        }
    }
    drop(upstream_stream);
    drop(tx);

    let ts_end = now_ms();
    let ts_first = acc.first_effective_ms.or(first_byte_ms);
    let ttft_ms = ts_first.map(|t| (t - meta.ts_start_ms).max(0));
    let duration_ms = (ts_end - meta.ts_start_ms).max(0);
    let completion_tokens = acc.live_completion_tokens();
    let total_tokens = acc.total_tokens.or_else(|| match (acc.prompt_tokens, completion_tokens) {
        (Some(p), Some(c)) => Some(p + c),
        _ => None,
    });
    let tps = acc
        .timings
        .as_ref()
        .and_then(|t| t.get("predicted_per_second"))
        .and_then(|v| v.as_f64())
        .or_else(|| compute_tps(completion_tokens, duration_ms, ttft_ms));
    let metrics_source = if acc.usage_seen && acc.completion_tokens.is_some() {
        Some("usage".to_string())
    } else if completion_tokens.is_some() {
        Some("estimated".to_string())
    } else {
        None
    };

    let (status, error, http_status, cancelled_by) = if cancelled {
        let (by, reason) = cancel.meta();
        let cancelled_by = by.or_else(|| {
            if reason.as_deref() == Some("client_disconnected") {
                Some("client".to_string())
            } else {
                Some("client".to_string())
            }
        });
        ("cancelled", Some(reason.unwrap_or_else(|| "cancelled".to_string())), 499u16, cancelled_by)
    } else if let Some(err) = read_error.clone() {
        ("failed", Some(err), upstream_status, None)
    } else if !(200..300).contains(&upstream_status) {
        (
            "failed",
            Some(format!("上游返回 HTTP {}", upstream_status)),
            upstream_status,
            None,
        )
    } else {
        ("completed", None, upstream_status, None)
    };

    let mut message = json!({
        "role": "assistant",
        "content": acc.text.clone(),
    });
    if !acc.reasoning.is_empty() {
        message["reasoning_content"] = json!(acc.reasoning.clone());
    }
    let finish_reason_value = acc
        .finish_reason
        .clone()
        .map(Value::String)
        .unwrap_or(Value::Null);
    let is_text_completion = meta.endpoint == "/v1/completions" || meta.endpoint == "/completion";
    let mut response_body = if is_text_completion {
        json!({
            "id": acc.id.clone().unwrap_or_else(|| meta.request_id.clone()),
            "object": "text_completion",
            "created": meta.ts_start_ms / 1000,
            "model": acc.model.clone().unwrap_or_else(|| meta.model.clone()),
            "choices": [{
                "index": 0,
                "text": acc.text.clone(),
                "finish_reason": finish_reason_value,
            }],
        })
    } else {
        json!({
            "id": acc.id.clone().unwrap_or_else(|| meta.request_id.clone()),
            "object": "chat.completion",
            "created": meta.ts_start_ms / 1000,
            "model": acc.model.clone().unwrap_or_else(|| meta.model.clone()),
            "choices": [{
                "index": 0,
                "message": message,
                "finish_reason": finish_reason_value,
            }],
        })
    };
    if acc.prompt_tokens.is_some() || completion_tokens.is_some() || total_tokens.is_some() {
        response_body["usage"] = json!({
            "prompt_tokens": acc.prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": total_tokens,
        });
    }
    if let Some(timings) = &acc.timings {
        response_body["timings"] = timings.clone();
    }

    let slot_id = state.registry.get(&meta.request_id).and_then(|r| r.slot_id);
    let fields = doc! {
        "ts_first_byte": ts_first.map(DateTime::from_millis).map(Bson::DateTime).unwrap_or(Bson::Null),
        "ts_end": DateTime::from_millis(ts_end),
        "status": status,
        "response_text": opt_str(if acc.text.is_empty() { None } else { Some(acc.text.clone()) }),
        "response_body": json_to_bson(&response_body),
        "raw_sse": if state.cfg.gateway.raw_sse { opt_str(Some(raw_sse)) } else { Bson::Null },
        "prompt_tokens": opt_i64(acc.prompt_tokens),
        "completion_tokens": opt_i64(completion_tokens),
        "total_tokens": opt_i64(total_tokens),
        "ttft_ms": opt_i64(ttft_ms),
        "duration_ms": opt_i64(Some(duration_ms)),
        "tokens_per_second": opt_f64(tps),
        "finish_reason": opt_str(acc.finish_reason.clone()),
        "http_status": Bson::Int32(http_status as i32),
        "error": opt_str(error),
        "cancelled_at": if status == "cancelled" { Bson::DateTime(DateTime::from_millis(ts_end)) } else { Bson::Null },
        "cancelled_by": opt_str(cancelled_by),
        "timings": acc.timings.as_ref().map(json_to_bson).unwrap_or(Bson::Null),
        "metrics_source": opt_str(metrics_source),
    };
    update_request_doc(&state, &meta.request_id, fields, &slot_id).await;
    if status == "completed" {
        if let Some(tps_val) = tps {
            if let Ok(mut guard) = state.last_tps.write() {
                *guard = Some(tps_val);
            }
        }
    }
    state.registry.remove(&meta.request_id);
}
