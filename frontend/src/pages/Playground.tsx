import { useEffect, useRef, useState } from "react";
import { ApiError, authorizedFetch } from "../api/client";
import { fmtDuration, fmtNum } from "../utils";

interface ChatMessage {
  role: "user" | "assistant";
  content: string;
  reasoning?: string;
}

interface Stats {
  promptTokens: number | null;
  completionTokens: number | null;
  totalTokens: number | null;
  ttftMs: number | null;
  tps: number | null;
  elapsedMs: number | null;
}

const EMPTY_STATS: Stats = {
  promptTokens: null,
  completionTokens: null,
  totalTokens: null,
  ttftMs: null,
  tps: null,
  elapsedMs: null,
};

export default function Playground() {
  const [systemPrompt, setSystemPrompt] = useState("你是一个乐于助人的中文助手。");
  const [temperature, setTemperature] = useState(0.7);
  const [maxTokens, setMaxTokens] = useState(512);
  const [streamEnabled, setStreamEnabled] = useState(true);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [input, setInput] = useState("");
  const [sending, setSending] = useState(false);
  const [liveText, setLiveText] = useState("");
  const [liveReasoning, setLiveReasoning] = useState("");
  const [stats, setStats] = useState<Stats>(EMPTY_STATS);
  const [error, setError] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [messages, liveText]);

  const send = async () => {
    const text = input.trim();
    if (!text || sending) return;
    setError(null);
    setSending(true);
    setLiveText("");
    setLiveReasoning("");
    setStats(EMPTY_STATS);
    setInput("");

    const userMessage: ChatMessage = { role: "user", content: text };
    const conversation = [...messages, userMessage];
    setMessages((prev) => [...prev, userMessage]);

    const apiMessages: Array<{ role: string; content: string }> = [];
    if (systemPrompt.trim()) {
      apiMessages.push({ role: "system", content: systemPrompt.trim() });
    }
    for (const m of conversation) {
      apiMessages.push({ role: m.role, content: m.content });
    }
    const payload = {
      messages: apiMessages,
      temperature,
      max_tokens: maxTokens,
      stream: streamEnabled,
    };

    const controller = new AbortController();
    abortRef.current = controller;
    const startedAt = performance.now();
    let ttftMs: number | null = null;
    let fullText = "";
    let fullReasoning = "";
    let completionTokens: number | null = null;
    let promptTokens: number | null = null;
    let totalTokens: number | null = null;
    let tps: number | null = null;

    try {
      const res = await authorizedFetch("/api/playground/chat", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
        signal: controller.signal,
      });
      if (!res.ok) {
        const body = await res.json().catch(() => null);
        const message =
          (body as { error?: string } | null)?.error || `Playground 请求失败（${res.status}）`;
        throw new ApiError(res.status, message);
      }
      const contentType = res.headers.get("content-type") || "";
      if (!streamEnabled || !contentType.includes("text/event-stream")) {
        const data = (await res.json()) as {
          choices?: Array<{ message?: { content?: string; reasoning_content?: string } }>;
          usage?: { prompt_tokens?: number; completion_tokens?: number; total_tokens?: number };
          timings?: { predicted_per_second?: number };
        };
        const content = data.choices?.[0]?.message?.content || "";
        const reasoning = data.choices?.[0]?.message?.reasoning_content || "";
        promptTokens = data.usage?.prompt_tokens ?? null;
        completionTokens = data.usage?.completion_tokens ?? null;
        totalTokens = data.usage?.total_tokens ?? null;
        tps = data.timings?.predicted_per_second ?? null;
        const elapsed = Math.round(performance.now() - startedAt);
        setStats({
          promptTokens,
          completionTokens,
          totalTokens,
          ttftMs: elapsed,
          tps,
          elapsedMs: elapsed,
        });
        setMessages((prev) => [...prev, { role: "assistant", content, reasoning }]);
        return;
      }

      const reader = res.body?.getReader();
      if (!reader) throw new Error("浏览器不支持流式读取");
      const decoder = new TextDecoder("utf-8");
      let buffer = "";
      let done = false;
      while (!done) {
        const chunk = await reader.read();
        if (chunk.done) break;
        buffer += decoder.decode(chunk.value, { stream: true });
        let idx = buffer.indexOf("\n");
        while (idx >= 0) {
          const line = buffer.slice(0, idx).trim();
          buffer = buffer.slice(idx + 1);
          idx = buffer.indexOf("\n");
          if (!line.startsWith("data:")) continue;
          const payloadStr = line.slice(5).trim();
          if (!payloadStr || payloadStr === "[DONE]") {
            if (payloadStr === "[DONE]") done = true;
            continue;
          }
          let obj: {
            choices?: Array<{
              delta?: { content?: string; reasoning_content?: string; role?: string };
              finish_reason?: string | null;
            }>;
            usage?: { prompt_tokens?: number; completion_tokens?: number; total_tokens?: number };
            timings?: { predicted_per_second?: number };
          };
          try {
            obj = JSON.parse(payloadStr);
          } catch {
            continue;
          }
          const delta = obj.choices?.[0]?.delta;
          if (delta?.reasoning_content) {
            fullReasoning += delta.reasoning_content;
            setLiveReasoning(fullReasoning);
            if (ttftMs === null) ttftMs = Math.round(performance.now() - startedAt);
          }
          if (delta?.content) {
            fullText += delta.content;
            if (ttftMs === null) ttftMs = Math.round(performance.now() - startedAt);
            setLiveText(fullText);
            setStats((prev) => ({
              ...prev,
              ttftMs,
              elapsedMs: Math.round(performance.now() - startedAt),
            }));
          }
          if (obj.usage) {
            promptTokens = obj.usage.prompt_tokens ?? promptTokens;
            completionTokens = obj.usage.completion_tokens ?? completionTokens;
            totalTokens = obj.usage.total_tokens ?? totalTokens;
          }
          if (obj.timings?.predicted_per_second) {
            tps = obj.timings.predicted_per_second;
          }
        }
      }
      const elapsed = Math.round(performance.now() - startedAt);
      const finalTps =
        tps ??
        (completionTokens && elapsed > 0
          ? Number(((completionTokens / (elapsed - (ttftMs ?? 0))) * 1000).toFixed(2))
          : null);
      setStats({
        promptTokens,
        completionTokens,
        totalTokens,
        ttftMs,
        tps: finalTps,
        elapsedMs: elapsed,
      });
      setMessages((prev) => [
        ...prev,
        { role: "assistant", content: fullText, reasoning: fullReasoning || undefined },
      ]);
      setLiveText("");
      setLiveReasoning("");
    } catch (err) {
      if ((err as Error).name === "AbortError") {
        if (fullText) {
          setMessages((prev) => [
            ...prev,
            { role: "assistant", content: fullText, reasoning: fullReasoning || undefined },
          ]);
        }
        setLiveText("");
        setLiveReasoning("");
      } else {
        setError(err instanceof Error ? err.message : "Playground 请求失败");
        if (fullText) {
          setMessages((prev) => [
            ...prev,
            { role: "assistant", content: fullText, reasoning: fullReasoning || undefined },
          ]);
          setLiveText("");
          setLiveReasoning("");
        }
      }
    } finally {
      setSending(false);
      abortRef.current = null;
    }
  };

  const stop = () => {
    abortRef.current?.abort();
  };

  const clearConversation = () => {
    if (sending) return;
    setMessages([]);
    setStats(EMPTY_STATS);
    setError(null);
    setLiveText("");
    setLiveReasoning("");
  };

  return (
    <div className="page playground-page">
      <section className="section-head">
        <div>
          <h2>Playground</h2>
          <span className="subtext">
            由面板后端代持 llama API Key 转发；请求会出现在「并发」列表并标记 via=playground
          </span>
        </div>
      </section>

      <div className="playground-layout">
        <div className="card chat-card">
          <div className="chat-messages" ref={scrollRef}>
            {messages.length === 0 && !liveText && (
              <div className="empty-state">输入消息开始对话，支持流式逐字输出。</div>
            )}
            {messages.map((m, idx) => (
              <div key={idx} className={`chat-bubble-row ${m.role}`}>
                <div className="chat-avatar">{m.role === "user" ? "我" : "AI"}</div>
                <div className={`chat-bubble ${m.role}`}>
                  {m.reasoning && (
                    <details className="reasoning-block">
                      <summary>思考过程</summary>
                      <pre>{m.reasoning}</pre>
                    </details>
                  )}
                  <div className="chat-content">{m.content}</div>
                </div>
              </div>
            ))}
            {sending && (
              <div className="chat-bubble-row assistant">
                <div className="chat-avatar">AI</div>
                <div className="chat-bubble assistant">
                  {liveReasoning && (
                    <details className="reasoning-block" open>
                      <summary>思考过程</summary>
                      <pre>{liveReasoning}</pre>
                    </details>
                  )}
                  <div className="chat-content">
                    {liveText || <span className="typing">正在生成<span className="dots">...</span></span>}
                  </div>
                </div>
              </div>
            )}
          </div>
          {error && <div className="alert error">{error}</div>}
          <div className="chat-input-row">
            <textarea
              value={input}
              placeholder="输入消息，Enter 发送，Shift+Enter 换行"
              onChange={(e) => setInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  send();
                }
              }}
              rows={3}
              disabled={sending}
            />
            <div className="chat-buttons">
              {sending ? (
                <button className="btn danger-outline" onClick={stop}>
                  停止
                </button>
              ) : (
                <button className="btn primary" onClick={send} disabled={!input.trim()}>
                  发送
                </button>
              )}
              <button className="btn ghost" onClick={clearConversation} disabled={sending}>
                清空对话
              </button>
            </div>
          </div>
        </div>

        <div className="playground-side">
          <div className="card">
            <div className="card-head">
              <h3>参数设置</h3>
            </div>
            <label className="field">
              <span className="label">System 提示词</span>
              <textarea
                rows={3}
                value={systemPrompt}
                onChange={(e) => setSystemPrompt(e.target.value)}
                disabled={sending}
              />
            </label>
            <label className="field">
              <span className="label">
                temperature <span className="mono">{temperature.toFixed(2)}</span>
              </span>
              <input
                type="range"
                min={0}
                max={2}
                step={0.05}
                value={temperature}
                onChange={(e) => setTemperature(Number(e.target.value))}
                disabled={sending}
              />
            </label>
            <label className="field">
              <span className="label">max_tokens</span>
              <input
                type="number"
                min={1}
                max={4096}
                value={maxTokens}
                onChange={(e) => setMaxTokens(Math.max(1, Number(e.target.value) || 1))}
                disabled={sending}
              />
            </label>
            <label className="checkbox-field">
              <input
                type="checkbox"
                checked={streamEnabled}
                onChange={(e) => setStreamEnabled(e.target.checked)}
                disabled={sending}
              />
              <span>流式输出（stream）</span>
            </label>
          </div>

          <div className="card">
            <div className="card-head">
              <h3>本次统计</h3>
            </div>
            <div className="info-list">
              <div>
                <span className="label">TTFT</span>
                <span className="mono">{fmtDuration(stats.ttftMs)}</span>
              </div>
              <div>
                <span className="label">总耗时</span>
                <span className="mono">{fmtDuration(stats.elapsedMs)}</span>
              </div>
              <div>
                <span className="label">tokens</span>
                <span className="mono">
                  prompt {stats.promptTokens ?? "-"} / completion {stats.completionTokens ?? "-"} / total{" "}
                  {stats.totalTokens ?? "-"}
                </span>
              </div>
              <div>
                <span className="label">tok/s</span>
                <span className="mono">{stats.tps === null ? "-" : fmtNum(stats.tps, 2)}</span>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
