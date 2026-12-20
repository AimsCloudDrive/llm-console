use crate::config::Config;
use crate::registry::ActiveRegistry;
use crate::sso::SsoClient;
use crate::util::now_ms;
use mongodb::Database;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuSample {
    pub ts_ms: i64,
    pub card: String,
    pub name: String,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub gtt_used: Option<u64>,
    pub busy_percent: Option<u64>,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
    pub engine_ns: BTreeMap<String, u64>,
    pub llama_pid: Option<u32>,
    pub llama_cpu_percent: Option<f64>,
    pub tokens_per_second: Option<f64>,
    pub source: String,
}

struct GpuStoreInner {
    current: Option<GpuSample>,
    history: VecDeque<GpuSample>,
}

pub struct GpuStore {
    inner: Mutex<GpuStoreInner>,
    max_points: usize,
}

impl GpuStore {
    pub fn new(max_points: usize) -> Self {
        Self {
            inner: Mutex::new(GpuStoreInner {
                current: None,
                history: VecDeque::with_capacity(max_points),
            }),
            max_points: max_points.max(60),
        }
    }

    pub fn push(&self, sample: GpuSample) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.current = Some(sample.clone());
            guard.history.push_back(sample);
            while guard.history.len() > self.max_points {
                guard.history.pop_front();
            }
        }
    }

    pub fn current(&self) -> Option<GpuSample> {
        self.inner.lock().ok().and_then(|g| g.current.clone())
    }

    pub fn history(&self, range_ms: i64) -> Vec<GpuSample> {
        let now = now_ms();
        self.inner
            .lock()
            .map(|g| {
                g.history
                    .iter()
                    .filter(|s| now - s.ts_ms <= range_ms)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SlotSnapshot {
    pub ts_ms: i64,
    pub available: bool,
    pub error: Option<String>,
    pub slots: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HealthInfo {
    pub up: bool,
    pub status: String,
    pub checked_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OutboxStatus {
    pub last_error: Option<String>,
    pub last_attempt_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error_at: Option<i64>,
}

pub struct AppState {
    pub cfg: Config,
    pub db: Database,
    pub sso: SsoClient,
    pub http: reqwest::Client,
    pub proxy_http: reqwest::Client,
    pub started_at: Instant,
    pub started_at_ms: i64,
    pub registry: ActiveRegistry,
    pub internal_token: String,
    pub gpu: GpuStore,
    pub slots: RwLock<SlotSnapshot>,
    pub health: RwLock<HealthInfo>,
    pub outbox_status: Mutex<OutboxStatus>,
    pub last_tps: RwLock<Option<f64>>,
    pub service_status: RwLock<Option<crate::control::ServiceStatus>>,
}

impl AppState {
    pub fn new(cfg: Config, db: Database, sso: SsoClient) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let proxy_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(4)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let gpu_max = cfg.gpu.history_max_points;
        Self {
            cfg,
            db,
            sso,
            http,
            proxy_http,
            started_at: Instant::now(),
            started_at_ms: now_ms(),
            registry: ActiveRegistry::new(),
            internal_token: uuid::Uuid::new_v4().to_string(),
            gpu: GpuStore::new(gpu_max),
            slots: RwLock::new(SlotSnapshot::default()),
            health: RwLock::new(HealthInfo::default()),
            outbox_status: Mutex::new(OutboxStatus::default()),
            last_tps: RwLock::new(None),
            service_status: RwLock::new(None),
        }
    }

    pub fn service_snapshot(&self) -> Option<crate::control::ServiceStatus> {
        self.service_status.read().ok().and_then(|g| g.clone())
    }

    pub fn set_service_snapshot(&self, status: crate::control::ServiceStatus) {
        if let Ok(mut guard) = self.service_status.write() {
            *guard = Some(status);
        }
    }

    pub fn health_snapshot(&self) -> HealthInfo {
        self.health
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn slots_snapshot(&self) -> SlotSnapshot {
        self.slots.read().map(|g| g.clone()).unwrap_or_default()
    }
}
