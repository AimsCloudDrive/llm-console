import { useCallback, useEffect, useState } from "react";
import { apiJson, buildQuery } from "../api/client";
import { Drawer, EmptyState, JsonBlock, LoadingBlock } from "../components";
import type { AuditLog, AuditResponse, OverviewData, StreamTick } from "../types";
import { fmtTime, outcomeClass, shortId } from "../utils";

const ACTIONS = [
  "app.login",
  "request.cancel",
  "request.cancel_all",
  "service.start",
  "service.stop",
  "service.restart",
  "playground.chat",
  "history.export",
];

export default function SystemAudit({ tick }: { tick: StreamTick | null }) {
  const [action, setAction] = useState("");
  const [outcome, setOutcome] = useState("");
  const [username, setUsername] = useState("");
  const [page, setPage] = useState(1);
  const pageSize = 20;
  const [data, setData] = useState<AuditResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<AuditLog | null>(null);
  const [overview, setOverview] = useState<OverviewData | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiJson<AuditResponse>(
        `/api/audit${buildQuery({
          action: action || undefined,
          outcome: outcome || undefined,
          username: username || undefined,
          page,
          page_size: pageSize,
        })}`,
      );
      setData(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : "加载审计日志失败");
    } finally {
      setLoading(false);
    }
  }, [action, outcome, username, page]);

  const loadOverview = useCallback(async () => {
    try {
      const res = await apiJson<OverviewData>("/api/overview");
      setOverview(res);
    } catch {
      // 忽略
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    loadOverview();
  }, [loadOverview]);

  useEffect(() => {
    if (!tick) return;
    setOverview((prev) => ({ ...(prev || ({} as OverviewData)), ...tick.overview }));
  }, [tick]);

  const totalPages = data ? Math.max(1, Math.ceil(data.total / pageSize)) : 1;
  const outbox = data?.outbox_status;
  const pending = data?.outbox_pending ?? overview?.audit_outbox_pending ?? 0;

  return (
    <div className="page">
      <section className="section-head">
        <div>
          <h2>系统与审计</h2>
          <span className="subtext">
            本地操作审计与门户统一审计 outbox 状态；普通 GET 查询不进入审计
          </span>
        </div>
        <div className="head-actions">
          <button className="btn" onClick={() => { load(); loadOverview(); }} disabled={loading}>
            刷新
          </button>
        </div>
      </section>

      <div className="grid two-col">
        <section className="card">
          <div className="card-head">
            <h3>审计上报（outbox）</h3>
            <span className={`badge ${pending > 0 ? "yellow" : "green"}`}>
              待发送 {pending}
            </span>
          </div>
          <div className="info-list">
            <div>
              <span className="label">最老待发送时间</span>
              <span className="mono">
                {data?.outbox_oldest_pending_at ? fmtTime(data.outbox_oldest_pending_at) : "-"}
              </span>
            </div>
            <div>
              <span className="label">最近上报成功</span>
              <span className="mono">{outbox?.last_success_at ? fmtTime(outbox.last_success_at) : "-"}</span>
            </div>
            <div>
              <span className="label">最近尝试时间</span>
              <span className="mono">{outbox?.last_attempt_at ? fmtTime(outbox.last_attempt_at) : "-"}</span>
            </div>
            <div>
              <span className="label">最近上报错误</span>
              <span className="mono error-text">{outbox?.last_error || "-"}</span>
            </div>
          </div>
        </section>

        <section className="card">
          <div className="card-head">
            <h3>服务状态</h3>
            <span className={`badge ${overview?.service?.active ? "green" : "red"}`}>
              {overview?.service?.active ? "运行中" : overview?.service?.state || "未知"}
            </span>
          </div>
          <div className="info-list">
            <div>
              <span className="label">llama-server 单元</span>
              <span className="mono">{overview?.service?.unit || "-"}</span>
            </div>
            <div>
              <span className="label">健康检查</span>
              <span className="mono">
                {overview?.health?.up ? "正常" : overview?.health?.status || "不可用"}
              </span>
            </div>
            <div>
              <span className="label">模型 / 上游</span>
              <span className="mono">
                {overview?.model?.name || "-"} · {overview?.model?.upstream || "-"}
              </span>
            </div>
            <div>
              <span className="label">llama-server 日志</span>
              <span className="subtext">
                如需查看请登录主机执行 journalctl -u {overview?.service?.unit || "qwen-server"} -n 200
              </span>
            </div>
          </div>
        </section>
      </div>

      <section className="section-head" style={{ marginTop: 22 }}>
        <div>
          <h2>本地操作审计</h2>
          <span className="subtext">app.login / 取消 / 启停 / 重启 / Playground / 导出</span>
        </div>
      </section>

      <section className="card filter-card">
        <div className="filter-grid">
          <label>
            <span className="label">操作</span>
            <select
              value={action}
              onChange={(e) => {
                setAction(e.target.value);
                setPage(1);
              }}
            >
              <option value="">全部</option>
              {ACTIONS.map((a) => (
                <option key={a} value={a}>
                  {a}
                </option>
              ))}
            </select>
          </label>
          <label>
            <span className="label">结果</span>
            <select
              value={outcome}
              onChange={(e) => {
                setOutcome(e.target.value);
                setPage(1);
              }}
            >
              <option value="">全部</option>
              <option value="success">success</option>
              <option value="failure">failure</option>
              <option value="denied">denied</option>
            </select>
          </label>
          <label>
            <span className="label">操作者</span>
            <input
              value={username}
              placeholder="如 admin"
              onChange={(e) => {
                setUsername(e.target.value);
                setPage(1);
              }}
            />
          </label>
        </div>
      </section>

      {error && <div className="alert error">{error}</div>}

      <div className="card table-card">
        {loading && !data ? (
          <LoadingBlock />
        ) : !data || data.items.length === 0 ? (
          <EmptyState text="暂无审计记录" />
        ) : (
          <>
            <div className="table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>时间</th>
                    <th>操作者</th>
                    <th>操作</th>
                    <th>对象</th>
                    <th>结果</th>
                    <th>IP</th>
                    <th>详情</th>
                  </tr>
                </thead>
                <tbody>
                  {data.items.map((item) => (
                    <tr key={item.event_id} className="clickable" onClick={() => setSelected(item)}>
                      <td className="mono">{fmtTime(item.ts)}</td>
                      <td>
                        {item.actor_username || "-"}
                        <div className="subtext">{item.actor_type}</div>
                      </td>
                      <td className="mono">{item.action}</td>
                      <td className="mono">
                        {item.target_type || "-"}
                        {item.target_id ? ` · ${shortId(item.target_id, 12)}` : ""}
                      </td>
                      <td>
                        <span className={outcomeClass(item.outcome)}>{item.outcome}</span>
                      </td>
                      <td className="mono">{item.client_ip || "-"}</td>
                      <td className="prompt-cell">
                        {item.reason || (item.detail ? JSON.stringify(item.detail) : "-")}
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
        open={selected !== null}
        title={`审计事件 ${selected ? selected.action : ""}`}
        onClose={() => setSelected(null)}
      >
        {selected && (
          <div className="detail">
            <div className="detail-row">
              <span className={outcomeClass(selected.outcome)}>{selected.outcome}</span>
              <span className="badge gray">{selected.actor_type}</span>
            </div>
            <div className="detail-grid">
              <div>
                <span className="label">event_id</span>
                <span className="mono">{selected.event_id}</span>
              </div>
              <div>
                <span className="label">时间</span>
                <span className="mono">{fmtTime(selected.ts)}</span>
              </div>
              <div>
                <span className="label">操作者</span>
                <span className="mono">
                  {selected.actor_username || "-"} ({selected.actor_sub || "-"})
                </span>
              </div>
              <div>
                <span className="label">操作</span>
                <span className="mono">{selected.action}</span>
              </div>
              <div>
                <span className="label">目标</span>
                <span className="mono">
                  {selected.target_type || "-"} / {selected.target_id || "-"}
                </span>
              </div>
              <div>
                <span className="label">IP</span>
                <span className="mono">{selected.client_ip || "-"}</span>
              </div>
              <div>
                <span className="label">request_id</span>
                <span className="mono">{selected.request_id || "-"}</span>
              </div>
              <div>
                <span className="label">原因</span>
                <span className="mono">{selected.reason || "-"}</span>
              </div>
            </div>
            <h4>User-Agent</h4>
            <pre className="text-block">{selected.user_agent || "-"}</pre>
            <h4>detail</h4>
            <JsonBlock value={selected.detail || {}} />
          </div>
        )}
      </Drawer>
    </div>
  );
}
