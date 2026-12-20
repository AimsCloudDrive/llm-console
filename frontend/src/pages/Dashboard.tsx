import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { apiJson, apiPostJson } from "../api/client";
import { ConfirmModal, EmptyState, LoadingBlock, Sparkline } from "../components";
import type { GpuResponse, GpuSample, OverviewData, StreamTick } from "../types";
import {
  fmtBytes,
  fmtDuration,
  fmtNum,
  fmtPercent,
  fmtTime,
  fmtTimeShort,
  fmtUptime,
  statusLabel,
} from "../utils";

const ACTION_LABEL: Record<string, string> = {
  start: "启动",
  stop: "停止",
  restart: "重启",
};

export default function Dashboard({ tick }: { tick: StreamTick | null }) {
  const [overview, setOverview] = useState<OverviewData | null>(null);
  const [gpuCurrent, setGpuCurrent] = useState<GpuSample | null>(null);
  const [gpuHistory, setGpuHistory] = useState<GpuSample[]>([]);
  const [range, setRange] = useState<"1m" | "10m">("10m");
  const [error, setError] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState<string | null>(null);
  const [confirmAction, setConfirmAction] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const lastTsRef = useRef<number>(0);

  const loadOverview = useCallback(async () => {
    try {
      const data = await apiJson<OverviewData>("/api/overview");
      setOverview(data);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : "加载总览失败");
    }
  }, []);

  const loadGpu = useCallback(async () => {
    try {
      const data = await apiJson<GpuResponse>("/api/gpu?range=10m");
      setGpuCurrent(data.current);
      setGpuHistory(data.history || []);
      if (data.current) lastTsRef.current = data.current.ts_ms;
    } catch {
      // 忽略，稍后由 SSE 更新
    }
  }, []);

  useEffect(() => {
    loadOverview();
    loadGpu();
    const timer = window.setInterval(loadOverview, 15000);
    return () => window.clearInterval(timer);
  }, [loadOverview, loadGpu]);

  useEffect(() => {
    if (!tick) return;
    setOverview((prev) => ({ ...(prev || ({} as OverviewData)), ...tick.overview }));
    if (tick.gpu && tick.gpu.ts_ms !== lastTsRef.current) {
      lastTsRef.current = tick.gpu.ts_ms;
      const sample = tick.gpu;
      setGpuCurrent(sample);
      setGpuHistory((prev) => {
        const next = [...prev, sample];
        return next.length > 600 ? next.slice(next.length - 600) : next;
      });
    }
  }, [tick]);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 3500);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const rangeMs = range === "1m" ? 60_000 : 600_000;
  const visibleHistory = useMemo(() => {
    const cutoff = Date.now() - rangeMs;
    return gpuHistory.filter((s) => s.ts_ms >= cutoff);
  }, [gpuHistory, rangeMs]);

  const runAction = async (action: string) => {
    setConfirmAction(null);
    setActionBusy(action);
    try {
      await apiPostJson(`/api/control/llama/${action}`, {});
      setToast(`已执行：${ACTION_LABEL[action]} llama-server`);
      await loadOverview();
      setTimeout(loadOverview, 2000);
      setTimeout(loadOverview, 5000);
    } catch (err) {
      setToast(err instanceof Error ? `操作失败：${err.message}` : "操作失败");
    } finally {
      setActionBusy(null);
    }
  };

  if (!overview) {
    return <LoadingBlock text={error ? `加载失败：${error}` : "正在加载总览..."} />;
  }

  const service = overview.service || overview.service;
  const active = Boolean(service?.active);
  const vramUsed = gpuCurrent?.vram_used ?? null;
  const vramTotal = gpuCurrent?.vram_total ?? null;
  const vramPct = vramUsed !== null && vramTotal ? (vramUsed / vramTotal) * 100 : null;
  const slotsTotal = overview.slots?.total ?? 0;
  const slotsBusy = overview.slots?.busy ?? 0;

  return (
    <div className="page">
      {toast && <div className="toast">{toast}</div>}
      {error && <div className="alert error">总览刷新失败：{error}</div>}

      <section className="card status-card">
        <div className="status-main">
          <div className="status-item">
            <span className="label">llama-server</span>
            <span className={`badge ${active ? "green" : "red"}`}>
              {active ? "运行中" : statusLabel(service?.state || "stopped")}
            </span>
            <span className="subtext">
              {service?.unit} · {service?.state}/{service?.sub_state}
            </span>
          </div>
          <div className="status-item">
            <span className="label">健康检查</span>
            <span className={`badge ${overview.health?.up ? "green" : "red"}`}>
              {overview.health?.up ? "正常" : overview.health?.status || "不可用"}
            </span>
          </div>
          <div className="status-item">
            <span className="label">模型</span>
            <span className="mono">{overview.model?.name || "-"}</span>
          </div>
          <div className="status-item">
            <span className="label">槽位占用</span>
            <span className="mono">
              {slotsBusy}/{slotsTotal || "-"}
            </span>
            {!overview.slots?.available && <span className="badge gray">不可用</span>}
          </div>
          <div className="status-item">
            <span className="label">排队</span>
            <span className="mono">{overview.queue_len ?? 0}</span>
          </div>
          <div className="status-item">
            <span className="label">网关运行</span>
            <span className="mono">{fmtUptime(overview.uptime_ms)}</span>
          </div>
        </div>
        <div className="status-actions">
          <button
            className="btn primary"
            disabled={actionBusy !== null}
            onClick={() => setConfirmAction("start")}
          >
            启动
          </button>
          <button
            className="btn danger-outline"
            disabled={actionBusy !== null}
            onClick={() => setConfirmAction("stop")}
          >
            停止
          </button>
          <button
            className="btn"
            disabled={actionBusy !== null}
            onClick={() => setConfirmAction("restart")}
          >
            重启
          </button>
          {actionBusy && <span className="subtext">服务切换中...</span>}
        </div>
      </section>

      <div className="grid two-col">
        <section className="card gpu-card">
          <div className="card-head">
            <div>
              <h3>GPU 状态</h3>
              <span className="subtext">
                {gpuCurrent ? `${gpuCurrent.name} · ${gpuCurrent.card}` : "等待采样"}
              </span>
            </div>
            {gpuCurrent && (
              <span className="badge gray" title="采样数据来源">
                来源：{gpuCurrent.source}
              </span>
            )}
          </div>
          {!gpuCurrent ? (
            <EmptyState text="暂无 GPU 采样数据" />
          ) : (
            <>
              <div className="gpu-grid">
                <div className="metric">
                  <span className="label">显存</span>
                  <div className="metric-value">
                    {fmtBytes(vramUsed)} / {fmtBytes(vramTotal)}
                  </div>
                  <div className="progress">
                    <div
                      className="progress-bar"
                      style={{ width: `${Math.min(100, Math.max(0, vramPct ?? 0))}%` }}
                    />
                  </div>
                </div>
                <div className="metric">
                  <span className="label">GTT</span>
                  <div className="metric-value">{fmtBytes(gpuCurrent.gtt_used)}</div>
                </div>
                <div className="metric">
                  <span className="label">利用率</span>
                  <div className="metric-value">
                    {gpuCurrent.busy_percent === null
                      ? "不可用"
                      : fmtPercent(gpuCurrent.busy_percent, 0)}
                  </div>
                  {gpuCurrent.busy_percent === null && (
                    <span className="subtext">gpu_busy_percent 不可读（EBUSY），使用降级指标</span>
                  )}
                </div>
                <div className="metric">
                  <span className="label">温度</span>
                  <div className="metric-value">
                    {gpuCurrent.temp_c === null ? "不可用" : `${fmtNum(gpuCurrent.temp_c)} °C`}
                  </div>
                </div>
                <div className="metric">
                  <span className="label">功耗</span>
                  <div className="metric-value">
                    {gpuCurrent.power_w === null ? "不可用" : `${fmtNum(gpuCurrent.power_w)} W`}
                  </div>
                </div>
                <div className="metric">
                  <span className="label">llama-server CPU</span>
                  <div className="metric-value">
                    {gpuCurrent.llama_cpu_percent === null
                      ? "不可用"
                      : fmtPercent(gpuCurrent.llama_cpu_percent)}
                  </div>
                </div>
                <div className="metric">
                  <span className="label">最近 tok/s</span>
                  <div className="metric-value">
                    {gpuCurrent.tokens_per_second === null
                      ? "不可用"
                      : fmtNum(gpuCurrent.tokens_per_second, 2)}
                  </div>
                </div>
                <div className="metric">
                  <span className="label">进程 PID</span>
                  <div className="metric-value mono">{gpuCurrent.llama_pid ?? "不可用"}</div>
                </div>
              </div>

              <div className="chart-row">
                <div className="chart-block">
                  <div className="chart-head">
                    <span>显存占用（MiB）</span>
                    <div className="segmented">
                      <button
                        className={range === "1m" ? "active" : ""}
                        onClick={() => setRange("1m")}
                      >
                        1 分钟
                      </button>
                      <button
                        className={range === "10m" ? "active" : ""}
                        onClick={() => setRange("10m")}
                      >
                        10 分钟
                      </button>
                    </div>
                  </div>
                  <Sparkline
                    values={visibleHistory.map((s) =>
                      s.vram_used === null ? null : s.vram_used / 1024 / 1024,
                    )}
                    color="#4f8cff"
                  />
                  <div className="chart-axis">
                    <span>{visibleHistory.length ? fmtTimeShort(visibleHistory[0].ts_ms) : ""}</span>
                    <span>
                      {visibleHistory.length
                        ? fmtTimeShort(visibleHistory[visibleHistory.length - 1].ts_ms)
                        : ""}
                    </span>
                  </div>
                </div>
                <div className="chart-block">
                  <div className="chart-head">
                    <span>温度（°C）</span>
                  </div>
                  <Sparkline values={visibleHistory.map((s) => s.temp_c)} color="#f59e0b" />
                  <div className="chart-axis">
                    <span>{visibleHistory.length ? fmtTimeShort(visibleHistory[0].ts_ms) : ""}</span>
                    <span>
                      {visibleHistory.length
                        ? fmtTimeShort(visibleHistory[visibleHistory.length - 1].ts_ms)
                        : ""}
                    </span>
                  </div>
                </div>
              </div>
              {Object.keys(gpuCurrent.engine_ns || {}).length > 0 && (
                <div className="engine-row">
                  <span className="label">fdinfo 引擎累计（ns）</span>
                  {Object.entries(gpuCurrent.engine_ns).map(([k, v]) => (
                    <span className="chip" key={k}>
                      {k}: {v.toLocaleString()}
                    </span>
                  ))}
                </div>
              )}
            </>
          )}
        </section>

        <section className="card">
          <div className="card-head">
            <h3>服务信息</h3>
          </div>
          <div className="info-list">
            <div>
              <span className="label">systemd 单元</span>
              <span className="mono">{service?.unit || "-"}</span>
            </div>
            <div>
              <span className="label">主进程 PID</span>
              <span className="mono">{service?.main_pid ?? "-"}</span>
            </div>
            <div>
              <span className="label">启动时间</span>
              <span className="mono">{service?.active_enter_timestamp || "-"}</span>
            </div>
            <div>
              <span className="label">上游地址</span>
              <span className="mono">{overview.model?.upstream || "-"}</span>
            </div>
            <div>
              <span className="label">网关启动时间</span>
              <span className="mono">{fmtTime(overview.gateway_started_at)}</span>
            </div>
            <div>
              <span className="label">活跃请求</span>
              <span className="mono">{overview.active_count ?? 0}</span>
            </div>
            <div>
              <span className="label">审计待上报</span>
              <span className={`badge ${overview.audit_outbox_pending ? "yellow" : "green"}`}>
                {overview.audit_outbox_pending ?? 0}
              </span>
            </div>
          </div>

          <div className="card-head" style={{ marginTop: 18 }}>
            <h3>最近服务事件</h3>
          </div>
          {(overview.recent_events || []).length === 0 ? (
            <EmptyState text="暂无服务事件" />
          ) : (
            <div className="event-list">
              {(overview.recent_events || []).map((ev, idx) => (
                <div className="event-item" key={ev._id || idx}>
                  <span className={`badge ${ev.event === "health_up" || ev.event === "started" ? "green" : ev.event === "health_down" || ev.event === "stopped" ? "red" : "blue"}`}>
                    {ev.event}
                  </span>
                  <span className="subtext">{fmtTime(ev.ts)}</span>
                  <span className="event-detail">{ev.detail || ""}</span>
                </div>
              ))}
            </div>
          )}
        </section>
      </div>

      <ConfirmModal
        open={confirmAction !== null}
        title={`${ACTION_LABEL[confirmAction || ""] || ""} llama-server`}
        message={
          confirmAction === "stop"
            ? "停止服务会中断所有正在进行的推理请求，确认继续？"
            : confirmAction === "restart"
              ? "重启会短暂中断服务并重新加载模型，确认继续？"
              : "确认启动 llama-server 服务？"
        }
        confirmLabel={`确认${ACTION_LABEL[confirmAction || ""] || ""}`}
        danger={confirmAction === "stop"}
        onConfirm={() => confirmAction && runAction(confirmAction)}
        onCancel={() => setConfirmAction(null)}
      />
    </div>
  );
}

export function DurationText({ ms }: { ms?: number | null }) {
  return <span>{fmtDuration(ms)}</span>;
}
