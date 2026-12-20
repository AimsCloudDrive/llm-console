import { useCallback, useEffect, useMemo, useState } from "react";
import { apiJson, apiPostJson } from "../api/client";
import { ConfirmModal, Drawer, EmptyState, JsonBlock } from "../components";
import type { ActiveRequest, SlotSnapshot, SlotView, StreamTick } from "../types";
import {
  fmtDuration,
  fmtNum,
  fmtTime,
  previewText,
  shortId,
  statusClass,
  statusLabel,
} from "../utils";

function SlotCard({ slot }: { slot: SlotView }) {
  const busy = slot.is_processing;
  const processed = slot.n_prompt_tokens_processed ?? null;
  const total = slot.n_prompt_tokens ?? null;
  const pct = processed !== null && total ? Math.min(100, (processed / total) * 100) : null;
  return (
    <div className={`slot-card ${busy ? "busy" : "idle"}`}>
      <div className="slot-head">
        <div className="slot-title">槽位 #{slot.id}</div>
        <span className={`badge ${busy ? "blue" : "gray"}`}>{busy ? "占用中" : "空闲"}</span>
      </div>
      {busy ? (
        <>
          <div className="slot-prompt">
            {slot.prompt_text ? slot.prompt_text : <span className="muted">（未匹配到网关请求，可能来自网关外流量）</span>}
          </div>
          {total !== null && (
            <div className="slot-progress">
              <div className="progress">
                <div className="progress-bar" style={{ width: `${pct ?? 0}%` }} />
              </div>
              <span className="subtext mono">
                prompt {processed ?? 0}/{total}
              </span>
            </div>
          )}
          <div className="slot-meta">
            <div>
              <span className="label">请求</span>
              <span className="mono">{slot.request_id ? shortId(slot.request_id, 10) : "未知请求"}</span>
            </div>
            <div>
              <span className="label">来源</span>
              <span className="mono">{slot.client_ip || "-"}</span>
              {slot.via && <span className="chip">{slot.via}</span>}
            </div>
            <div>
              <span className="label">已运行</span>
              <span className="mono">{fmtDuration(slot.elapsed_ms)}</span>
            </div>
            <div>
              <span className="label">生成 tokens</span>
              <span className="mono">{slot.completion_tokens ?? "-"}</span>
            </div>
            <div>
              <span className="label">实时 tok/s</span>
              <span className="mono">{slot.tokens_per_second === null || slot.tokens_per_second === undefined ? "-" : fmtNum(slot.tokens_per_second, 2)}</span>
            </div>
            <div>
              <span className="label">TTFT</span>
              <span className="mono">{fmtDuration(slot.ttft_ms)}</span>
            </div>
          </div>
          {slot.params !== null && slot.params !== undefined && (
            <details className="slot-params">
              <summary>请求参数</summary>
              <JsonBlock value={slot.params} />
            </details>
          )}
          {slot.actor_username && <div className="subtext">操作者：{slot.actor_username}</div>}
        </>
      ) : (
        <div className="slot-empty">等待请求进入</div>
      )}
    </div>
  );
}

export default function Concurrency({ tick }: { tick: StreamTick | null }) {
  const [slots, setSlots] = useState<SlotSnapshot | null>(null);
  const [active, setActive] = useState<ActiveRequest[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<ActiveRequest | null>(null);
  const [confirmAll, setConfirmAll] = useState(false);
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const [slotData, activeData] = await Promise.all([
        apiJson<SlotSnapshot>("/api/slots"),
        apiJson<{ items: ActiveRequest[] }>("/api/requests?status=active"),
      ]);
      setSlots(slotData);
      setActive(activeData.items || []);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : "加载并发数据失败");
    }
  }, []);

  useEffect(() => {
    load();
    const timer = window.setInterval(load, 3000);
    return () => window.clearInterval(timer);
  }, [load]);

  useEffect(() => {
    if (!tick) return;
    setSlots(tick.slots);
    setActive(tick.active_requests || []);
  }, [tick]);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 3000);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const selectedActive = useMemo(
    () => (selectedId ? active.find((r) => r.request_id === selectedId) || null : null),
    [active, selectedId],
  );

  const openDetail = useCallback(async (id: string) => {
    setSelectedId(id);
    setDetail(null);
    try {
      const data = await apiJson<ActiveRequest>(`/api/requests/${id}`);
      setDetail(data);
    } catch {
      // detail 可能已结束，使用列表中的数据
    }
  }, []);

  useEffect(() => {
    if (!selectedId) return;
    if (selectedActive) {
      setDetail((prev) => ({ ...(prev || ({} as ActiveRequest)), ...selectedActive }));
    }
  }, [selectedActive, selectedId]);

  const cancelOne = async (id: string) => {
    try {
      await apiPostJson(`/api/requests/${id}/cancel`, { reason: "手动停止" });
      setToast("已发送停止指令");
      setTimeout(load, 800);
    } catch (err) {
      setToast(err instanceof Error ? `停止失败：${err.message}` : "停止失败");
    }
  };

  const cancelAll = async () => {
    setConfirmAll(false);
    setBusy(true);
    try {
      const res = await apiPostJson<{ count: number }>("/api/requests/cancel-all", {
        reason: "全部停止",
      });
      setToast(`已停止 ${res.count} 个请求`);
      setTimeout(load, 800);
    } catch (err) {
      setToast(err instanceof Error ? `停止失败：${err.message}` : "停止失败");
    } finally {
      setBusy(false);
    }
  };

  const slotCount = slots?.slots.length || 0;
  const busySlots =
    slots?.slots.filter((s) => s.is_processing).length || 0;

  return (
    <div className="page">
      {toast && <div className="toast">{toast}</div>}
      {error && <div className="alert error">{error}</div>}

      <section className="section-head">
        <div>
          <h2>槽位</h2>
          <span className="subtext">
            占用 {busySlots}/{slotCount || "-"} · 匹配方式为启发式估算
            {slots && !slots.available && slots.error ? ` · /slots 异常：${slots.error}` : ""}
          </span>
        </div>
      </section>

      {!slots || slots.slots.length === 0 ? (
        <div className="card">
          <EmptyState text={slots && !slots.available ? "无法获取槽位信息（llama-server 可能未运行）" : "暂无槽位数据"} />
        </div>
      ) : (
        <div className="slot-grid">
          {slots.slots.map((slot) => (
            <SlotCard key={slot.id} slot={slot} />
          ))}
        </div>
      )}

      <section className="section-head" style={{ marginTop: 22 }}>
        <div>
          <h2>活跃请求</h2>
          <span className="subtext">排队中 + 生成中，共 {active.length} 条</span>
        </div>
        <div className="head-actions">
          <button className="btn" onClick={load}>
            刷新
          </button>
          <button
            className="btn danger-outline"
            disabled={active.length === 0 || busy}
            onClick={() => setConfirmAll(true)}
          >
            全部停止
          </button>
        </div>
      </section>

      <div className="card table-card">
        {active.length === 0 ? (
          <EmptyState text="当前没有活跃请求" />
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>状态</th>
                  <th>请求 ID</th>
                  <th>来源 IP</th>
                  <th>端点 / 模式</th>
                  <th>开始时间</th>
                  <th>已用时</th>
                  <th>TTFT</th>
                  <th>tokens</th>
                  <th>tok/s</th>
                  <th style={{ width: "26%" }}>Prompt 预览</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {active.map((req) => (
                  <tr key={req.request_id} className="clickable" onClick={() => openDetail(req.request_id)}>
                    <td>
                      <span className={statusClass(req.status)}>{statusLabel(req.status)}</span>
                    </td>
                    <td className="mono" title={req.request_id}>
                      {shortId(req.request_id, 10)}
                    </td>
                    <td className="mono">
                      {req.client_ip || "-"}
                      <div className="subtext">
                        {req.via}
                        {req.actor_username ? ` · ${req.actor_username}` : ""}
                      </div>
                    </td>
                    <td>
                      <div className="mono">{req.endpoint}</div>
                      <span className={`badge ${req.stream ? "blue" : "gray"}`}>
                        {req.stream ? "stream" : "non-stream"}
                      </span>
                    </td>
                    <td className="mono">{fmtTime(req.ts_start).slice(11)}</td>
                    <td className="mono">{fmtDuration(req.elapsed_ms)}</td>
                    <td className="mono">{fmtDuration(req.ttft_ms)}</td>
                    <td className="mono">
                      {req.prompt_tokens ?? "-"} / {req.completion_tokens ?? "-"}
                    </td>
                    <td className="mono">
                      {req.tokens_per_second === null ? "-" : fmtNum(req.tokens_per_second, 2)}
                    </td>
                    <td className="prompt-cell" title={req.prompt_text || ""}>
                      {previewText(req.prompt_text, 90) || <span className="muted">-</span>}
                    </td>
                    <td>
                      <button
                        className="btn small danger-outline"
                        onClick={(e) => {
                          e.stopPropagation();
                          cancelOne(req.request_id);
                        }}
                      >
                        停止
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>

      <Drawer
        open={selectedId !== null}
        title={`请求详情 ${selectedId ? shortId(selectedId, 12) : ""}`}
        onClose={() => {
          setSelectedId(null);
          setDetail(null);
        }}
      >
        {!detail ? (
          <div className="loading-block">加载中...</div>
        ) : (
          <div className="detail">
            <div className="detail-row">
              <span className={statusClass(detail.status)}>{statusLabel(detail.status)}</span>
              {detail.live && <span className="badge blue">实时</span>}
              {detail.cancelled_by && <span className="badge gray">取消者：{detail.cancelled_by}</span>}
            </div>
            <div className="detail-grid">
              <div>
                <span className="label">请求 ID</span>
                <span className="mono">{detail.request_id}</span>
              </div>
              <div>
                <span className="label">来源</span>
                <span className="mono">
                  {detail.client_ip || "-"} · {detail.via}
                </span>
              </div>
              <div>
                <span className="label">端点</span>
                <span className="mono">{detail.endpoint}</span>
              </div>
              <div>
                <span className="label">模型</span>
                <span className="mono">{detail.model || "-"}</span>
              </div>
              <div>
                <span className="label">开始时间</span>
                <span className="mono">{fmtTime(detail.ts_start)}</span>
              </div>
              <div>
                <span className="label">已用时</span>
                <span className="mono">{fmtDuration(detail.elapsed_ms ?? detail.duration_ms)}</span>
              </div>
              <div>
                <span className="label">TTFT</span>
                <span className="mono">{fmtDuration(detail.ttft_ms)}</span>
              </div>
              <div>
                <span className="label">槽位</span>
                <span className="mono">
                  {detail.slot_id !== null && detail.slot_id !== undefined ? `#${detail.slot_id}` : "-"}
                  {detail.slot_match_confidence ? ` (${detail.slot_match_confidence})` : ""}
                </span>
              </div>
              <div>
                <span className="label">tokens</span>
                <span className="mono">
                  prompt {detail.prompt_tokens ?? "-"} / completion {detail.completion_tokens ?? "-"}
                </span>
              </div>
              <div>
                <span className="label">tok/s</span>
                <span className="mono">
                  {detail.tokens_per_second === null || detail.tokens_per_second === undefined
                    ? "-"
                    : fmtNum(detail.tokens_per_second, 2)}
                </span>
              </div>
              <div>
                <span className="label">操作者</span>
                <span className="mono">{detail.actor_username || "-"}</span>
              </div>
              <div>
                <span className="label">HTTP 状态</span>
                <span className="mono">{detail.http_status ?? "-"}</span>
              </div>
            </div>
            {detail.error && <div className="alert error">{detail.error}</div>}
            {detail.live && (
              <div className="detail-actions">
                <button className="btn danger-outline" onClick={() => cancelOne(detail.request_id)}>
                  停止该请求
                </button>
              </div>
            )}
            <h4>完整 Prompt</h4>
            <pre className="text-block">{detail.prompt_text || "（无）"}</pre>
            <h4>响应内容（实时）</h4>
            <pre className="text-block response-block">{detail.response_text || "（暂无内容）"}</pre>
            <h4>请求参数</h4>
            <JsonBlock value={detail.params} />
            {detail.request_body !== undefined && detail.request_body !== null && (
              <>
                <h4>完整请求体</h4>
                <JsonBlock value={detail.request_body} />
              </>
            )}
          </div>
        )}
      </Drawer>

      <ConfirmModal
        open={confirmAll}
        title="全部停止"
        message={`确认停止当前全部 ${active.length} 个活跃/排队请求？`}
        confirmLabel="全部停止"
        danger
        busy={busy}
        onConfirm={cancelAll}
        onCancel={() => setConfirmAll(false)}
      />
    </div>
  );
}
