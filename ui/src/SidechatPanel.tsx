import { memo, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeftToLine,
  ArrowUp,
  Brain,
  Link2,
  MessagesSquare,
  Radio,
  Square,
  Terminal,
  Trash2,
  User,
} from "lucide-react";
import { CopyButton, Markdown } from "./Markdown";
import { names, ProviderIcon, ProviderMark } from "./ProviderMark";
import { useTranslations } from "./i18n";
import { formatDuration } from "./duration";
import type { Bootstrap, Message, Provider } from "./types";

export interface SidechatStream {
  provider: Provider;
  text: string;
  thinking: string;
  started: string;
  startedMs: number;
}

const providerOrder: Provider[] = ["gemini", "codex", "claude"];

function countSidechatThinkingTools(content: string): {
  hasThought: boolean;
  toolCount: number;
} {
  let hasThought = false;
  let toolCount = 0;
  let pos = 0;
  const len = content.length;
  while (pos < len) {
    let end = content.indexOf("\n", pos);
    if (end === -1) end = len;
    let start = pos;
    let lineEnd = end;
    if (lineEnd > start && content.charCodeAt(lineEnd - 1) === 13) lineEnd--;
    while (start < lineEnd && content.charCodeAt(start) <= 32) start++;
    if (start < lineEnd) {
      if (
        content.startsWith("> ", start) ||
        content.startsWith("Files: ", start) ||
        content.startsWith("MCP ", start)
      ) {
        toolCount++;
      } else if (
        !content.startsWith("Error:", start) &&
        !content.startsWith("⚠", start) &&
        !content.startsWith("↻", start)
      ) {
        hasThought = true;
      }
    }
    pos = end + 1;
  }
  return { hasThought, toolCount };
}

const SidechatThinking = memo(function SidechatThinking({
  content,
  live = false,
}: {
  content: string;
  live?: boolean;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(live);
  useEffect(() => {
    if (live) setOpen(true);
  }, [live]);
  const summary = useMemo(() => countSidechatThinkingTools(content), [content]);
  return (
    <details
      className={"thinking sidechat-thinking" + (live ? " live" : "")}
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary aria-label={live ? t.liveActivity : t.thinking}>
        <span className="thinking-summary-main">
          {live && <i className="live-dot" aria-hidden="true" />}
          {(summary.hasThought || summary.toolCount === 0) && (
            <span className="thinking-badge" title={t.chainOfThought}>
              <Brain size={11} />
            </span>
          )}
          {summary.toolCount > 0 && (
            <span
              className="thinking-badge"
              title={`${t.toolActivity} · ${summary.toolCount}`}
            >
              <Terminal size={11} />
              <span>{summary.toolCount}</span>
            </span>
          )}
        </span>
      </summary>
      {open && <pre className="sidechat-thinking-pre">{content}</pre>}
    </details>
  );
});

const SidechatMessageItem = memo(function SidechatMessageItem({
  message,
  workspacePath,
  onInsertToMain,
}: {
  message: Message;
  workspacePath?: string;
  onInsertToMain?: (text: string) => void;
}) {
  const t = useTranslations();
  const provider =
    typeof message.author === "object" ? message.author.agent : null;
  const isUser = message.author === "user";
  const isLiveSummary = message.role === "LiveSummary";
  const clock = (() => {
    const dt = new Date(message.created_at);
    if (Number.isNaN(dt.getTime())) return "";
    return `${String(dt.getHours()).padStart(2, "0")}:${String(dt.getMinutes()).padStart(2, "0")}`;
  })();

  return (
    <article
      className={
        "sidechat-msg " +
        (isUser ? "user" : (provider ?? "assistant")) +
        (isLiveSummary ? " live-summary" : "")
      }
    >
      <header className="sidechat-msg-head">
        {isLiveSummary ? (
          <span className="sidechat-live-pill">
            <Radio size={11} />
            <span>{t.sidechatLiveBadge}</span>
          </span>
        ) : provider ? (
          <span className="sidechat-avatar" title={names[provider]}>
            <ProviderMark provider={provider} />
          </span>
        ) : (
          <span className="sidechat-avatar user" title={t.you}>
            <User size={12} />
          </span>
        )}
        {!isLiveSummary && (
          <span className="sidechat-author">
            {provider ? names[provider] : t.you}
          </span>
        )}
        {isLiveSummary && clock && (
          <span className="sidechat-latency">{clock}</span>
        )}
        {!isLiveSummary && message.latency_ms !== null && (
          <span className="sidechat-latency">
            {formatDuration(message.latency_ms)}
          </span>
        )}
        {message.content.trim() && (
          <span className="sidechat-msg-actions">
            <CopyButton
              text={message.content}
              title={t.copyMessage}
              compact
            />
            {!isUser && onInsertToMain && (
              <button
                type="button"
                className="copy icon-only compact"
                title={t.sidechatSendToMain}
                aria-label={t.sidechatSendToMain}
                onClick={() => onInsertToMain(message.content)}
              >
                <ArrowLeftToLine size={12} />
              </button>
            )}
          </span>
        )}
      </header>
      {message.thinking && <SidechatThinking content={message.thinking} />}
      {message.content.trim() ? (
        <Markdown
          content={message.content}
          allowDelegation={false}
          workspacePath={workspacePath}
        />
      ) : (
        <p className="muted empty-reply">{t.emptyReply}</p>
      )}
    </article>
  );
});

export const SidechatPanel = memo(function SidechatPanel({
  sessionId,
  messages,
  stream,
  running,
  watchEnabled,
  watching,
  error,
  bootstrap,
  workspacePath,
  draftRequest,
  selectedProvider,
  onSelectProvider,
  onToggleWatch,
  onSend,
  onCancel,
  onClear,
  onInsertToMain,
}: {
  sessionId?: string;
  messages: Message[];
  stream?: SidechatStream | null;
  running: boolean;
  watchEnabled: boolean;
  watching: boolean;
  error: string;
  bootstrap: Bootstrap | null;
  workspacePath?: string;
  draftRequest?: { text: string; seq: number } | null;
  selectedProvider: Provider | null;
  onSelectProvider: (provider: Provider | null) => void;
  onToggleWatch: () => void;
  onSend: (
    content: string,
    provider: Provider | null,
    includeMainContext: boolean,
  ) => void;
  onCancel: () => void;
  onClear: () => void;
  onInsertToMain?: (text: string) => void;
}) {
  const t = useTranslations();
  const [draft, setDraft] = useState("");
  const [includeMainContext, setIncludeMainContext] = useState(true);
  const [now, setNow] = useState(Date.now);
  const listRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const followRef = useRef(true);
  const lastSeqRef = useRef(0);

  const enabledProviders = useMemo(() => {
    const providers = bootstrap?.config.providers;
    if (!providers) return providerOrder;
    return providerOrder.filter((p) => providers[p]?.enabled);
  }, [bootstrap?.config.providers]);

  const effectiveLead = useMemo(() => {
    const lead = bootstrap?.config.lead_provider;
    if (lead && enabledProviders.includes(lead)) return lead;
    return enabledProviders[0] ?? null;
  }, [bootstrap?.config.lead_provider, enabledProviders]);

  useEffect(() => {
    if (
      bootstrap &&
      selectedProvider &&
      !enabledProviders.includes(selectedProvider)
    ) {
      onSelectProvider(null);
    }
  }, [bootstrap, selectedProvider, enabledProviders, onSelectProvider]);

  useEffect(() => {
    if (!running) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(timer);
  }, [running]);

  useEffect(() => {
    if (!draftRequest || draftRequest.seq === lastSeqRef.current) return;
    lastSeqRef.current = draftRequest.seq;
    if (draftRequest.text.trim()) {
      const quoted = draftRequest.text
        .trim()
        .split(/\r?\n/)
        .map((line) => `> ${line}`)
        .join("\n");
      setDraft((prev) =>
        prev.trim() ? `${prev.trimEnd()}\n\n${quoted}\n\n` : `${quoted}\n\n`,
      );
    }
    window.requestAnimationFrame(() => {
      const el = inputRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(el.value.length, el.value.length);
      }
    });
  }, [draftRequest]);

  useEffect(() => {
    const el = listRef.current;
    if (!el || !followRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [messages.length, stream?.text, stream?.thinking, running, watching]);

  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(140, Math.max(36, el.scrollHeight))}px`;
  }, [draft]);

  function handleSubmit() {
    const text = draft.trim();
    if (!sessionId || !text || running) return;
    followRef.current = true;
    setDraft("");
    onSend(text, selectedProvider, includeMainContext);
  }

  if (!sessionId) {
    return (
      <div className="inspector-empty sidechat-empty">
        <span className="inspector-empty-icon" aria-hidden="true">
          <MessagesSquare size={22} />
        </span>
        <strong>{t.sidechatTab}</strong>
        <p>{t.sidechatNoSession}</p>
      </div>
    );
  }

  const activeProvider = selectedProvider ?? effectiveLead;

  return (
    <div className="sidechat-pane">
      <div className="sidechat-header">
        <div className="sidechat-header-meta">
          <button
            type="button"
            className={
              "sidechat-ctx-toggle" + (includeMainContext ? " active" : "")
            }
            aria-pressed={includeMainContext}
            title={
              includeMainContext
                ? t.sidechatContextOnHint
                : t.sidechatContextOffHint
            }
            onClick={() => setIncludeMainContext((v) => !v)}
          >
            <Link2 size={12} />
            <span>{t.sidechatContextOn}</span>
          </button>
          <button
            type="button"
            className={
              "sidechat-watch-toggle" +
              (watchEnabled ? " active" : "") +
              (watching ? " busy" : "")
            }
            aria-pressed={watchEnabled}
            title={
              watchEnabled
                ? t.sidechatLiveWatchOnHint
                : t.sidechatLiveWatchOffHint
            }
            onClick={onToggleWatch}
          >
            <Radio size={12} />
            <span>{t.sidechatLiveWatch}</span>
            {watchEnabled && (
              <i className="sidechat-watch-dot" aria-hidden="true" />
            )}
          </button>
        </div>
        <button
          type="button"
          className="icon-button sidechat-clear-btn"
          title={t.sidechatClear}
          aria-label={t.sidechatClear}
          disabled={running || messages.length === 0}
          onClick={onClear}
        >
          <Trash2 size={13} />
        </button>
      </div>

      <div
        ref={listRef}
        className="sidechat-messages"
        onScroll={(event) => {
          const { scrollTop, clientHeight, scrollHeight } = event.currentTarget;
          followRef.current = scrollHeight - clientHeight - scrollTop < 40;
        }}
      >
        {messages.length === 0 && !stream && !running && !watching ? (
          <div className="sidechat-welcome">
            <span className="inspector-empty-icon" aria-hidden="true">
              <MessagesSquare size={20} />
            </span>
            <strong>{t.sidechatEmptyTitle}</strong>
            <p>{t.sidechatEmptyHint}</p>
          </div>
        ) : (
          <>
            {messages.map((msg) => (
              <SidechatMessageItem
                key={msg.id}
                message={msg}
                workspacePath={workspacePath}
                onInsertToMain={onInsertToMain}
              />
            ))}
            {watching && !running && (
              <div className="sidechat-watching-pill" role="status">
                <Radio size={12} />
                <span>{t.sidechatWatchingStatus}</span>
              </div>
            )}
            {running && (
              <article
                className={
                  "sidechat-msg streaming " + (stream?.provider ?? activeProvider ?? "")
                }
              >
                <header className="sidechat-msg-head">
                  {(stream?.provider ?? activeProvider) && (
                    <span className="sidechat-avatar">
                      <ProviderMark
                        provider={(stream?.provider ?? activeProvider)!}
                      />
                    </span>
                  )}
                  <span className="sidechat-author">
                    {(stream?.provider ?? activeProvider)
                      ? names[(stream?.provider ?? activeProvider)!]
                      : t.sidechatTab}
                  </span>
                  <span className="mode sidechat-stream-badge">
                    <i />
                    <span>
                      {formatDuration(
                        Math.max(0, now - (stream?.startedMs ?? now)),
                      )}
                    </span>
                  </span>
                </header>
                {stream?.thinking && (
                  <SidechatThinking content={stream.thinking} live />
                )}
                {stream?.text ? (
                  <Markdown
                    content={stream.text}
                    allowDelegation={false}
                    workspacePath={workspacePath}
                  />
                ) : (
                  !stream?.thinking && (
                    <div
                      className="thinking-dots"
                      title={t.waitingFirstToken}
                      aria-label={t.waitingFirstToken}
                    >
                      <i />
                      <i />
                      <i />
                    </div>
                  )
                )}
              </article>
            )}
          </>
        )}
        {error && (
          <div className="error sidechat-error" role="alert">
            {error}
          </div>
        )}
      </div>

      <form
        className="sidechat-composer"
        onSubmit={(event) => {
          event.preventDefault();
          handleSubmit();
        }}
      >
        <textarea
          ref={inputRef}
          rows={1}
          value={draft}
          placeholder={t.sidechatPlaceholder}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (
              event.key === "Enter" &&
              !event.shiftKey &&
              !event.nativeEvent.isComposing
            ) {
              event.preventDefault();
              handleSubmit();
            }
          }}
        />
        <div className="sidechat-composer-bar">
          <div className="sidechat-providers" role="group" aria-label={t.providers}>
            {enabledProviders.map((provider) => {
              const isSelected = activeProvider === provider;
              return (
                <button
                  key={provider}
                  type="button"
                  className={
                    "sidechat-prov-btn" + (isSelected ? " active" : "")
                  }
                  title={names[provider]}
                  aria-label={names[provider]}
                  aria-pressed={isSelected}
                  onClick={() => onSelectProvider(provider)}
                >
                  <ProviderIcon provider={provider} size={13} />
                </button>
              );
            })}
          </div>
          {running ? (
            <button
              type="button"
              className="sidechat-send-btn stop"
              title={t.stop}
              aria-label={t.stop}
              onClick={onCancel}
            >
              <Square size={12} />
            </button>
          ) : (
            <button
              type="submit"
              className="primary sidechat-send-btn"
              disabled={!draft.trim()}
              title={t.send}
              aria-label={t.send}
            >
              <ArrowUp size={14} />
            </button>
          )}
        </div>
      </form>
    </div>
  );
});
