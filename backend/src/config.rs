use anyhow::Context;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub mongo: MongoConfig,
    #[serde(default)]
    pub llama: LlamaConfig,
    #[serde(default)]
    pub gpu: GpuConfig,
    #[serde(default)]
    pub audit: AuditConfig,
    #[serde(default)]
    pub sso: SsoConfig,
    #[serde(default)]
    pub gateway: GatewayConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "d_gateway_listen")]
    pub gateway_listen: String,
    #[serde(default = "d_admin_listen")]
    pub admin_listen: String,
    #[serde(default = "d_upstream")]
    pub upstream: String,
    #[serde(default = "d_gateway_url")]
    pub gateway_url: String,
    #[serde(default = "d_web_dir")]
    pub web_dir: String,
    #[serde(default = "d_api_key_file")]
    pub api_key_file: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            gateway_listen: d_gateway_listen(),
            admin_listen: d_admin_listen(),
            upstream: d_upstream(),
            gateway_url: d_gateway_url(),
            web_dir: d_web_dir(),
            api_key_file: d_api_key_file(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct MongoConfig {
    #[serde(default = "d_mongo_uri")]
    pub uri: String,
    #[serde(default = "d_mongo_db")]
    pub db: String,
}

impl Default for MongoConfig {
    fn default() -> Self {
        Self {
            uri: d_mongo_uri(),
            db: d_mongo_db(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LlamaConfig {
    #[serde(default = "d_unit")]
    pub unit: String,
    #[serde(default = "d_model_name")]
    pub model_name: String,
    #[serde(default = "d_api_key_file")]
    pub api_key_file: String,
    #[serde(default = "d_health_interval")]
    pub health_interval_ms: u64,
    #[serde(default = "d_health_interval")]
    pub slot_interval_ms: u64,
}

impl Default for LlamaConfig {
    fn default() -> Self {
        Self {
            unit: d_unit(),
            model_name: d_model_name(),
            api_key_file: d_api_key_file(),
            health_interval_ms: d_health_interval(),
            slot_interval_ms: d_health_interval(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct GpuConfig {
    #[serde(default = "d_card")]
    pub card: String,
    #[serde(default = "d_gpu_name")]
    pub name: String,
    #[serde(default = "d_sysfs_dir")]
    pub sysfs_dir: String,
    #[serde(default = "d_hwmon_root")]
    pub hwmon_root: String,
    #[serde(default = "d_sample_interval")]
    pub sample_interval_ms: u64,
    #[serde(default = "d_retention_days")]
    pub retention_days: i64,
    #[serde(default = "d_history_max")]
    pub history_max_points: usize,
}

impl Default for GpuConfig {
    fn default() -> Self {
        Self {
            card: d_card(),
            name: d_gpu_name(),
            sysfs_dir: d_sysfs_dir(),
            hwmon_root: d_hwmon_root(),
            sample_interval_ms: d_sample_interval(),
            retention_days: d_retention_days(),
            history_max_points: d_history_max(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuditConfig {
    #[serde(default = "d_flush_interval")]
    pub flush_interval_ms: u64,
    #[serde(default = "d_batch_size")]
    pub batch_size: usize,
    #[serde(default = "d_retry_max")]
    pub retry_max_seconds: u64,
    #[serde(default = "d_retention_days")]
    pub sent_retention_days: i64,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            flush_interval_ms: d_flush_interval(),
            batch_size: d_batch_size(),
            retry_max_seconds: d_retry_max(),
            sent_retention_days: d_retention_days(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SsoConfig {
    #[serde(default = "d_issuer")]
    pub issuer: String,
    #[serde(default = "d_client_id")]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default = "d_redirect_uri")]
    pub redirect_uri: String,
}

impl Default for SsoConfig {
    fn default() -> Self {
        Self {
            issuer: d_issuer(),
            client_id: d_client_id(),
            client_secret: String::new(),
            redirect_uri: d_redirect_uri(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct GatewayConfig {
    #[serde(default)]
    pub raw_sse: bool,
}

fn d_gateway_listen() -> String {
    "127.0.0.1:65500".into()
}
fn d_admin_listen() -> String {
    "0.0.0.0:65502".into()
}
fn d_upstream() -> String {
    "http://127.0.0.1:65501".into()
}
fn d_gateway_url() -> String {
    "http://127.0.0.1:65500".into()
}
fn d_web_dir() -> String {
    "/opt/llm-console/web".into()
}
fn d_api_key_file() -> String {
    "/home/aims/.config/qwen/api-key.txt".into()
}
fn d_mongo_uri() -> String {
    "mongodb://127.0.0.1:27017".into()
}
fn d_mongo_db() -> String {
    "llm_console".into()
}
fn d_unit() -> String {
    "qwen-server".into()
}
fn d_model_name() -> String {
    "qwen-local".into()
}
fn d_health_interval() -> u64 {
    1000
}
fn d_card() -> String {
    "card2".into()
}
fn d_gpu_name() -> String {
    "Radeon RX 460".into()
}
fn d_sysfs_dir() -> String {
    "/sys/class/drm/card2/device".into()
}
fn d_hwmon_root() -> String {
    "/sys/class/hwmon".into()
}
fn d_sample_interval() -> u64 {
    1000
}
fn d_retention_days() -> i64 {
    7
}
fn d_history_max() -> usize {
    600
}
fn d_flush_interval() -> u64 {
    2000
}
fn d_batch_size() -> usize {
    50
}
fn d_retry_max() -> u64 {
    300
}
fn d_issuer() -> String {
    "https://aims.nevermonarch.cn".into()
}
fn d_client_id() -> String {
    "llm-console".into()
}
fn d_redirect_uri() -> String {
    "https://llm-console.aims.nevermonarch.cn/auth/callback".into()
}

impl Config {
    pub fn load(path: &str) -> anyhow::Result<Self> {
        dotenvy::dotenv().ok();
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("读取配置文件失败: {path}"))?;
        let mut cfg: Config = toml::from_str(&raw).context("解析配置文件失败")?;

        if let Ok(v) = std::env::var("MONGODB_URI") {
            if !v.trim().is_empty() {
                cfg.mongo.uri = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("MONGODB_DB") {
            if !v.trim().is_empty() {
                cfg.mongo.db = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("SSO_ISSUER") {
            if !v.trim().is_empty() {
                cfg.sso.issuer = v.trim().trim_end_matches('/').to_string();
            }
        }
        if let Ok(v) = std::env::var("SSO_CLIENT_ID") {
            if !v.trim().is_empty() {
                cfg.sso.client_id = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("SSO_CLIENT_SECRET") {
            cfg.sso.client_secret = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("SSO_REDIRECT_URI") {
            if !v.trim().is_empty() {
                cfg.sso.redirect_uri = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("LLAMA_API_KEY") {
            if !v.trim().is_empty() {
                // 以环境变量注入的密钥优先于文件
                cfg.server.api_key_file = String::new();
                cfg.llama.api_key_file = String::new();
            }
        }
        cfg.sso.issuer = cfg.sso.issuer.trim_end_matches('/').to_string();
        cfg.server.upstream = cfg.server.upstream.trim_end_matches('/').to_string();
        cfg.server.gateway_url = cfg.server.gateway_url.trim_end_matches('/').to_string();
        Ok(cfg)
    }

    pub fn read_api_key(&self) -> Option<String> {
        if let Ok(v) = std::env::var("LLAMA_API_KEY") {
            let trimmed = v.trim().to_string();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
        let path = if !self.llama.api_key_file.is_empty() {
            &self.llama.api_key_file
        } else {
            &self.server.api_key_file
        };
        if path.is_empty() {
            return None;
        }
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}
