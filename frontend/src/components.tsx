import React, { ReactNode } from "react";

export function Drawer({
  open,
  title,
  onClose,
  children,
  width = 620,
}: {
  open: boolean;
  title: ReactNode;
  onClose: () => void;
  children: ReactNode;
  width?: number;
}) {
  if (!open) return null;
  return (
    <div className="drawer-overlay" onMouseDown={onClose}>
      <div
        className="drawer"
        style={{ width: `min(${width}px, 96vw)` }}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="drawer-head">
          <div className="drawer-title">{title}</div>
          <button className="btn ghost icon" onClick={onClose} aria-label="关闭">
            ✕
          </button>
        </div>
        <div className="drawer-body">{children}</div>
      </div>
    </div>
  );
}

export function ConfirmModal({
  open,
  title,
  message,
  confirmLabel = "确认",
  danger = false,
  busy = false,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  message: ReactNode;
  confirmLabel?: string;
  danger?: boolean;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  if (!open) return null;
  return (
    <div className="modal-overlay" onMouseDown={onCancel}>
      <div className="modal" onMouseDown={(e) => e.stopPropagation()}>
        <div className="modal-title">{title}</div>
        <div className="modal-message">{message}</div>
        <div className="modal-actions">
          <button className="btn ghost" onClick={onCancel} disabled={busy}>
            取消
          </button>
          <button
            className={`btn ${danger ? "danger" : "primary"}`}
            onClick={onConfirm}
            disabled={busy}
          >
            {busy ? "执行中..." : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

export function JsonBlock({ value }: { value: unknown }) {
  let text = "";
  try {
    text = JSON.stringify(value, null, 2);
  } catch {
    text = String(value);
  }
  return <pre className="json-block">{text}</pre>;
}

export function Sparkline({
  values,
  color = "#4f8cff",
  height = 64,
}: {
  values: Array<number | null | undefined>;
  color?: string;
  height?: number;
}) {
  const width = 320;
  const numeric = values.filter((v): v is number => typeof v === "number" && Number.isFinite(v));
  if (numeric.length === 0) {
    return (
      <div className="sparkline-empty" style={{ height }}>
        暂无采样数据
      </div>
    );
  }
  let min = Math.min(...numeric);
  let max = Math.max(...numeric);
  if (max - min < 1e-6) {
    max = min + 1;
  }
  const pad = (max - min) * 0.1;
  min -= pad;
  max += pad;
  const n = Math.max(values.length - 1, 1);
  const segments: string[] = [];
  let current: string[] = [];
  values.forEach((v, i) => {
    if (typeof v !== "number" || !Number.isFinite(v)) {
      if (current.length > 1) segments.push(current.join(" "));
      current = [];
      return;
    }
    const x = (i / n) * width;
    const y = height - ((v - min) / (max - min)) * height;
    current.push(`${current.length === 0 ? "M" : "L"}${x.toFixed(1)},${y.toFixed(1)}`);
  });
  if (current.length > 1) segments.push(current.join(" "));
  return (
    <svg
      className="sparkline"
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      style={{ height }}
    >
      {segments.map((d, idx) => (
        <path key={idx} d={d} fill="none" stroke={color} strokeWidth={2} vectorEffect="non-scaling-stroke" />
      ))}
    </svg>
  );
}

export function EmptyState({ text }: { text: string }) {
  return <div className="empty-state">{text}</div>;
}

export function LoadingBlock({ text = "加载中..." }: { text?: string }) {
  return <div className="loading-block">{text}</div>;
}
