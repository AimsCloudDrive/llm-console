import {
  AccessDeniedError,
  clearSession,
  getSession,
  notifyDenied,
  reauthorize,
  refreshAccessToken,
} from "../auth/oauth";

export class ApiError extends Error {
  status: number;
  code: string;
  constructor(status: number, message: string, code = "error") {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

async function ensureToken(forceRefresh = false): Promise<string | null> {
  const session = getSession();
  if (!session) return null;
  if (forceRefresh || session.expiresAt - Date.now() < 5000) {
    const ok = await refreshAccessToken();
    if (ok) return getSession()?.accessToken || null;
    if (forceRefresh) return null;
  }
  return session.accessToken;
}

async function handleReauth(): Promise<never> {
  clearSession();
  const ok = await reauthorize();
  if (!ok) {
    throw new ApiError(401, "登录已失效，请重新登录");
  }
  throw new ApiError(401, "正在重新跳转登录...");
}

function parseError(status: number, body: unknown, fallback: string): ApiError {
  const obj = (body || {}) as { error?: string; code?: string; message?: string };
  const message = obj.error || obj.message || fallback;
  return new ApiError(status, message, obj.code || "");
}

/** 携带门户 Bearer 令牌的 fetch，401 自动刷新一次并重试；403 触发无权限状态。 */
export async function authorizedFetch(input: string, init: RequestInit = {}, retry = true): Promise<Response> {
  let token = await ensureToken();
  if (!token) {
    await handleReauth();
  }
  const headers = new Headers(init.headers || {});
  headers.set("Authorization", `Bearer ${token}`);
  const res = await fetch(input, { ...init, headers, credentials: "omit" });
  if (res.status === 401 && retry) {
    const refreshed = await refreshAccessToken();
    if (refreshed) {
      return authorizedFetch(input, init, false);
    }
    return handleReauth();
  }
  if (res.status === 401 && !retry) {
    return handleReauth();
  }
  if (res.status === 403) {
    const body = await res.json().catch(() => null);
    const err = parseError(403, body, "当前账号无权限访问该应用");
    notifyDenied(err.message);
    throw new AccessDeniedError(err.message);
  }
  return res;
}

export async function apiJson<T>(path: string, init: RequestInit = {}): Promise<T> {
  const res = await authorizedFetch(path, init);
  const body = await res.json().catch(() => null);
  if (!res.ok) {
    throw parseError(res.status, body, `请求失败（${res.status}）`);
  }
  return body as T;
}

export async function apiPostJson<T>(path: string, body: unknown = {}): Promise<T> {
  return apiJson<T>(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
}

export async function downloadWithAuth(path: string): Promise<void> {
  const res = await authorizedFetch(path);
  if (!res.ok) {
    const body = await res.json().catch(() => null);
    throw parseError(res.status, body, "导出失败");
  }
  const disposition = res.headers.get("content-disposition") || "";
  const match = disposition.match(/filename="([^"]+)"/);
  const filename = match ? match[1] : "export.json";
  const blob = await res.blob();
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function buildQuery(params: Record<string, string | number | undefined | null>): string {
  const search = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v === undefined || v === null || v === "") continue;
    search.set(k, String(v));
  }
  const qs = search.toString();
  return qs ? `?${qs}` : "";
}
