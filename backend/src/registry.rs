use crate::util::now_ms;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

#[derive(Clone)]
pub struct CancelHandle(Arc<CancelInner>);

struct CancelInner {
    tx: watch::Sender<bool>,
    by: Mutex<Option<String>>,
    reason: Mutex<Option<String>>,
}

impl CancelHandle {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self(Arc::new(CancelInner {
            tx,
            by: Mutex::new(None),
            reason: Mutex::new(None),
        }))
    }

    pub fn cancel(&self, by: Option<&str>, reason: Option<&str>) {
        if let Some(b) = by {
            if let Ok(mut guard) = self.0.by.lock() {
                *guard = Some(b.to_string());
            }
        }
        if let Some(r) = reason {
            if let Ok(mut guard) = self.0.reason.lock() {
                *guard = Some(r.to_string());
            }
        }
        let _ = self.0.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.tx.borrow()
    }

    pub async fn wait(&self) {
        let mut rx = self.0.tx.subscribe();
        if *rx.borrow() {
            return;
        }
        let _ = rx.wait_for(|v| *v).await;
    }

    pub fn meta(&self) -> (Option<String>, Option<String>) {
        let by = self.0.by.lock().ok().and_then(|g| g.clone());
        let reason = self.0.reason.lock().ok().and_then(|g| g.clone());
        (by, reason)
    }
}

impl Default for CancelHandle {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone)]
pub struct ActiveRequest {
    pub request_id: String,
    pub ts_start_ms: i64,
    pub ts_first_byte_ms: Option<i64>,
    pub status: String,
    pub endpoint: String,
    pub method: String,
    pub model: Option<String>,
    pub stream: bool,
    pub client_ip: Option<String>,
    pub via: String,
    pub actor_sub: Option<String>,
    pub actor_username: Option<String>,
    pub user_agent: Option<String>,
    pub params: Value,
    pub prompt_text: Option<String>,
    pub request_body: Value,
    pub response_text: String,
    pub reasoning_text: String,
    pub completion_tokens: Option<i64>,
    pub prompt_tokens: Option<i64>,
    pub finish_reason: Option<String>,
    pub http_status: Option<u16>,
    pub error: Option<String>,
    pub slot_id: Option<i64>,
    pub cancelled_at_ms: Option<i64>,
    pub cancelled_by: Option<String>,
    pub cancel: CancelHandle,
}

impl ActiveRequest {
    pub fn ttft_ms(&self) -> Option<i64> {
        self.ts_first_byte_ms.map(|t| (t - self.ts_start_ms).max(0))
    }

    pub fn elapsed_ms(&self, now: i64) -> i64 {
        (now - self.ts_start_ms).max(0)
    }

    pub fn live_tps(&self, now: i64) -> Option<f64> {
        let completion = self.completion_tokens?;
        if completion <= 0 {
            return None;
        }
        let start = self.ts_first_byte_ms.unwrap_or(self.ts_start_ms);
        let secs = (now - start) as f64 / 1000.0;
        if secs <= 0.2 {
            return None;
        }
        Some((completion as f64 / secs * 100.0).round() / 100.0)
    }

    pub fn to_json(&self, now: i64, include_body: bool) -> Value {
        let mut value = json!({
            "request_id": self.request_id,
            "ts_start": self.ts_start_ms,
            "ts_first_byte": self.ts_first_byte_ms,
            "status": self.status,
            "endpoint": self.endpoint,
            "method": self.method,
            "model": self.model,
            "stream": self.stream,
            "client_ip": self.client_ip,
            "via": self.via,
            "actor_sub": self.actor_sub,
            "actor_username": self.actor_username,
            "user_agent": self.user_agent,
            "params": self.params,
            "prompt_text": self.prompt_text,
            "response_text": self.response_text,
            "completion_tokens": self.completion_tokens,
            "prompt_tokens": self.prompt_tokens,
            "total_tokens": match (self.prompt_tokens, self.completion_tokens) {
                (Some(p), Some(c)) => Some(p + c),
                _ => None,
            },
            "ttft_ms": self.ttft_ms(),
            "duration_ms": self.elapsed_ms(now),
            "elapsed_ms": self.elapsed_ms(now),
            "tokens_per_second": self.live_tps(now),
            "finish_reason": self.finish_reason,
            "http_status": self.http_status,
            "error": self.error,
            "slot_id": self.slot_id,
            "slot_match_confidence": self.slot_id.map(|_| "heuristic"),
            "cancelled_at": self.cancelled_at_ms,
            "cancelled_by": self.cancelled_by,
            "live": true,
        });
        if include_body {
            if let Some(obj) = value.as_object_mut() {
                obj.insert("request_body".to_string(), self.request_body.clone());
            }
        }
        value
    }
}

pub struct ActiveRegistry {
    inner: Mutex<HashMap<String, ActiveRequest>>,
}

impl ActiveRegistry {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub fn register(&self, entry: ActiveRequest) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.insert(entry.request_id.clone(), entry);
        }
    }

    pub fn update<F: FnOnce(&mut ActiveRequest)>(&self, id: &str, f: F) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(entry) = guard.get_mut(id) {
                f(entry);
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<ActiveRequest> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.get(id).cloned())
    }

    pub fn remove(&self, id: &str) -> Option<ActiveRequest> {
        self.inner.lock().ok().and_then(|mut guard| guard.remove(id))
    }

    pub fn contains(&self, id: &str) -> bool {
        self.inner
            .lock()
            .map(|guard| guard.contains_key(id))
            .unwrap_or(false)
    }

    pub fn len(&self) -> usize {
        self.inner.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn queued_count(&self) -> usize {
        self.inner
            .lock()
            .map(|g| g.values().filter(|v| v.status == "queued").count())
            .unwrap_or(0)
    }

    pub fn snapshot_json(&self, include_body: bool) -> Vec<Value> {
        let now = now_ms();
        let mut list: Vec<ActiveRequest> = self
            .inner
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by_key(|r| r.ts_start_ms);
        list.iter().map(|r| r.to_json(now, include_body)).collect()
    }

    pub fn cancel(&self, id: &str, by: Option<&str>, reason: Option<&str>) -> Option<String> {
        let guard = self.inner.lock().ok()?;
        let entry = guard.get(id)?;
        entry.cancel.cancel(by, reason);
        Some(entry.status.clone())
    }

    pub fn cancel_all(&self, by: Option<&str>, reason: Option<&str>) -> Vec<(String, String)> {
        let mut cancelled = Vec::new();
        if let Ok(guard) = self.inner.lock() {
            for entry in guard.values() {
                let _ = entry.cancel.cancel(by, reason);
                cancelled.push((entry.request_id.clone(), entry.status.clone()));
            }
        }
        cancelled
    }

    /// 用于槽位匹配：按开始时间排序的生成中请求（request_id, ts_start, slot_id）。
    pub fn processing_requests(&self) -> Vec<(String, i64, Option<i64>)> {
        let mut items: Vec<(String, i64, Option<i64>)> = self
            .inner
            .lock()
            .map(|g| {
                g.values()
                    .filter(|r| r.status == "processing")
                    .map(|r| (r.request_id.clone(), r.ts_start_ms, r.slot_id))
                    .collect()
            })
            .unwrap_or_default();
        items.sort_by_key(|(_, ts, _)| *ts);
        items
    }

    pub fn set_slot(&self, id: &str, slot_id: Option<i64>) {
        self.update(id, |entry| {
            entry.slot_id = slot_id;
        });
    }
}

impl Default for ActiveRegistry {
    fn default() -> Self {
        Self::new()
    }
}
