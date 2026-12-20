use crate::control;
use crate::state::{AppState, GpuSample, HealthInfo, SlotSnapshot};
use crate::util::{now_ms, truncate_str};
use mongodb::bson::{doc, Bson, DateTime, Document};
use mongodb::Collection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::interval;

struct CpuState {
    pid: Option<u32>,
    ticks: u64,
    at: Instant,
}

pub async fn run(state: Arc<AppState>) {
    let gpu_interval = state.cfg.gpu.sample_interval_ms.max(200);
    let mut gpu_ticker = interval(Duration::from_millis(gpu_interval));
    let slot_interval = state.cfg.llama.slot_interval_ms.max(300);
    let mut slot_ticker = interval(Duration::from_millis(slot_interval));
    let health_interval = state.cfg.llama.health_interval_ms.max(300);
    let mut health_ticker = interval(Duration::from_millis(health_interval));
    let mut cpu_state = CpuState {
        pid: None,
        ticks: 0,
        at: Instant::now(),
    };
    let mut prev_health: Option<bool> = None;
    let mut service_ticker = interval(Duration::from_secs(5));
    // 首次立即刷新一次服务状态
    service_ticker.reset();

    loop {
        tokio::select! {
            _ = service_ticker.tick() => {
                let st = control::status(&state).await;
                state.set_service_snapshot(st);
            }
            _ = gpu_ticker.tick() => {
                let sample = collect_gpu(&state, &mut cpu_state);
                state.gpu.push(sample.clone());
                persist_gpu(&state, &sample).await;
            }
            _ = slot_ticker.tick() => {
                let snapshot = sample_slots(&state).await;
                if let Ok(mut guard) = state.slots.write() {
                    *guard = snapshot;
                }
            }
            _ = health_ticker.tick() => {
                let info = check_health(&state).await;
                let up = info.up;
                let status = info.status.clone();
                if let Ok(mut guard) = state.health.write() {
                    *guard = info;
                }
                if let Some(prev) = prev_health {
                    if prev != up {
                        let event = if up { "health_up" } else { "health_down" };
                        control::record_event(&state, "llama-server", event, Some(&status)).await;
                    }
                }
                prev_health = Some(up);
            }
        }
    }
}

fn read_trim(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_u64_file(path: &str) -> Option<u64> {
    read_trim(path).and_then(|s| s.parse::<u64>().ok())
}

fn find_llama_pid() -> Option<u32> {
    let mut pids: Vec<u32> = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return None;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
            if comm.trim() == "llama-server" {
                pids.push(pid);
            }
        }
    }
    pids.sort_unstable();
    pids.into_iter().next()
}

fn read_proc_ticks(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let idx = stat.rfind(')')?;
    let rest = &stat[idx + 1..];
    let parts: Vec<&str> = rest.split_whitespace().collect();
    // parts[0] 为 state（字段 3），utime 为字段 14 -> parts[11]，stime 为字段 15 -> parts[12]
    let utime: u64 = parts.get(11)?.parse().ok()?;
    let stime: u64 = parts.get(12)?.parse().ok()?;
    Some(utime + stime)
}

fn read_fdinfo(pid: u32) -> BTreeMap<String, u64> {
    let mut engines: BTreeMap<String, u64> = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fdinfo")) else {
        return engines;
    };
    for entry in entries.flatten() {
        let Ok(content) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        for line in content.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim();
            if let Some(engine) = key.strip_prefix("drm-engine-") {
                let value = value.trim();
                if value.ends_with("ns") {
                    if let Some(num) = value
                        .trim_end_matches("ns")
                        .trim()
                        .parse::<u64>()
                        .ok()
                    {
                        *engines.entry(engine.to_string()).or_insert(0) += num;
                    }
                }
            }
        }
    }
    engines
}

fn find_amdgpu_hwmon(hwmon_root: &str, sysfs_dir: &str) -> Option<String> {
    let target = std::fs::canonicalize(sysfs_dir).ok();
    let entries = std::fs::read_dir(hwmon_root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = read_trim(&path.join("name").to_string_lossy()).unwrap_or_default();
        if name != "amdgpu" {
            continue;
        }
        if let Some(target) = &target {
            if let Ok(device) = std::fs::canonicalize(path.join("device")) {
                if &device == target {
                    return Some(path.to_string_lossy().to_string());
                }
            }
        }
    }
    None
}

fn collect_gpu(state: &AppState, cpu: &mut CpuState) -> GpuSample {
    let gpu_cfg = &state.cfg.gpu;
    let sysfs = gpu_cfg.sysfs_dir.trim_end_matches('/');
    let vram_used = read_u64_file(&format!("{sysfs}/mem_info_vram_used"));
    let vram_total = read_u64_file(&format!("{sysfs}/mem_info_vram_total"));
    let gtt_used = read_u64_file(&format!("{sysfs}/mem_info_gtt_used"));
    let busy_percent = read_u64_file(&format!("{sysfs}/gpu_busy_percent"));

    let mut source_parts: Vec<&str> = Vec::new();
    if vram_used.is_some() || vram_total.is_some() {
        source_parts.push("sysfs");
    }

    let mut temp_c: Option<f64> = None;
    let mut power_w: Option<f64> = None;
    if let Some(hwmon) = find_amdgpu_hwmon(&gpu_cfg.hwmon_root, sysfs) {
        if let Some(raw) = read_u64_file(&format!("{hwmon}/temp1_input")) {
            temp_c = Some((raw as f64 / 1000.0 * 10.0).round() / 10.0);
        }
        let power_raw = read_u64_file(&format!("{hwmon}/power1_input"))
            .or_else(|| read_u64_file(&format!("{hwmon}/power1_average")));
        if let Some(raw) = power_raw {
            power_w = Some((raw as f64 / 1_000_000.0 * 100.0).round() / 100.0);
        }
        source_parts.push("hwmon");
    }

    let llama_pid = find_llama_pid();
    let mut engine_ns = BTreeMap::new();
    let mut llama_cpu_percent = None;
    if let Some(pid) = llama_pid {
        let now = Instant::now();
        let ticks = read_proc_ticks(pid);
        if let Some(ticks) = ticks {
            if cpu.pid == Some(pid) {
                let elapsed = now.duration_since(cpu.at).as_secs_f64();
                if elapsed > 0.05 {
                    let delta = ticks.saturating_sub(cpu.ticks) as f64;
                    // 常见 USER_HZ=100：percent = delta_ticks / elapsed
                    llama_cpu_percent = Some((delta / elapsed * 10.0).round() / 10.0);
                }
            }
            cpu.pid = Some(pid);
            cpu.ticks = ticks;
            cpu.at = now;
        }
        engine_ns = read_fdinfo(pid);
        if !engine_ns.is_empty() {
            source_parts.push("fdinfo");
        }
    }

    let tokens_per_second = state
        .last_tps
        .read()
        .ok()
        .and_then(|g| *g);

    GpuSample {
        ts_ms: now_ms(),
        card: gpu_cfg.card.clone(),
        name: gpu_cfg.name.clone(),
        vram_used,
        vram_total,
        gtt_used,
        busy_percent,
        temp_c,
        power_w,
        engine_ns,
        llama_pid,
        llama_cpu_percent,
        tokens_per_second,
        source: if source_parts.is_empty() {
            "unavailable".to_string()
        } else {
            source_parts.join("+")
        },
    }
}

fn bson_opt_u64(v: Option<u64>) -> Bson {
    v.map(|x| Bson::Int64(x as i64)).unwrap_or(Bson::Null)
}

fn bson_opt_f64(v: Option<f64>) -> Bson {
    v.map(Bson::Double).unwrap_or(Bson::Null)
}

async fn persist_gpu(state: &AppState, sample: &GpuSample) {
    let mut engines = Document::new();
    for (k, v) in &sample.engine_ns {
        engines.insert(k.clone(), Bson::Int64(*v as i64));
    }
    let doc = doc! {
        "_id": mongodb::bson::oid::ObjectId::new(),
        "ts": DateTime::from_millis(sample.ts_ms),
        "ts_ms": sample.ts_ms,
        "card": &sample.card,
        "name": &sample.name,
        "vram_used": bson_opt_u64(sample.vram_used),
        "vram_total": bson_opt_u64(sample.vram_total),
        "gtt_used": bson_opt_u64(sample.gtt_used),
        "busy_percent": bson_opt_u64(sample.busy_percent),
        "temp_c": bson_opt_f64(sample.temp_c),
        "power_w": bson_opt_f64(sample.power_w),
        "engine_ns": engines,
        "llama_pid": sample.llama_pid.map(|p| Bson::Int32(p as i32)).unwrap_or(Bson::Null),
        "llama_cpu_percent": bson_opt_f64(sample.llama_cpu_percent),
        "tokens_per_second": bson_opt_f64(sample.tokens_per_second),
        "source": &sample.source,
    };
    let samples: Collection<Document> = state.db.collection("gpu_samples");
    if let Err(err) = samples.insert_one(doc).await {
        tracing::warn!(error = %err, "写入 GPU 采样失败");
    }
}

async fn check_health(state: &AppState) -> HealthInfo {
    let url = format!("{}/health", state.cfg.server.upstream);
    let mut req = state.http.get(&url);
    if let Some(key) = state.cfg.read_api_key() {
        req = req.bearer_auth(key);
    }
    match req.send().await {
        Ok(resp) => {
            let code = resp.status();
            let text = resp.text().await.unwrap_or_default();
            let status = if code.is_success() {
                let parsed: Option<Value> = serde_json::from_str(&text).ok();
                parsed
                    .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(|s| s.to_string()))
                    .unwrap_or_else(|| "ok".to_string())
            } else if code.as_u16() == 503 {
                "loading".to_string()
            } else {
                format!("http_{}", code.as_u16())
            };
            HealthInfo {
                up: code.is_success(),
                status,
                checked_at_ms: now_ms(),
            }
        }
        Err(err) => HealthInfo {
            up: false,
            status: truncate_str(&format!("unreachable: {err}"), 160),
            checked_at_ms: now_ms(),
        },
    }
}

async fn sample_slots(state: &AppState) -> SlotSnapshot {
    let ts_ms = now_ms();
    let url = format!("{}/slots", state.cfg.server.upstream);
    let mut req = state.http.get(&url);
    if let Some(key) = state.cfg.read_api_key() {
        req = req.bearer_auth(key);
    }
    let resp = match req.send().await {
        Ok(resp) => resp,
        Err(err) => {
            clear_all_slot_assignments(state);
            return SlotSnapshot {
                ts_ms,
                available: false,
                error: Some(truncate_str(&format!("请求 /slots 失败: {err}"), 200)),
                slots: Vec::new(),
            };
        }
    };
    let status = resp.status();
    if !status.is_success() {
        clear_all_slot_assignments(state);
        return SlotSnapshot {
            ts_ms,
            available: false,
            error: Some(format!("上游 /slots 返回 HTTP {}", status.as_u16())),
            slots: Vec::new(),
        };
    }
    let value: Value = match resp.json().await {
        Ok(v) => v,
        Err(err) => {
            clear_all_slot_assignments(state);
            return SlotSnapshot {
                ts_ms,
                available: false,
                error: Some(format!("解析 /slots 响应失败: {err}")),
                slots: Vec::new(),
            };
        }
    };
    let raw_slots = value
        .as_array()
        .cloned()
        .or_else(|| value.get("slots").and_then(|v| v.as_array()).cloned())
        .unwrap_or_default();

    let mut slot_objs: Vec<Value> = Vec::new();
    for slot in raw_slots {
        slot_objs.push(slot);
    }

    // 槽位与网关请求的启发式匹配
    let processing = state.registry.processing_requests();
    let mut busy_ids: HashSet<i64> = HashSet::new();
    let mut slot_is_processing: HashMap<i64, bool> = HashMap::new();
    for slot in &slot_objs {
        let id = slot.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let is_proc = slot
            .get("is_processing")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        slot_is_processing.insert(id, is_proc);
        if is_proc {
            busy_ids.insert(id);
        }
    }

    // 清理已失效的槽位绑定
    let mut assigned: HashMap<i64, String> = HashMap::new();
    let mut used_requests: HashSet<String> = HashSet::new();
    for (rid, _, slot_id) in &processing {
        if let Some(sid) = slot_id {
            if busy_ids.contains(sid) && !assigned.contains_key(sid) {
                assigned.insert(*sid, rid.clone());
                used_requests.insert(rid.clone());
            } else {
                state.registry.set_slot(rid, None);
            }
        }
    }
    let mut unassigned_requests: Vec<String> = processing
        .iter()
        .filter(|(rid, _, _)| !used_requests.contains(rid))
        .map(|(rid, _, _)| rid.clone())
        .collect();
    unassigned_requests.sort_by_key(|rid| {
        processing
            .iter()
            .find(|(r, _, _)| r == rid)
            .map(|(_, ts, _)| *ts)
            .unwrap_or(0)
    });
    let mut busy_sorted: Vec<i64> = busy_ids.iter().copied().collect();
    busy_sorted.sort_unstable();
    for sid in busy_sorted {
        if assigned.contains_key(&sid) {
            continue;
        }
        if let Some(rid) = unassigned_requests.first().cloned() {
            unassigned_requests.remove(0);
            state.registry.set_slot(&rid, Some(sid));
            assigned.insert(sid, rid);
        }
    }

    let now = now_ms();
    let mut enriched: Vec<Value> = Vec::new();
    let mut slots_sorted: Vec<Value> = slot_objs;
    slots_sorted.sort_by_key(|s| s.get("id").and_then(|v| v.as_i64()).unwrap_or(0));
    for slot in slots_sorted {
        let id = slot.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let is_proc = slot_is_processing.get(&id).copied().unwrap_or(false);
        let rid = assigned.get(&id).cloned();
        let mut obj = json!({
            "id": id,
            "is_processing": is_proc,
            "n_prompt_tokens": slot.get("n_prompt_tokens").cloned().unwrap_or(Value::Null),
            "n_prompt_tokens_processed": slot.get("n_prompt_tokens_processed").cloned().unwrap_or(Value::Null),
            "params": slot.get("params").cloned().unwrap_or(Value::Null),
            "next_token": slot.get("next_token").cloned().unwrap_or(Value::Null),
        });
        if let Some(rid) = &rid {
            if let Some(active) = state.registry.get(rid) {
                obj["request_id"] = json!(active.request_id);
                obj["prompt_text"] = json!(active.prompt_text);
                obj["client_ip"] = json!(active.client_ip);
                obj["endpoint"] = json!(active.endpoint);
                obj["via"] = json!(active.via);
                obj["actor_username"] = json!(active.actor_username);
                obj["ts_start"] = json!(active.ts_start_ms);
                obj["elapsed_ms"] = json!((now - active.ts_start_ms).max(0));
                obj["ttft_ms"] = json!(active.ttft_ms());
                obj["completion_tokens"] = json!(active.completion_tokens);
                obj["tokens_per_second"] = json!(active.live_tps(now));
                obj["slot_match_confidence"] = json!("heuristic");
            }
        } else if is_proc {
            obj["request_id"] = Value::Null;
            obj["prompt_text"] = Value::Null;
            obj["slot_match_confidence"] = Value::Null;
            obj["unknown"] = json!(true);
        }
        enriched.push(obj);
    }

    SlotSnapshot {
        ts_ms,
        available: true,
        error: None,
        slots: enriched,
    }
}

fn clear_all_slot_assignments(state: &AppState) {
    for (rid, _, _) in state.registry.processing_requests() {
        state.registry.set_slot(&rid, None);
    }
}

#[allow(dead_code)]
fn _ensure_path_unused(_p: &Path) {}
