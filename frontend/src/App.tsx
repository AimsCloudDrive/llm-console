import { useCallback, useEffect, useState } from "react";
import { authorizedFetch } from "./api/client";
import {
  AccessDeniedError,
  beginAuthorization,
  clearRedirectGuard,
  clearSession,
  ensureSsoConfig,
  getSession,
  getSsoConfig,
  handleCallback,
  logout,
  reauthorize,
  refreshAccessToken,
} from "./auth/oauth";
import type { AuthUser, StreamTick } from "./types";
import Dashboard from "./pages/Dashboard";
import Concurrency from "./pages/Concurrency";
import History from "./pages/History";
import Playground from "./pages/Playground";
import SystemAudit from "./pages/SystemAudit";

type PageKey = "dashboard" | "concurrency" | "history" | "playground" | "system";
type AuthStatus = "loading" | "authed" | "denied" | "error";

const NAV: Array<{ key: PageKey; label: string; path: string }> = [
  { key: "dashboard", label: "总览 / GPU", path: "/" },
  { key: "concurrency", label: "并发", path: "/concurrency" },
  { key: "history", label: "历史", path: "/history" },
  { key: "playground", label: "Playground", path: "/playground" },
  { key: "system", label: "系统 / 审计", path: "/system" },
];

function pageFromPath(pathname: string): PageKey {
  if (pathname.startsWith("/concurrency")) return "concurrency";
  if (pathname.startsWith("/history")) return "history";
  if (pathname.startsWith("/playground")) return "playground";
  if (pathname.startsWith("/system")) return "system";
  return "dashboard";
}

export default function App() {
  const [status, setStatus] = useState<AuthStatus>("loading");
  const [errorMessage, setErrorMessage] = useState("");
  const [deniedMessage, setDeniedMessage] = useState("");
  const [user, setUser] = useState<AuthUser | null>(null);
  const [page, setPage] = useState<PageKey>(() => pageFromPath(window.location.pathname));
  const [tick, setTick] = useState<StreamTick | null>(null);

  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        await ensureSsoConfig();
        const path = window.location.pathname;
        if (path === "/auth/callback") {
          const result = await handleCallback();
          if (!alive) return;
          if (result.kind === "success") {
            setUser(getSession()?.user || null);
            setStatus("authed");
          } else if (result.kind === "denied") {
            setDeniedMessage(result.message || "");
            setStatus("denied");
          } else {
            setErrorMessage(result.message);
            setStatus("error");
          }
          return;
        }
        const session = getSession();
        if (session) {
          setUser(session.user);
          setStatus("authed");
          return;
        }
        const ok = await beginAuthorization();
        if (alive && !ok) {
          setErrorMessage("无法获取门户 SSO 配置或发起登录跳转");
          setStatus("error");
        }
      } catch (err) {
        if (!alive) return;
        setErrorMessage(err instanceof Error ? err.message : "初始化登录失败");
        setStatus("error");
      }
    })();

    const onDenied = (ev: Event) => {
      const detail = (ev as CustomEvent<string>).detail;
      setDeniedMessage(detail || "");
      setUser(null);
      setStatus("denied");
    };
    window.addEventListener("llm-console-denied", onDenied);
    const onPop = () => setPage(pageFromPath(window.location.pathname));
    window.addEventListener("popstate", onPop);
    return () => {
      alive = false;
      window.removeEventListener("llm-console-denied", onDenied);
      window.removeEventListener("popstate", onPop);
    };
  }, []);

  // SSE 实时推送（Bearer 令牌 + 断线指数退避重连）
  useEffect(() => {
    if (status !== "authed") return;
    let cancelled = false;
    let controller: AbortController | null = null;
    let retryTimer: number | null = null;
    let attempt = 0;

    const connect = async () => {
      if (cancelled) return;
      controller = new AbortController();
      try {
        const res = await authorizedFetch("/api/stream", {
          headers: { Accept: "text/event-stream" },
          signal: controller.signal,
        });
        if (!res.ok || !res.body) {
          throw new Error(`实时推送连接失败（${res.status}）`);
        }
        attempt = 0;
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        let eventName = "message";
        let dataLines: string[] = [];

        const dispatch = async () => {
          if (dataLines.length === 0) {
            eventName = "message";
            return;
          }
          const data = dataLines.join("\n");
          const ev = eventName;
          dataLines = [];
          eventName = "message";
          if (ev === "tick") {
            try {
              const parsed = JSON.parse(data) as StreamTick;
              if (!cancelled) setTick(parsed);
            } catch {
              // 忽略格式异常
            }
          } else if (ev === "auth_expired") {
            const ok = await refreshAccessToken();
            if (!ok) {
              clearSession();
              reauthorize();
            }
          }
        };

        while (!cancelled) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          let idx = buffer.indexOf("\n");
          while (idx >= 0) {
            const line = buffer.slice(0, idx).replace(/\r$/, "");
            buffer = buffer.slice(idx + 1);
            idx = buffer.indexOf("\n");
            if (line === "") {
              await dispatch();
              continue;
            }
            if (line.startsWith(":")) continue;
            if (line.startsWith("event:")) {
              eventName = line.slice(6).trim();
            } else if (line.startsWith("data:")) {
              dataLines.push(line.slice(5).trimStart());
            }
          }
        }
      } catch (err) {
        if (cancelled) return;
        if (err instanceof AccessDeniedError) return;
        if ((err as Error).name === "AbortError") return;
      }
      if (cancelled) return;
      attempt += 1;
      const delay = Math.min(10000, 1000 * 2 ** Math.min(attempt - 1, 3));
      retryTimer = window.setTimeout(connect, delay);
    };

    connect();
    return () => {
      cancelled = true;
      controller?.abort();
      if (retryTimer !== null) window.clearTimeout(retryTimer);
    };
  }, [status]);

  const navigate = useCallback((key: PageKey) => {
    const item = NAV.find((n) => n.key === key);
    if (!item) return;
    window.history.pushState({}, "", item.path);
    setPage(key);
  }, []);

  const retryLogin = async () => {
    clearSession();
    clearRedirectGuard();
    setErrorMessage("");
    setStatus("loading");
    const ok = await beginAuthorization();
    if (!ok) {
      setErrorMessage("无法发起登录，请检查门户连接");
      setStatus("error");
    }
  };

  if (status === "loading") {
    return (
      <div className="auth-screen">
        <div className="auth-card">
          <div className="spinner" />
          <div className="auth-title">正在验证 AIMS 统一门户会话...</div>
        </div>
      </div>
    );
  }

  if (status === "denied") {
    return (
      <div className="auth-screen">
        <div className="auth-card">
          <div className="auth-icon denied">403</div>
          <div className="auth-title">仅 admin 账户可访问</div>
          <p className="auth-desc">
            LLM 推理服务管理平台为受限系统应用，当前账号无访问权限。
            {deniedMessage ? `（${deniedMessage}）` : ""}
          </p>
          <div className="auth-actions">
            <button
              className="btn ghost"
              onClick={() => {
                window.location.assign(getSsoConfig()?.issuer || "https://aims.nevermonarch.cn");
              }}
            >
              返回门户
            </button>
            <button className="btn primary" onClick={retryLogin}>
              重新登录
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (status === "error") {
    return (
      <div className="auth-screen">
        <div className="auth-card">
          <div className="auth-icon error">!</div>
          <div className="auth-title">登录失败</div>
          <p className="auth-desc">{errorMessage || "发生未知错误"}</p>
          <div className="auth-actions">
            <button className="btn primary" onClick={retryLogin}>
              重新登录
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="app-shell">
      <header className="topbar">
        <div className="brand">
          <div className="brand-mark">LLM</div>
          <div>
            <div className="brand-title">LLM 推理服务管理平台</div>
            <div className="brand-sub">AIMS · llm-console</div>
          </div>
        </div>
        <nav className="nav">
          {NAV.map((item) => (
            <button
              key={item.key}
              className={`nav-item ${page === item.key ? "active" : ""}`}
              onClick={() => navigate(item.key)}
            >
              {item.label}
            </button>
          ))}
        </nav>
        <div className="user-area">
          <div className="user-chip" title={user?.sub || ""}>
            <span className="user-avatar">{(user?.username || "?").slice(0, 1).toUpperCase()}</span>
            <span>{user?.name || user?.username || "-"}</span>
          </div>
          <button className="btn ghost small" onClick={logout}>
            退出登录
          </button>
        </div>
      </header>
      <main className="content">
        {page === "dashboard" && <Dashboard tick={tick} />}
        {page === "concurrency" && <Concurrency tick={tick} />}
        {page === "history" && <History />}
        {page === "playground" && <Playground />}
        {page === "system" && <SystemAudit tick={tick} />}
      </main>
    </div>
  );
}
