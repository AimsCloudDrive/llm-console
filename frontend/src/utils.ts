export function fmtTime(ms?: number | null): string {
  if (!ms) return "-";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(
    d.getMinutes(),
  )}:${pad(d.getSeconds())}`;
}

export function fmtTimeShort(ms?: number | null): string {
  if (!ms) return "-";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function fmtDuration(ms?: number | null): string {
  if (ms === null || ms === undefined) return "-";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  const m = Math.floor(s / 60);
  const rest = Math.round(s % 60);
  if (m < 60) return `${m}m${String(rest).padStart(2, "0")}s`;
  const h = Math.floor(m / 60);
  return `${h}h${String(m % 60).padStart(2, "0")}m`;
}

export function fmtUptime(ms?: number | null): string {
  if (ms === null || ms === undefined) return "-";
  const totalSec = Math.floor(ms / 1000);
  const days = Math.floor(totalSec / 86400);
  const hours = Math.floor((totalSec % 86400) / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  if (days > 0) return `${days}天 ${hours}小时`;
  if (hours > 0) return `${hours}小时 ${mins}分`;
  return `${mins}分 ${totalSec % 60}秒`;
}

export function fmtBytes(n?: number | null): string {
  if (n === null || n === undefined) return "不可用";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = n;
  let i = 0;
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024;
    i += 1;
  }
  return i === 0 ? `${value} ${units[i]}` : `${value.toFixed(2)} ${units[i]}`;
}

export function fmtNum(n?: number | null, digits = 1): string {
  if (n === null || n === undefined || Number.isNaN(n)) return "不可用";
  return Number(n).toFixed(digits);
}

export function fmtPercent(n?: number | null, digits = 1): string {
  if (n === null || n === undefined || Number.isNaN(n)) return "不可用";
  return `${Number(n).toFixed(digits)}%`;
}

export function shortId(id?: string | null, len = 8): string {
  if (!id) return "-";
  return id.length <= len ? id : id.slice(0, len);
}

export function statusLabel(status?: string | null): string {
  switch (status) {
    case "queued":
      return "排队中";
    case "processing":
      return "生成中";
    case "completed":
      return "已完成";
    case "cancelled":
      return "已取消";
    case "failed":
      return "失败";
    case "cancelling":
      return "取消中";
    default:
      return status || "未知";
  }
}

export function statusClass(status?: string | null): string {
  switch (status) {
    case "queued":
      return "badge yellow";
    case "processing":
      return "badge blue";
    case "completed":
      return "badge green";
    case "cancelled":
      return "badge gray";
    case "failed":
      return "badge red";
    default:
      return "badge gray";
  }
}

export function outcomeClass(outcome?: string | null): string {
  if (outcome === "success") return "badge green";
  if (outcome === "denied") return "badge yellow";
  if (outcome === "failure") return "badge red";
  return "badge gray";
}

export function previewText(text?: string | null, max = 120): string {
  if (!text) return "";
  const single = text.replace(/\s+/g, " ").trim();
  return single.length > max ? `${single.slice(0, max)}…` : single;
}

export function fmtEpoch(ms?: number | null): string {
  return ms ? fmtTime(ms) : "-";
}

export function localDateTimeToMs(value: string): number | undefined {
  if (!value) return undefined;
  const t = new Date(value).getTime();
  return Number.isNaN(t) ? undefined : t;
}
