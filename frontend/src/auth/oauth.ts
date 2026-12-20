import type { AuthUser } from "../types";

export interface SsoConfig {
  issuer: string;
  client_id: string;
  redirect_uri: string;
}

export interface TokenSession {
  accessToken: string;
  refreshToken: string;
  expiresAt: number;
  user: AuthUser;
}

interface TokenResponse {
  access_token: string;
  token_type?: string;
  expires_in: number;
  refresh_token: string;
  user: AuthUser;
}

interface ErrorBody {
  error?: string;
  code?: string;
}

let ssoConfig: SsoConfig | null = null;
let session: TokenSession | null = null;
let refreshInFlight: Promise<boolean> | null = null;
let redirecting = false;
let callbackInFlight: Promise<CallbackResult> | null = null;

export class AccessDeniedError extends Error {
  constructor(message = "当前账号无权限访问该应用") {
    super(message);
    this.name = "AccessDeniedError";
  }
}

export function notifyDenied(message?: string): void {
  clearSession();
  window.dispatchEvent(new CustomEvent("llm-console-denied", { detail: message || "" }));
}

export function getSession(): TokenSession | null {
  return session;
}

export function clearSession(): void {
  session = null;
}

export function getSsoConfig(): SsoConfig | null {
  return ssoConfig;
}

export async function ensureSsoConfig(): Promise<SsoConfig> {
  if (ssoConfig) return ssoConfig;
  const res = await fetch("/api/auth/sso/config", { credentials: "omit" });
  const data = (await res.json().catch(() => null)) as Partial<SsoConfig> | null;
  if (!res.ok || !data || !data.issuer || !data.client_id || !data.redirect_uri) {
    throw new Error("无法获取门户 SSO 配置");
  }
  ssoConfig = {
    issuer: data.issuer.replace(/\/+$/, ""),
    client_id: data.client_id,
    redirect_uri: data.redirect_uri,
  };
  return ssoConfig;
}

// ---------- PKCE 临时存储（仅 state / code_verifier，回调后立即删除） ----------

const PKCE_KEY = "llm_console_pkce";
const REDIRECT_GUARD_KEY = "llm_console_redirect_guard";
const REDIRECT_GUARD_MS = 15000;

interface PkceRecord {
  state: string;
  verifier: string;
  redirectUri: string;
}

function base64UrlEncode(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function randomUrlSafe(byteLength: number): string {
  const bytes = new Uint8Array(byteLength);
  crypto.getRandomValues(bytes);
  return base64UrlEncode(bytes);
}

async function pkceChallenge(verifier: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
  return base64UrlEncode(new Uint8Array(digest));
}

function readPkce(): PkceRecord | null {
  try {
    const raw = sessionStorage.getItem(PKCE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<PkceRecord>;
    if (
      typeof parsed.state === "string" &&
      typeof parsed.verifier === "string" &&
      typeof parsed.redirectUri === "string"
    ) {
      return { state: parsed.state, verifier: parsed.verifier, redirectUri: parsed.redirectUri };
    }
    return null;
  } catch {
    return null;
  }
}

function clearPkce(): void {
  try {
    sessionStorage.removeItem(PKCE_KEY);
  } catch {
    // 忽略
  }
}

function canReauthorize(): boolean {
  try {
    const last = Number(sessionStorage.getItem(REDIRECT_GUARD_KEY) || "0");
    return !last || Date.now() - last > REDIRECT_GUARD_MS;
  } catch {
    return true;
  }
}

function markReauthorize(): void {
  try {
    sessionStorage.setItem(REDIRECT_GUARD_KEY, String(Date.now()));
  } catch {
    // 忽略
  }
}

export function clearRedirectGuard(): void {
  try {
    sessionStorage.removeItem(REDIRECT_GUARD_KEY);
  } catch {
    // 忽略
  }
}

export async function beginAuthorization(): Promise<boolean> {
  if (redirecting) return true;
  redirecting = true;
  try {
    const cfg = await ensureSsoConfig();
    const state = randomUrlSafe(24);
    const verifier = randomUrlSafe(48);
    const redirect = cfg.redirect_uri;
    try {
      sessionStorage.setItem(
        PKCE_KEY,
        JSON.stringify({ state, verifier, redirectUri: redirect } satisfies PkceRecord),
      );
    } catch {
      // 忽略存储不可用
    }
    const challenge = await pkceChallenge(verifier);
    const params = new URLSearchParams({
      response_type: "code",
      client_id: cfg.client_id,
      redirect_uri: redirect,
      state,
      code_challenge: challenge,
      code_challenge_method: "S256",
    });
    window.location.assign(`${cfg.issuer}/oauth/authorize?${params.toString()}`);
    return true;
  } catch {
    redirecting = false;
    return false;
  }
}

export async function reauthorize(): Promise<boolean> {
  if (redirecting) return true;
  if (!canReauthorize()) return false;
  markReauthorize();
  return beginAuthorization();
}

// ---------- 回调处理 ----------

export type CallbackResult =
  | { kind: "success"; user: AuthUser }
  | { kind: "denied"; message?: string }
  | { kind: "error"; message: string };

async function doHandleCallback(): Promise<CallbackResult> {
  const params = new URLSearchParams(window.location.search);
  const error = params.get("error");
  const code = params.get("code");
  const state = params.get("state");
  const stored = readPkce();
  clearPkce();

  if (error) {
    if (error === "access_denied") {
      return { kind: "denied", message: params.get("error_description") || undefined };
    }
    return { kind: "error", message: params.get("error_description") || `授权失败：${error}` };
  }
  if (!code) {
    return { kind: "error", message: "登录回调缺少授权码" };
  }
  if (!stored || !state || state !== stored.state) {
    return { kind: "error", message: "登录状态校验失败（state 不匹配），请重新登录" };
  }

  try {
    const res = await fetch("/api/auth/sso/callback", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "omit",
      body: JSON.stringify({
        code,
        code_verifier: stored.verifier,
        redirect_uri: stored.redirectUri,
        state,
      }),
    });
    const data = (await res.json().catch(() => null)) as (TokenResponse & ErrorBody) | null;
    if (!res.ok || !data || !data.access_token || !data.refresh_token) {
      if (res.status === 403 || data?.code === "access_denied") {
        return { kind: "denied", message: data?.error };
      }
      return { kind: "error", message: data?.error || `换取令牌失败（${res.status}）` };
    }
    session = {
      accessToken: data.access_token,
      refreshToken: data.refresh_token,
      expiresAt: Date.now() + (data.expires_in || 900) * 1000,
      user: data.user,
    };
    window.history.replaceState({}, "", "/");
    clearRedirectGuard();
    return { kind: "success", user: data.user };
  } catch (err) {
    return {
      kind: "error",
      message: err instanceof Error ? `网络异常，无法完成登录：${err.message}` : "网络异常，无法完成登录",
    };
  }
}

export function handleCallback(): Promise<CallbackResult> {
  if (!callbackInFlight) {
    callbackInFlight = doHandleCallback();
  }
  return callbackInFlight;
}

// ---------- 刷新令牌 ----------

export async function refreshAccessToken(): Promise<boolean> {
  if (!session?.refreshToken) return false;
  if (refreshInFlight) return refreshInFlight;
  const refreshToken = session.refreshToken;

  refreshInFlight = (async () => {
    try {
      const res = await fetch("/api/auth/sso/refresh", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "omit",
        body: JSON.stringify({ refresh_token: refreshToken }),
      });
      const data = (await res.json().catch(() => null)) as (TokenResponse & ErrorBody) | null;
      if (res.status === 403) return false;
      if (!res.ok || !data || !data.access_token || !data.refresh_token) return false;
      if (!session) return false;
      session = {
        accessToken: data.access_token,
        refreshToken: data.refresh_token,
        expiresAt: Date.now() + (data.expires_in || 900) * 1000,
        user: data.user || session.user,
      };
      return true;
    } catch {
      return false;
    }
  })();

  try {
    return await refreshInFlight;
  } finally {
    refreshInFlight = null;
  }
}

// ---------- 退出登录 ----------

export function logout(): void {
  clearSession();
  clearRedirectGuard();
  redirecting = true;
  const cfg = ssoConfig;
  const issuer = cfg?.issuer || "https://aims.nevermonarch.cn";
  const clientId = cfg?.client_id || "llm-console";
  const params = new URLSearchParams({
    client_id: clientId,
    post_logout_redirect_uri: window.location.origin,
  });
  window.location.assign(`${issuer}/oauth/logout?${params.toString()}`);
}
