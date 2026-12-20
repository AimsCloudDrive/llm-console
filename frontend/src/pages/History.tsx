import { useCallback, useEffect, useState } from "react";
import { apiJson, buildQuery, downloadWithAuth } from "../api/client";
import { Drawer, EmptyState, JsonBlock, LoadingBlock } from "../components";
import type { HistoryDoc, Paginated } from "../types";
import {
  fmtDuration,
  fmtNum,
  fmtTime,
  localDateTimeToMs,
  previewText,
  shortId,
  statusClass,
  statusLabel,
} from "../utils";

interface Filters {
  status: string;
  ip: string;
  model: string;
  via: string;
  q: string;
  from: string;
  to: string;
}

const EMPTY_FILTERS: Filters = {
  status: "",
  ip: "",
  model: "",
  via: "",
  q: "",
  from: "",
  to: "",
};

export default function History() {
  const [filters, setFilters] = useState<Filters>(EMPTY_FILTERS);
  const [applied, setApplied] = useState<Filters>(EMPTY_FILTERS);
  const [page, setPage] = useState(1);
  const pageSize = 20;
  const [data, setData] = useState<Paginated<HistoryDoc> | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<HistoryDoc | null>(null);
  const [exporting, setExporting] = useState(false);
  const [toast, setToast] = useState<string | null>(null);

  const queryParams = useCallback(
    (f: Filters, p: number) => ({
      status: f.status || undefined,
      ip: f.ip || undefined,
      model: f.model || undefined,
      via: f.via || undefined,
      q: f.q || undefined,
      from: localDateTimeToMs(f.from),
      to: localDateTimeToMs(f.to),
      page: p,
      page_size: pageSize,
    }),
    [],
  );

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiJson<Paginated<HistoryDoc>>(
        `/api/history${buildQuery(queryParams(applied, page))}`,
      );
      setData(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : "加载历史失败");
    } finally {
      setLoading(false);
    }
  }, [applied, page, queryParams]);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 3000);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const applyFilters = () => {
    setPage(1);
    setApplied({ ...filters });
  };

  const resetFilters = () => {
    setFilters(EMPTY_FILTERS);
    setApplied(EMPTY_FILTERS);
    setPage(1);
  };

  const openDetail = async (id: string) => {
    setSelectedId(id);
    setDetail(null);
    try {
      const doc = await apiJson<HistoryDoc>(`/api/requests/${id}`);
      setDetail(doc);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "加载详情失败");
    }
  };

  const exportJson = async () => {
    setExporting(true);
    try {
      await downloadWithAuth(`/api/history/export${buildQuery(queryParams(applied, 1))}`);
      setToast("导出完成（已记录审计）");
    } catch (err) {
      setToast(err instanceof Error ? `导出失败：${err.message}` : "导出失败");
    } finally {
      setExporting(false);
    }
  };

  const totalPages = data ? Math.max(1, Math.ceil(data.total / pageSize)) : 1;

  return (
    <div className="page">
      {toast && <div className="toast">{toast}</div>}
      <section className="section-head">
        <div>
          <h2>历史请求</h2>
          <span className="subtext">prompt 与响应全量入库，支持筛选与导出</span>
        </div>
        <div className="head-actions">
          <button className="btn" onClick={load} disabled={loading}>
            刷新
          </button>
          <button className="btn primary" onClick={exportJson} disabled={exporting}>
            {exporting ? "导出中..." : "导出 JSON"}
          </button>
        </div>
      </section>

      <section className="card filter-card">
        <div className="filter-grid">
          <label>
            <span className="label">状态</span>
            <select
              value={filters.status}
              onChange={(e) => setFilters({ ...filters, status: e.target.value })}
            >
              <option value="">全部</option>
              <option value="completed">已完成</option>
              <option value="cancelled">已取消</option>
              <option value="failed">失败</option>
            </select>
          </label>
          <label>
            <span className="label">来源 IP</span>
            <input
              value={filters.ip}
              placeholder="包含匹配"
              onChange={(e) => setFilters({ ...filters, ip: e.target.value })}
            />
          </label>
          <label>
            <span className="label">模型</span>
            <input
              value={filters.model}
              placeholder="如 qwen-local"
              onChange={(e) => setFilters({ ...filters, model: e.target.value })}
            />
          </label>
          <label>
            <span className="label">来源方式</span>
            <select value={filters.via} onChange={(e) => setFilters({ ...filters, via: e.target.value })}>
              <option value="">全部</option>
              <option value="caddy">caddy</option>
              <option value="frp">frp</option>
              <option value="lan">lan</option>
              <option value="playground">playground</option>
            </select>
          </label>
          <label>
            <span className="label">开始时间（起）</span>
            <input
              type="datetime-local"
              value={filters.from}
              onChange={(e) => setFilters({ ...filters, from: e.target.value })}
            />
          </label>
          <label>
            <span className="label">开始时间（止）</span>
            <input
              type="datetime-local"
              value={filters.to}
              onChange={(e) => setFilters({ ...filters, to: e.target.value })}
            />
          </label>
          <label className="wide">
            <span className="label">关键字（匹配 prompt / 响应文本）</span>
            <input
              value={filters.q}
              placeholder="输入关键字"
              onChange={(e) => setFilters({ ...filters, q: e.target.value })}
              onKeyDown={(e) => {
                if (e.key === "Enter") applyFilters();
              }}
            />
          </label>
        </div>
        <div className="filter-actions">
          <button className="btn ghost" onClick={resetFilters}>
            重置
          </button>
          <button className="btn primary" onClick={applyFilters} disabled={loading}>
            查询
          </button>
        </div>
      </section>

      {error && <div className="alert error">{error}</div>}

      <div className="card table-card">
        {loading && !data ? (
          <LoadingBlock />
        ) : !data || data.items.length === 0 ? (
          <EmptyState text="没有符合条件的请求记录" />
        ) : (
          <>
            <div className="table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>开始时间</th>
                    <th>状态</th>
                    <th>请求 ID</th>
                    <th>来源</th>
                    <th>端点 / 模型</th>
                    <th>tokens</th>
                    <th>耗时</th>
                    <th>TTFT</th>
                    <th>tok/s</th>
                    <th style={{ width: "28%" }}>Prompt / 响应预览</th>
                  </tr>
                </thead>
                <tbody>
                  {data.items.map((item) => (
                    <tr key={item.request_id} className="clickable" onClick={() => openDetail(item.request_id)}>
                      <td className="mono">{fmtTime(item.ts_start)}</td>
                      <td>
                        <span className={statusClass(item.status)}>{statusLabel(item.status)}</span>
                      </td>
                      <td className="mono" title={item.request_id}>
                        {shortId(item.request_id, 10)}
                      </td>
                      <td className="mono">
                        {item.client_ip || "-"}
                        <div className="subtext">
                          {item.via}
                          {item.actor_username ? ` · ${item.actor_username}` : ""}
                        </div>
                      </td>
                      <td>
                        <div className="mono">{item.endpoint}</div>
                        <div className="subtext">
                          {item.model || "-"} · {item.stream ? "stream" : "non-stream"}
                        </div>
                      </td>
                      <td className="mono">
                        {item.prompt_tokens ?? "-"} / {item.completion_tokens ?? "-"}
                      </td>
                      <td className="mono">{fmtDuration(item.duration_ms)}</td>
                      <td className="mono">{fmtDuration(item.ttft_ms)}</td>
                      <td className="mono">
                        {item.tokens_per_second === null || item.tokens_per_second === undefined
                          ? "-"
                          : fmtNum(item.tokens_per_second, 2)}
                      </td>
                      <td className="prompt-cell">
                        <div>{previewText(item.prompt_text, 100) || "-"}</div>
                        {item.response_text && (
                          <div className="subtext">{previewText(item.response_text, 100)}</div>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <div className="pagination">
              <span className="subtext">
                共 {data.total} 条 · 第 {page} / {totalPages} 页
              </span>
              <div>
                <button
                  className="btn small"
                  disabled={page <= 1}
                  onClick={() => setPage((p) => Math.max(1, p - 1))}
                >
                  上一页
                </button>
                <button
                  className="btn small"
                  disabled={page >= totalPages}
                  onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
                >
                  下一页
                </button>
              </div>
            </div>
          </>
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
          <LoadingBlock />
        ) : (
          <div className="detail">
            <div className="detail-row">
              <span className={statusClass(detail.status)}>{statusLabel(detail.status)}</span>
              {detail.cancelled_by && <span className="badge gray">取消者：{detail.cancelled_by}</span>}
              {detail.metrics_source && <span className="badge gray">指标来源：{detail.metrics_source}</span>}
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
                <span className="label">耗时</span>
                <span className="mono">{fmtDuration(detail.duration_ms)}</span>
              </div>
              <div>
                <span className="label">TTFT</span>
                <span className="mono">{fmtDuration(detail.ttft_ms)}</span>
              </div>
              <div>
                <span className="label">槽位</span>
                <span className="mono">
                  {detail.slot_id !== null && detail.slot_id !== undefined ? `#${detail.slot_id}` : "-"}
                </span>
              </div>
              <div>
                <span className="label">tokens</span>
                <span className="mono">
                  prompt {detail.prompt_tokens ?? "-"} / completion {detail.completion_tokens ?? "-"} / total{" "}
                  {detail.total_tokens ?? "-"}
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
                <span className="label">HTTP 状态 / finish_reason</span>
                <span className="mono">
                  {detail.http_status ?? "-"} / {detail.finish_reason || "-"}
                </span>
              </div>
            </div>
            {detail.error && <div className="alert error">{detail.error}</div>}
            <h4>完整 Prompt</h4>
            <pre className="text-block">{detail.prompt_text || "（无）"}</pre>
            <h4>响应内容</h4>
            <pre className="text-block response-block">{detail.response_text || "（无）"}</pre>
            <h4>请求参数</h4>
            <JsonBlock value={detail.params} />
            {detail.timings !== null && detail.timings !== undefined && (
              <>
                <h4>timings</h4>
                <JsonBlock value={detail.timings} />
              </>
            )}
            {detail.request_body !== null && detail.request_body !== undefined && (
              <>
                <h4>完整请求体</h4>
                <JsonBlock value={detail.request_body} />
              </>
            )}
            {detail.response_body !== null && detail.response_body !== undefined && (
              <>
                <h4>完整响应体</h4>
                <JsonBlock value={detail.response_body} />
              </>
            )}
          </div>
        )}
      </Drawer>
    </div>
  );
}
