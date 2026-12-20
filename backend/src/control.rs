use crate::state::AppState;
use crate::util::{now_ms, truncate_str};
use mongodb::bson::{doc, DateTime};
use mongodb::Collection;
use serde::Serialize;
use std::collections::HashMap;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Default)]
pub struct ServiceStatus {
    pub unit: String,
    pub active: bool,
    pub state: String,
    pub sub_state: String,
    pub main_pid: Option<u32>,
    pub active_enter_timestamp: Option<String>,
    pub exec_main_start_timestamp: Option<String>,
    pub n_restarts: Option<u32>,
}

fn systemctl_path() -> &'static str {
    if std::path::Path::new("/usr/bin/systemctl").exists() {
        "/usr/bin/systemctl"
    } else {
        "systemctl"
    }
}

async fn run_systemctl(args: &[&str]) -> Result<(bool, String, String), String> {
    let bin = systemctl_path();
    let mut cmd = Command::new("sudo");
    cmd.arg("-n").arg(bin).args(args);
    let output = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| "执行 systemctl 超时".to_string())?
        .map_err(|e| format!("无法执行 systemctl: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Ok((output.status.success(), stdout, stderr))
}

pub async fn status(state: &AppState) -> ServiceStatus {
    let unit = state.cfg.llama.unit.clone();
    let mut result = ServiceStatus {
        unit: unit.clone(),
        state: "unknown".to_string(),
        sub_state: "unknown".to_string(),
        ..Default::default()
    };

    match run_systemctl(&["show", &unit]).await {
        Ok((_ok, stdout, stderr)) => {
            if !stderr.is_empty() && stdout.is_empty() {
                result.state = format!("error: {}", truncate_str(&stderr, 120));
                return result;
            }
            let mut props: HashMap<String, String> = HashMap::new();
            for line in stdout.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    props.insert(k.to_string(), v.to_string());
                }
            }
            let active_state = props.get("ActiveState").cloned().unwrap_or_default();
            result.active = active_state == "active";
            result.state = if active_state.is_empty() {
                "unknown".to_string()
            } else {
                active_state
            };
            result.sub_state = props.get("SubState").cloned().unwrap_or_default();
            result.main_pid = props
                .get("MainPID")
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|v| *v > 0);
            result.active_enter_timestamp = props
                .get("ActiveEnterTimestamp")
                .filter(|v| !v.is_empty())
                .cloned();
            result.exec_main_start_timestamp = props
                .get("ExecMainStartTimestamp")
                .filter(|v| !v.is_empty())
                .cloned();
            result.n_restarts = props.get("NRestarts").and_then(|v| v.parse::<u32>().ok());
        }
        Err(err) => {
            result.state = "unknown".to_string();
            tracing::warn!(error = %err, "查询 systemd 服务状态失败");
        }
    }
    result
}

pub async fn run_action(state: &AppState, action: &str) -> Result<ServiceStatus, String> {
    if !matches!(action, "start" | "stop" | "restart") {
        return Err("不支持的服务操作".to_string());
    }
    let unit = state.cfg.llama.unit.clone();
    let (ok, _stdout, stderr) = run_systemctl(&[action, &unit]).await?;
    if !ok {
        return Err(format!(
            "systemctl {} {} 失败: {}",
            action,
            unit,
            truncate_str(&stderr, 200)
        ));
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    let st = status(state).await;
    state.set_service_snapshot(st.clone());
    Ok(st)
}

pub async fn record_event(state: &AppState, component: &str, event: &str, detail: Option<&str>) {
    let events: Collection<mongodb::bson::Document> = state.db.collection("service_events");
    let doc = doc! {
        "_id": mongodb::bson::oid::ObjectId::new(),
        "ts": DateTime::from_millis(now_ms()),
        "component": component,
        "event": event,
        "detail": detail.unwrap_or(""),
    };
    if let Err(err) = events.insert_one(doc).await {
        tracing::warn!(error = %err, "写入 service_events 失败");
    }
}
