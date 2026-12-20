export interface AuthUser {
  sub: string;
  username: string;
  email?: string;
  name?: string;
}

export interface ServiceStatus {
  unit: string;
  active: boolean;
  state: string;
  sub_state: string;
  main_pid?: number | null;
  active_enter_timestamp?: string | null;
  exec_main_start_timestamp?: string | null;
  n_restarts?: number | null;
}

export interface HealthInfo {
  up: boolean;
  status: string;
  checked_at_ms: number;
}

export interface OverviewData {
  service: ServiceStatus | null;
  health: HealthInfo;
  model: { name: string; upstream: string };
  slots: { total: number; busy: number; available: boolean; ts_ms?: number };
  active_count: number;
  queue_len: number;
  gateway_started_at: number;
  uptime_ms: number;
  audit_outbox_pending: number;
  audit_outbox_oldest_pending_at?: number | null;
  recent_events?: ServiceEvent[];
  now?: number;
}

export interface ServiceEvent {
  _id?: string;
  ts: number;
  component: string;
  event: string;
  detail?: string;
}

export interface GpuSample {
  ts_ms: number;
  card: string;
  name: string;
  vram_used: number | null;
  vram_total: number | null;
  gtt_used: number | null;
  busy_percent: number | null;
  temp_c: number | null;
  power_w: number | null;
  engine_ns: Record<string, number>;
  llama_pid: number | null;
  llama_cpu_percent: number | null;
  tokens_per_second: number | null;
  source: string;
}

export interface GpuResponse {
  range: string;
  current: GpuSample | null;
  history: GpuSample[];
  available: boolean;
}

export interface SlotView {
  id: number;
  is_processing: boolean;
  n_prompt_tokens: number | null;
  n_prompt_tokens_processed: number | null;
  params?: unknown;
  next_token?: unknown;
  request_id?: string | null;
  prompt_text?: string | null;
  client_ip?: string | null;
  endpoint?: string | null;
  via?: string | null;
  actor_username?: string | null;
  ts_start?: number | null;
  elapsed_ms?: number | null;
  ttft_ms?: number | null;
  completion_tokens?: number | null;
  tokens_per_second?: number | null;
  slot_match_confidence?: string | null;
  unknown?: boolean;
}

export interface SlotSnapshot {
  ts_ms: number;
  available: boolean;
  error?: string | null;
  slots: SlotView[];
}

export interface ActiveRequest {
  request_id: string;
  ts_start: number;
  ts_first_byte: number | null;
  status: string;
  endpoint: string;
  method: string;
  model: string | null;
  stream: boolean;
  client_ip: string | null;
  via: string;
  actor_sub?: string | null;
  actor_username?: string | null;
  user_agent?: string | null;
  params: Record<string, unknown>;
  prompt_text: string | null;
  request_body?: unknown;
  response_text: string;
  reasoning_text?: string;
  completion_tokens: number | null;
  prompt_tokens: number | null;
  total_tokens?: number | null;
  ttft_ms: number | null;
  duration_ms?: number | null;
  elapsed_ms?: number | null;
  tokens_per_second: number | null;
  finish_reason: string | null;
  http_status: number | null;
  error: string | null;
  slot_id: number | null;
  slot_match_confidence?: string | null;
  cancelled_at?: number | null;
  cancelled_by?: string | null;
  live?: boolean;
  response_body?: unknown;
  timings?: unknown;
  metrics_source?: string | null;
}

export interface StreamTick {
  overview: OverviewData;
  gpu: GpuSample | null;
  slots: SlotSnapshot;
  active_requests: ActiveRequest[];
  audit_outbox_pending: number;
  now: number;
}

export interface Paginated<T> {
  items: T[];
  total: number;
  page: number;
  page_size: number;
}

export interface HistoryDoc extends ActiveRequest {
  raw_sse?: string | null;
  ts_end?: number | null;
}

export interface AuditLog {
  _id?: string;
  event_id: string;
  ts: number;
  actor_type: string;
  actor_sub?: string | null;
  actor_username?: string | null;
  action: string;
  target_type?: string | null;
  target_id?: string | null;
  outcome: string;
  detail?: Record<string, unknown>;
  reason?: string | null;
  client_ip?: string | null;
  user_agent?: string | null;
  request_id?: string | null;
}

export interface OutboxStatus {
  last_error?: string | null;
  last_attempt_at?: number | null;
  last_success_at?: number | null;
  last_error_at?: number | null;
}

export interface AuditResponse extends Paginated<AuditLog> {
  outbox_pending: number;
  outbox_oldest_pending_at?: number | null;
  outbox_status: OutboxStatus;
}
