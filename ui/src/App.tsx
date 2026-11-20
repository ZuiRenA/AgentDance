import { formatDuration } from "./duration";
import { useContext, useEffect, useRef, useState } from "react";
import {
  Activity,
  ArrowUp,
  Square,
  Check,
  ChevronDown,
  Monitor,
  Moon,
  Sun,
  FolderOpen,
  File as FileIcon,
  Image as ImageIcon,
  Minimize2,
  Paperclip,
  Users,
  X,
  GitFork,
  PanelRight,
  MessageSquare,
  Plus,
  Pencil,
  RefreshCw,
  Settings2,
  Trash2,
  Workflow,
} from "lucide-react";
import { LanguageContext, resolveLanguage, useTranslations } from "./i18n";
import { addProject, projectForPath, shortPath } from "./projects";
import { api, desktop } from "./api";
import { Health, Inspector, Pipelines, Settings } from "./components";
import { names, ProviderMark } from "./ProviderMark";
import type { Progress } from "./components";
import { Markdown } from "./Markdown";
import { providerKinds } from "./types";
import type {
  AppConfig,
  ProviderModelCatalog,
  PendingAttachment,
  Bootstrap,
  Message,
  Provider,
  Session,
  ThemeMode,
  WorkflowEvent,
} from "./types";

type Stream = {
  provider: Provider;
  role: string | null;
  text: string;
  thinking: string;
  started: string;
  startedMs: number;
};
type Operation = {
  sessionId: string;
  presetId?: string;
  goal?: string;
  runId?: string;
};

const time = (value: string, language: string) =>
  new Date(value).toLocaleTimeString(language, {
    hour: "numeric",
    minute: "2-digit",
  });
const explain = (error: unknown) =>
  error instanceof Error ? error.message : String(error);

function LiveActivity({ content }: { content: string }) {
  const t = useTranslations();
  const trace = useRef<HTMLPreElement>(null);
  const follow = useRef(true);
  useEffect(() => {
    const panel = trace.current;
    if (panel && follow.current) panel.scrollTop = panel.scrollHeight;
  }, [content]);

  return (
    <details className="thinking live" open>
      <summary>{t.liveActivity}</summary>
      <pre
        ref={trace}
        onScroll={(event) => {
          const { scrollTop, clientHeight, scrollHeight } = event.currentTarget;
          follow.current = scrollHeight - clientHeight - scrollTop < 24;
        }}
      >
        {content}
      </pre>
    </details>
  );
}

function SessionRow({
  session,
  active,
  running,
  select,
  remove,
  rename,
}: {
  session: Session;
  active: boolean;
  running: boolean;
  select: () => void;
  remove: () => void;
  rename: (title: string) => void;
}) {
  const t = useTranslations();
  const [confirming, setConfirming] = useState(false);
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(session.title);
  const root = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const editOpen = useRef(false);
  useEffect(() => {
    if (!confirming) return;
    const outside = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setConfirming(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") setConfirming(false);
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", escape);
    };
  }, [confirming]);
  useEffect(() => {
    if (editing) {
      input.current?.focus();
      input.current?.select();
    }
  }, [editing]);
  function startRename() {
    setConfirming(false);
    setTitle(session.title);
    editOpen.current = true;
    setEditing(true);
  }
  function finishRename(save: boolean) {
    if (!editOpen.current) return;
    editOpen.current = false;
    setEditing(false);
    const next = title.trim();
    if (save && next && next !== session.title) rename(next);
  }
  return (
    <div ref={root} className={"session-row " + (active ? "active" : "")}>
      {editing ? (
        <input
          ref={input}
          className="session-title-input"
          aria-label={t.renameSession}
          value={title}
          onChange={(event) => setTitle(event.target.value)}
          onBlur={() => finishRename(true)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || event.keyCode === 229) return;
            if (event.key === "Enter" || event.key === "Escape") {
              event.preventDefault();
              finishRename(event.key === "Enter");
            }
          }}
        />
      ) : (
        <button
          className="session-select"
          aria-current={active ? "true" : undefined}
          onClick={select}
        >
          {running ? (
            <i
              className="session-running-dot"
              title={t.runningInBackground}
              aria-label={t.runningInBackground}
            />
          ) : (
            <MessageSquare size={15} />
          )}
          <span onDoubleClick={startRename}>{session.title}</span>
          {!confirming && <small>{session.messages.length}</small>}
        </button>
      )}
      {confirming ? (
        <div className="session-confirm">
          <button
            className="confirm-delete"
            disabled={running}
            onClick={remove}
          >
            {t.confirmDeleteAction}
          </button>
          <button
            className="icon-button"
            title={t.cancelDelete}
            aria-label={t.cancelDelete}
            onClick={() => setConfirming(false)}
          >
            <X size={14} />
          </button>
        </div>
      ) : (
        !editing && (
          <>
            <button
              className="icon-button session-rename"
              title={t.renameSession}
              aria-label={t.renameSession}
              onClick={startRename}
            >
              <Pencil size={14} />
            </button>
            <button
              className="icon-button delete"
              title={t.deleteSession}
              aria-label={t.deletePrefix + session.title}
              disabled={running}
              onClick={() => setConfirming(true)}
            >
              <Trash2 size={14} />
            </button>
          </>
        )
      )}
    </div>
  );
}

function AgentModelSwitcher({
  model,
  catalog,
  effort,
  onEffort,
  onRefresh,
  disabled,
  onSelect,
}: {
  model: string | null;
  catalog: ProviderModelCatalog;
  effort: string | null;
  onEffort: (effort: string | null) => Promise<void>;
  onRefresh: () => Promise<void>;
  disabled: boolean;
  onSelect: (model: string | null) => Promise<void>;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(false);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const [position, setPosition] = useState({ left: 12, bottom: 12 });
  const [custom, setCustom] = useState("");
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", close);
    return () => document.removeEventListener("pointerdown", close);
  }, [open]);
  const selectedOption = catalog.models.find(
    (option) => option.id === model || option.label === model,
  );
  const selectedId = selectedOption?.id ?? model;
  const selectedLabel = selectedOption?.label ?? model ?? t.defaultModel;
  const options = Array.from(
    new Set([...(selectedId ? [selectedId] : []), ...catalog.models.map((m) => m.id)]),
  );
  function select(value: string | null) {
    setOpen(false);
    setCustom("");
    trigger.current?.focus();
    void onSelect(value);
  }
  return (
    <div
      className="agent-model"
      ref={root}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          setOpen(false);
          trigger.current?.focus();
        }
      }}
    >
      <button
        ref={trigger}
        type="button"
        className="agent-model-trigger"
        disabled={disabled}
        title={`${t.selectModel}: ${selectedLabel}`}
        aria-label={`${t.selectModel}: ${selectedLabel}`}
        aria-expanded={open}
        onClick={() => {
          const rect = trigger.current?.getBoundingClientRect();
          if (rect)
            setPosition({
              left: Math.max(
                12,
                Math.min(window.innerWidth - 264, rect.right - 252),
              ),
              bottom: Math.max(12, window.innerHeight - rect.top + 5),
            });
          setOpen(!open);
        }}
      >
        <span>{catalog.models.find((m) => m.id === model || m.label === model)?.label ?? model ?? t.defaultModel}</span>
        {effort && <small className="agent-effort-tag">· {effort}</small>}
        <ChevronDown size={11} />
      </button>
      {open && (
        <div
          className="agent-model-popover"
          style={{
            position: "fixed",
            right: "auto",
            ...position,
            maxHeight: `calc(100vh - ${position.bottom + 12}px)`,
          }}
          role="group"
          aria-label={t.selectModel}
        >
          <div className="agent-model-heading">{t.reasoningEffort}</div>
          <div className="agent-effort-options">
            {[
              null,
              ...new Set([
                ...(catalog.models.find((m) => (m.id === model || m.label === model))?.efforts.length
                  ? catalog.models.find((m) => (m.id === model || m.label === model))!.efforts
                  : catalog.default_efforts),
                ...(effort ? [effort] : []),
              ]),
            ].map((level) => (
              <button
                type="button"
                key={level ?? "default"}
                disabled={disabled}
                aria-pressed={level === effort}
                onClick={() => void onEffort(level)}
              >
                {level ?? t.defaultEffort}
              </button>
            ))}
          </div>
          <div className="agent-model-heading">
            {t.model}
            <button
              type="button"
              className="icon-button"
              title={t.refreshModels}
              aria-label={t.refreshModels}
              disabled={refreshingModels}
              onClick={async () => {
                setRefreshingModels(true);
                try {
                  await onRefresh();
                } finally {
                  setRefreshingModels(false);
                }
              }}
            >
              <RefreshCw
                size={13}
                className={refreshingModels ? "spinning" : ""}
              />
            </button>
          </div>
          <div className="agent-model-options">
            {[null, ...options].map((value) => (
              <button
                type="button"
                key={value ?? "default"}
                aria-pressed={value === selectedId}
                onClick={() => select(catalog.models.find((m) => m.id === value || m.label === value)?.id ?? value)}
              >
                <span>{catalog.models.find((m) => m.id === value || m.label === value)?.label ?? value ?? t.defaultModel}</span>
                {value === selectedId && <Check size={13} />}
              </button>
            ))}
          </div>
          <form
            onSubmit={(event) => {
              event.preventDefault();
              if (custom.trim()) select(custom.trim());
            }}
          >
            <input
              autoFocus
              value={custom}
              onChange={(event) => setCustom(event.target.value)}
              placeholder={t.customModelPlaceholder}
              aria-label={t.customModelPlaceholder}
            />
            <button type="submit" disabled={!custom.trim() || disabled}>
              {t.applyModel}
            </button>
          </form>
        </div>
      )}
    </div>
  );
}

function readAttachment(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

function AttachmentChip({
  attachment,
  onRemove,
}: {
  attachment: PendingAttachment;
  onRemove?: () => void;
}) {
  const t = useTranslations();
  const [previewFailed, setPreviewFailed] = useState(false);
  return (
    <span className="attachment-chip" title={attachment.path}>
      {attachment.preview_url && !previewFailed ? (
        <img
          src={attachment.preview_url}
          alt=""
          onError={() => setPreviewFailed(true)}
        />
      ) : attachment.is_image ? (
        <ImageIcon size={15} />
      ) : (
        <FileIcon size={15} />
      )}
      <span>{attachment.name}</span>
      {onRemove && (
        <button
          type="button"
          aria-label={t.removeAttachment + " · " + attachment.name}
          onClick={onRemove}
        >
          <X size={13} />
        </button>
      )}
    </span>
  );
}

function MessageCard({ message }: { message: Message }) {
  const t = useTranslations();
  const language = useContext(LanguageContext);
  const provider =
    typeof message.author === "object" ? message.author.agent : null;
  return (
    <article
      className={
        "message " +
        (provider ?? message.author) +
        (message.delegated_by ? " delegated" : "")
      }
    >
      <header>
        {provider ? (
          <ProviderMark provider={provider} />
        ) : (
          <span className="provider-mark">
            {message.author === "user" ? "Y" : <Workflow size={15} />}
          </span>
        )}
        <strong>
          {provider
            ? names[provider]
            : message.author === "user"
              ? t.you
              : t.pipeline}
        </strong>
        {message.role && (
          <span className="role-badge">
            {message.delegated_by
              ? (language === "zh" ? "↳ 由 " : "↳ Delegated by ") +
                names[message.delegated_by] +
                " · "
              : ""}
            {message.role === "Lead" && language === "zh"
              ? "主控"
              : message.role}
          </span>
        )}
        <time dateTime={message.created_at}>
          {time(message.created_at, language)}
        </time>
        {message.latency_ms !== null && (
          <span className="latency">{formatDuration(message.latency_ms)}</span>
        )}
      </header>
      {message.thinking && (
        <details className="thinking" open={!message.content.trim()}>
          <summary>{t.thinking}</summary>
          <pre>{message.thinking}</pre>
        </details>
      )}
      {message.content.trim() ? (
        <Markdown content={message.content} />
      ) : (
        <p className="muted empty-reply">{t.emptyReply}</p>
      )}
      {!!message.attachments?.length && (
        <div className="attachment-list">
          {message.attachments.map((attachment) => (
            <AttachmentChip key={attachment.id} attachment={attachment} />
          ))}
        </div>
      )}
    </article>
  );
}

export function App() {
  const [bootstrap, setBootstrap] = useState<Bootstrap | null>(null);
  const config = bootstrap?.config;
  const theme = config?.theme ?? "system";
  const languageMode = config?.language ?? "system";
  const [systemLanguage, setSystemLanguage] = useState(() =>
    resolveLanguage("system"),
  );
  const language = languageMode === "system" ? systemLanguage : languageMode;

  useEffect(() => {
    const query = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const resolved =
        theme === "system" ? (query.matches ? "dark" : "light") : theme;
      document.documentElement.dataset.theme = resolved;
      document.documentElement.style.colorScheme = resolved;
    };
    apply();
    if (theme === "system") {
      query.addEventListener("change", apply);
      return () => query.removeEventListener("change", apply);
    }
  }, [theme]);

  useEffect(() => {
    const apply = () => setSystemLanguage(resolveLanguage("system"));
    window.addEventListener("languagechange", apply);
    return () => window.removeEventListener("languagechange", apply);
  }, []);

  useEffect(() => {
    document.documentElement.lang = language === "zh" ? "zh-CN" : "en";
  }, [language]);

  return (
    <LanguageContext.Provider value={language}>
      <Studio bootstrap={bootstrap} setBootstrap={setBootstrap} />
    </LanguageContext.Provider>
  );
}

function Studio({
  bootstrap,
  setBootstrap,
}: {
  bootstrap: Bootstrap | null;
  setBootstrap: React.Dispatch<React.SetStateAction<Bootstrap | null>>;
}) {
  const t = useTranslations();
  const language = useContext(LanguageContext);
  const [sessions, setSessions] = useState<Session[]>([]);
  const [activeId, setActiveId] = useState("");
  const [view, setView] = useState<"board" | "pipelines">("board");
  const [inspector, setInspector] = useState(true);
  const [settings, setSettings] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [runningSessions, setRunningSessions] = useState<
    Record<string, Operation>
  >({});
  const runningRef = useRef<Record<string, Operation>>({});
  const [error, setError] = useState("");
  const [streams, setStreams] = useState<Record<string, Stream[]>>({});
  const [progress, setProgress] = useState<Record<string, Progress>>({});
  const [draftsBySession, setDraftsBySession] = useState<
    Record<string, string>
  >({});
  const draft = draftsBySession[activeId] ?? "";
  const setDraft = (value: string) =>
    setDraftsBySession((current) => ({ ...current, [activeId]: value }));
  const [attachmentsBySession, setAttachmentsBySession] = useState<
    Record<string, PendingAttachment[]>
  >({});
  const [attachmentBusy, setAttachmentBusy] = useState(false);
  const attachmentJob = useRef(false);
  const [caret, setCaret] = useState<number | null>(null);
  const [mentionIndex, setMentionIndex] = useState(0);
  const [dismissedMention, setDismissedMention] = useState(false);
  const [goal, setGoal] = useState("");
  const [presetId, setPresetId] = useState("");

  const timeline = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const composer = useRef<HTMLTextAreaElement>(null);

  const config = bootstrap?.config;
  const [projectOpen, setProjectOpen] = useState(false);
  const [renamingProject, setRenamingProject] = useState<string | null>(null);
  const [projectName, setProjectName] = useState("");
  const [syncingProjects, setSyncingProjects] = useState(false);
  const projectSwitcher = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!projectOpen) return;
    function dismiss(event: PointerEvent) {
      if (
        event.target instanceof Node &&
        !projectSwitcher.current?.contains(event.target)
      )
        setProjectOpen(false);
    }
    function escape(event: KeyboardEvent) {
      if (event.key === "Escape") {
        setProjectOpen(false);
        projectSwitcher.current?.querySelector("button")?.focus();
      }
    }
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", escape);
    };
  }, [projectOpen]);
  const project = config?.workspaces.find(
    (item) => item.id === config.active_workspace_id,
  );
  const visibleSessions = project
    ? sessions.filter((session) => session.workspace_path === project.path)
    : sessions;
  const active = visibleSessions.find((session) => session.id === activeId);
  const activeRunning = Boolean(activeId && runningSessions[activeId]);
  const runningCount = Object.keys(runningSessions).length;
  const runningByProject: Record<string, number> = {};
  for (const session of sessions) {
    if (runningSessions[session.id])
      runningByProject[session.workspace_path] =
        (runningByProject[session.workspace_path] ?? 0) + 1;
  }
  const activeStreams = streams[activeId];
  const activeProgress = progress[activeId];
  const [now, setNow] = useState(Date.now);
  const ticking = Boolean(
    activeStreams?.length || activeProgress?.status === "running",
  );
  useEffect(() => {
    if (!ticking) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 100);
    return () => clearInterval(timer);
  }, [ticking]);
  const preset =
    bootstrap?.presets.find((item) => item.id === presetId) ??
    bootstrap?.presets[0];

  function putSession(session: Session) {
    setSessions((current) => {
      const previous = current.find((item) => item.id === session.id);
      if (previous && previous.updated_at > session.updated_at) return current;
      const merged = previous
        ? {
            ...session,
            messages: [
              ...session.messages,
              ...previous.messages.filter(
                (message) =>
                  !session.messages.some((item) => item.id === message.id),
              ),
            ],
            artifacts: [
              ...session.artifacts,
              ...previous.artifacts.filter(
                (artifact) =>
                  !session.artifacts.some((item) => item.id === artifact.id),
              ),
            ],
          }
        : session;
      return [merged, ...current.filter((item) => item.id !== session.id)].sort(
        (a, b) => b.updated_at.localeCompare(a.updated_at),
      );
    });
  }

  useEffect(() => {
    let disposed = false;
    let unsubscribe: (() => void) | undefined;

    function onEvent(event: WorkflowEvent) {
      if (disposed) return;
      if ("session_id" in event) {
        const sessionId = event.session_id;
        if (event.type === "session_updated") {
          setSessions((current) =>
            current.map((session) =>
              session.id === sessionId
                ? { ...session, title: event.title }
                : session,
            ),
          );
          return;
        }
        if (event.type === "message_added" || event.type === "artifact_added") {
          setSessions((current) =>
            current.map((session) => {
              if (session.id !== sessionId) return session;
              if (event.type === "message_added") {
                return session.messages.some(
                  (item) => item.id === event.message.id,
                )
                  ? session
                  : {
                      ...session,
                      messages: [...session.messages, event.message],
                    };
              }
              return session.artifacts.some(
                (item) => item.id === event.artifact.id,
              )
                ? session
                : {
                    ...session,
                    artifacts: [...session.artifacts, event.artifact],
                  };
            }),
          );
          return;
        }
        if (!runningRef.current[sessionId]) return;
        setStreams((current) => {
          const items = current[sessionId] ?? [];
          if (event.type === "agent_started") {
            return {
              ...current,
              [sessionId]: [
                ...items.filter((item) => item.provider !== event.provider),
                {
                  provider: event.provider,
                  role: event.role,
                  text: "",
                  thinking: "",
                  started: new Date().toISOString(),
                  startedMs: Date.now(),
                },
              ],
            };
          }
          return {
            ...current,
            [sessionId]:
              event.type === "agent_finished"
                ? items.filter((item) => item.provider !== event.provider)
                : items.map((item) =>
                    item.provider === event.provider
                      ? event.type === "agent_thinking"
                        ? { ...item, thinking: item.thinking + event.chunk }
                        : event.type === "agent_stream_reset"
                          ? { ...item, text: "" }
                          : { ...item, text: item.text + event.chunk }
                      : item,
                  ),
          };
        });
        return;
      }

      const operations = Object.values(runningRef.current);
      const running =
        event.type === "pipeline_started"
          ? operations.find(
              (op) =>
                !op.runId &&
                op.presetId === event.preset_id &&
                op.goal === event.goal,
            )
          : operations.find((op) => op.runId === event.run_id);
      if (!running?.presetId) return;
      if (event.type === "pipeline_started") running.runId = event.run_id;
      setProgress((current) => {
        const previous = current[running.sessionId];
        if (!previous || previous.status !== "running") return current;
        let updated = previous;
        if (event.type === "pipeline_started")
          updated = { ...previous, runId: event.run_id };
        if (event.type === "stage_started")
          updated = {
            ...previous,
            stageId: event.stage_id,
            stageStartedMs: Date.now(),
          };
        if (event.type === "step_completed")
          updated = {
            ...previous,
            output: { ...previous.output, [event.step_id]: event },
          };
        if (event.type === "pipeline_completed")
          updated = { ...previous, status: "completed" };
        if (event.type === "pipeline_failed")
          updated = { ...previous, status: "failed", error: event.error };
        return { ...current, [running.sessionId]: updated };
      });
    }

    async function load() {
      if (!desktop) return;
      try {
        const stop = await api.onEvent(onEvent);
        if (disposed) {
          stop();
          return;
        }
        unsubscribe = stop;
        const state = await api.bootstrap();
        if (disposed) return;
        setBootstrap(state);
        setSessions(state.sessions);
        const project = state.config.workspaces.find(
          (item) => item.id === state.config.active_workspace_id,
        );
        setActiveId(
          state.sessions.find(
            (session) => !project || session.workspace_path === project.path,
          )?.id ?? "",
        );
        setPresetId(state.presets[0]?.id ?? "");
        void api
          .refreshProviderModels()
          .then((provider_models) => {
            if (!disposed) {
              setBootstrap((current) =>
                current ? { ...current, provider_models } : current,
              );
            }
          })
          .catch(() => {});
      } catch (error) {
        if (!disposed) setError(explain(error));
      }
    }

    void load();
    return () => {
      disposed = true;
      unsubscribe?.();
    };
  }, [setBootstrap]);

  useEffect(() => {
    if (timeline.current && follow.current)
      timeline.current.scrollTo({
        top: timeline.current.scrollHeight,
        behavior: "smooth",
      });
  }, [activeId, active?.messages, activeStreams, view]);

  async function refresh() {
    if (refreshing) return;
    setRefreshing(true);
    try {
      const providers = await api.checkProviders();
      setBootstrap((current) =>
        current ? { ...current, providers } : current,
      );
    } catch (error) {
      setError(explain(error));
    } finally {
      setRefreshing(false);
    }
  }

  async function change(action: () => Promise<void>) {
    setError("");
    try {
      await action();
    } catch (error) {
      setError(explain(error));
    }
  }

  async function runSession(op: Operation, action: () => Promise<void>) {
    if (runningRef.current[op.sessionId]) return;
    runningRef.current = { ...runningRef.current, [op.sessionId]: op };
    setRunningSessions(runningRef.current);
    try {
      await change(action);
    } finally {
      const next = { ...runningRef.current };
      delete next[op.sessionId];
      runningRef.current = next;
      setRunningSessions(next);
    }
  }

  function cancelActiveRun() {
    if (activeId && runningRef.current[activeId])
      void api
        .cancelSessionRun(activeId)
        .catch((error) => setError(explain(error)));
  }

  function selectSession(id: string) {
    if (id === activeId) return;
    follow.current = true;
    setActiveId(id);
    setCaret(null);
    setDismissedMention(true);
    setGoal("");
    setError("");
    if (progress[id]) setPresetId(progress[id].presetId);
    // Running sessions already receive live events; a snapshot can lag behind them.
    if (id && !runningRef.current[id])
      void api
        .getSession(id)
        .then((session) => {
          if (!runningRef.current[id]) putSession(session);
        })
        .catch((error) => setError(explain(error)));
  }

  function createSession(initialDraft = "") {
    if (!bootstrap) return;
    void change(async () => {
      const titles = new Set(sessions.map((session) => session.title));
      let number = 1;
      while (titles.has(t.sessionName + " " + number)) number++;
      const session = await api.createSession(
        t.sessionName + " " + number,
        project?.path ?? bootstrap.config.default_workspace,
      );
      putSession(session);
      selectSession(session.id);
      setDraftsBySession((current) => ({
        ...current,
        [session.id]: initialDraft,
      }));
      setView("board");
      if (initialDraft) requestAnimationFrame(() => composer.current?.focus());
    });
  }

  function deleteSession(session: Session) {
    if (runningRef.current[session.id]) return;
    void change(async () => {
      await api.deleteSession(session.id);
      setDraftsBySession((current) => {
        const next = { ...current };
        delete next[session.id];
        return next;
      });
      setAttachmentsBySession((current) => {
        const next = { ...current };
        delete next[session.id];
        return next;
      });
      setSessions((current) =>
        current.filter((item) => item.id !== session.id),
      );
      if (activeId === session.id) {
        const index = visibleSessions.findIndex(
          (item) => item.id === session.id,
        );
        selectSession(
          visibleSessions[index + 1]?.id ??
            visibleSessions[index - 1]?.id ??
            "",
        );
      }
    });
  }

  const pendingAttachments = attachmentsBySession[active?.id ?? ""] ?? [];

  function addAttachments(sessionId: string, files: PendingAttachment[]) {
    if (!files.length) return;
    setAttachmentsBySession((current) => ({
      ...current,
      [sessionId]: [...(current[sessionId] ?? []), ...files],
    }));
  }

  async function importAttachments(action: () => Promise<void>) {
    if (attachmentJob.current) return;
    attachmentJob.current = true;
    setAttachmentBusy(true);
    setError("");
    try {
      await action();
    } catch (error) {
      setError(explain(error));
    } finally {
      attachmentJob.current = false;
      setAttachmentBusy(false);
    }
  }

  function attachFiles(files: File[]) {
    if (!active || !files.length) return;
    const sessionId = active.id;
    void importAttachments(async () => {
      const results = await Promise.allSettled(
        files.map(async (file) => {
          const mime = file.type;
          const extension = mime.split("/")[1]?.split(/[+;]/)[0];
          const name =
            file.name || (extension ? `attachment.${extension}` : "attachment");
          const dataUrl = await readAttachment(file);
          const dataBase64 = dataUrl.slice(dataUrl.indexOf(",") + 1);
          const saved = await api.saveAttachment(
            sessionId,
            name,
            dataBase64,
            mime,
          );
          return {
            ...saved,
            preview_url:
              saved.is_image && file.size <= 2 * 1024 * 1024
                ? `data:${saved.mime_type};base64,${dataBase64}`
                : undefined,
          };
        }),
      );
      addAttachments(
        sessionId,
        results.flatMap((result) =>
          result.status === "fulfilled" ? [result.value] : [],
        ),
      );
      const failures = results.flatMap((result) =>
        result.status === "rejected" ? [explain(result.reason)] : [],
      );
      if (failures.length) throw new Error(failures.join("\n"));
    });
  }

  function pickAttachments() {
    if (!active) return;
    const sessionId = active.id;
    void importAttachments(async () => {
      addAttachments(sessionId, await api.pickAttachmentFiles(t.attachFiles));
    });
  }

  function send() {
    const content = draft.trim();
    if (
      !active ||
      (!content && !pendingAttachments.length) ||
      runningRef.current[active.id] ||
      attachmentJob.current
    )
      return;
    const sessionId = active.id;
    follow.current = true;
    setDraft("");
    setCaret(null);
    setAttachmentsBySession((current) => ({ ...current, [sessionId]: [] }));
    void runSession({ sessionId }, async () => {
      try {
        putSession(
          await api.postBoardMessage(
            sessionId,
            content,
            pendingAttachments.map(
              ({ preview_url: _preview, ...attachment }) => attachment,
            ),
          ),
        );
      } catch (error) {
        const session = await api.getSession(sessionId).catch(() => undefined);
        if (session) {
          putSession(session);
          const posted = session.messages.some((message) =>
            message.attachments?.some((file) =>
              pendingAttachments.some(
                (attachment) => attachment.id === file.id,
              ),
            ),
          );
          if (!posted) addAttachments(sessionId, pendingAttachments);
        }
        throw error;
      } finally {
        setStreams((current) => ({ ...current, [sessionId]: [] }));
      }
    });
  }

  function runPipeline() {
    if (!active || !preset || !goal.trim() || runningRef.current[active.id])
      return;
    const session = active;
    const presetId = preset.id;
    const runGoal = goal.trim();
    void runSession(
      { sessionId: session.id, presetId, goal: runGoal },
      async () => {
        setProgress((current) => ({
          ...current,
          [session.id]: {
            presetId,
            status: "running",
            startedMs: Date.now(),
            stageStartedMs: Date.now(),
            output: {},
          },
        }));
        try {
          const run = await api.runPipeline(
            presetId,
            runGoal,
            session.id,
            session.workspace_path,
          );
          setProgress((current) => ({
            ...current,
            [session.id]: {
              presetId,
              runId: run.id,
              status: "completed",
              output: Object.fromEntries(
                run.steps.map((step) => [step.step_id, step]),
              ),
            },
          }));
        } catch (error) {
          setProgress((current) => ({
            ...current,
            [session.id]: {
              ...current[session.id],
              status: "failed",
              error: explain(error),
            },
          }));
          return;
        } finally {
          setStreams((current) => ({ ...current, [session.id]: [] }));
        }
        putSession(await api.getSession(session.id));
      },
    );
  }

  function compactActiveSession() {
    if (!active || activeRunning) return;
    const session = active;
    void runSession({ sessionId: session.id }, async () => {
      const updated = await api.compactSession(session.id);
      putSession(updated);
    });
  }

  async function persistConfig(config: AppConfig, selected = active) {
    const updated = await api.updateConfig(config);
    setBootstrap((current) =>
      current ? { ...current, config: updated } : current,
    );
    const nextProject = updated.workspaces.find(
      (item) => item.id === updated.active_workspace_id,
    );
    if (nextProject && selected?.workspace_path !== nextProject.path) {
      selectSession(
        sessions.find((session) => session.workspace_path === nextProject.path)
          ?.id ?? "",
      );
    }
  }

  async function saveConfig(config: AppConfig) {
    await persistConfig(config);
    setSettings(false);
    await refresh();
  }

  function cycleTheme() {
    if (!config) return;
    const modes: ThemeMode[] = ["system", "light", "dark"];
    const theme = modes[(modes.indexOf(config.theme) + 1) % modes.length];
    void change(() => persistConfig({ ...config, theme }));
  }

  function browseProject() {
    if (!config) return;
    void change(async () => {
      const path = await api.pickWorkspaceDirectory(
        project?.path ?? config.default_workspace,
        t.pickFolder,
      );
      if (path) {
        await persistConfig(addProject(config, path, true));
        const updated = await api.syncExternalProjects(false);
        setBootstrap((current) =>
          current ? { ...current, config: updated } : current,
        );
      }
    });
  }

  function browseSessionWorkspace(session: Session) {
    if (!config) return;
    void change(async () => {
      const path = await api.pickWorkspaceDirectory(
        session.workspace_path,
        t.pickFolder,
      );
      if (!path || path === session.workspace_path) return;
      const updated = await api.updateWorkspace(session.id, path);
      putSession(updated);
      if (project && project.path !== updated.workspace_path) {
        await persistConfig(
          {
            ...config,
            active_workspace_id:
              projectForPath(config, updated.workspace_path)?.id ?? null,
          },
          updated,
        );
      }
    });
  }

  function mention(tag: string, replaceToken = false) {
    const field = composer.current;
    if (!field) return;
    const start =
      replaceToken && mentionToken
        ? field.selectionStart - mentionToken[1].length - 1
        : field.selectionStart;
    const end = replaceToken
      ? field.selectionEnd +
        (draft.slice(field.selectionEnd).match(/^[a-z]+/i)?.[0].length ?? 0)
      : field.selectionEnd;
    const prefix = start && !/\s/.test(draft[start - 1]) ? " " : "";
    const insert = prefix + "@" + tag + " ";
    setDraft(draft.slice(0, start) + insert + draft.slice(end));
    setCaret(null);
    requestAnimationFrame(() => {
      field.focus();
      field.setSelectionRange(start + insert.length, start + insert.length);
    });
  }

  if (!desktop) {
    return (
      <main className="desktop-notice">
        <span className="empty-mark">
          <GitFork size={24} />
        </span>
        <h1>AgentDance</h1>
        <p>
          {language === "zh"
            ? "请在桌面应用中打开 AgentDance，以使用本机 CLI。"
            : "Open the AgentDance desktop app to connect to your local CLIs."}
        </p>
      </main>
    );
  }

  const theme = config?.theme ?? "system";
  const ThemeIcon =
    theme === "system" ? Monitor : theme === "light" ? Sun : Moon;
  const enabledProviders = providerKinds.filter(
    (p) => bootstrap?.config.providers[p]?.enabled === true,
  );
  const mentionToken =
    caret === null || dismissedMention
      ? null
      : draft.slice(0, caret).match(/(?:^|\s)@([a-z]*)$/i);
  const mentionCandidates =
    mentionToken && active
      ? [
          ...enabledProviders,
          ...(enabledProviders.length >= 2 ? ["all" as const] : []),
        ]
          .map((tag) => ({
            tag,
            label:
              tag === "all"
                ? t.allAgents
                : tag === "gemini" &&
                    config?.providers.gemini?.binary.split(/[\\/]/).pop() ===
                      "agy"
                  ? "Antigravity"
                  : names[tag],
          }))
          .filter(({ tag, label }) => {
            const query = mentionToken[1].toLowerCase();
            return tag.includes(query) || label.toLowerCase().includes(query);
          })
      : [];
  const highlightedMention = mentionCandidates.length
    ? mentionIndex % mentionCandidates.length
    : 0;
  const effectiveLead =
    enabledProviders.find((p) => p === bootstrap?.config.lead_provider) ??
    enabledProviders[0];
  const quickPrompts =
    language === "zh"
      ? [
          "@all 审查工作区架构",
          "@gemini 制定计划，@codex 实现",
          "@claude 排查潜在问题",
        ]
      : [
          "@all Review this workspace architecture",
          "@gemini Design a plan, @codex implement",
          "@claude Audit potential bugs",
        ];

  return (
    <div
      className="app"
      data-antigravity={bootstrap?.config.providers.gemini?.binary === "agy"}
    >
      <header className="titlebar" data-tauri-drag-region>
        <span className="brand" data-tauri-drag-region>
          <GitFork size={16} /> AgentDance
        </span>
        <nav className="segmented" aria-label={t.workspaceView}>
          <button
            aria-pressed={view === "board"}
            onClick={() => setView("board")}
          >
            <MessageSquare size={15} /> {t.boardTab}
          </button>
          <button
            aria-pressed={view === "pipelines"}
            onClick={() => setView("pipelines")}
          >
            <Workflow size={16} /> {t.pipelinesTab}
          </button>
        </nav>
        <div className="titlebar-actions">
          <button
            className="icon-button"
            title={t.theme + " · " + t[theme]}
            aria-label={t.theme + " · " + t[theme]}
            disabled={!config || settings}
            onClick={cycleTheme}
          >
            <ThemeIcon size={16} />
          </button>
          <button
            className="language-pill"
            title={t.language}
            aria-label={t.language}
            disabled={!config || settings}
            onClick={() => {
              if (config)
                void change(() =>
                  persistConfig({
                    ...config,
                    language: language === "zh" ? "en" : "zh",
                  }),
                );
            }}
          >
            {language === "zh" ? "中" : "EN"}
          </button>
          <button
            className="icon-button inspector-toggle"
            aria-label={t.toggleInspector}
            title={t.toggleInspector}
            aria-pressed={inspector}
            onClick={() => setInspector(!inspector)}
          >
            <PanelRight size={18} />
          </button>
        </div>
      </header>
      <div className={"studio " + (inspector ? "with-inspector" : "")}>
        <aside className="sidebar" aria-label={t.sidebar}>
          {config && (
            <div className="project-switcher" ref={projectSwitcher}>
              <button
                className="project-trigger"
                type="button"
                aria-expanded={projectOpen}
                onClick={() => setProjectOpen(!projectOpen)}
              >
                <FolderOpen size={17} />
                <span>
                  <strong>{project?.name ?? t.allProjects}</strong>
                  {project && (
                    <small title={project.path}>
                      {shortPath(project.path)}
                    </small>
                  )}
                </span>
                {runningCount > 0 && (
                  <span
                    className="project-running-badge"
                    title={t.runningInBackground}
                  >
                    {runningCount}
                  </span>
                )}
                <ChevronDown size={14} />
              </button>
              {projectOpen && (
                <div className="project-popover" aria-label={t.projects}>
                  {[null, ...config.workspaces].map((item) => (
                    <div className="project-option" key={item?.id ?? "all"}>
                      {item && renamingProject === item.id ? (
                        <input
                          className="project-rename-input"
                          aria-label={t.renameProject}
                          autoFocus
                          value={projectName}
                          onClick={(event) => event.stopPropagation()}
                          onChange={(event) =>
                            setProjectName(event.target.value)
                          }
                          onKeyDown={(event) => {
                            event.stopPropagation();
                            if (event.key === "Escape")
                              setRenamingProject(null);
                            if (event.key === "Enter" && projectName.trim()) {
                              event.preventDefault();
                              void change(async () => {
                                await persistConfig({
                                  ...config,
                                  workspaces: config.workspaces.map(
                                    (workspace) =>
                                      workspace.id === item.id
                                        ? {
                                            ...workspace,
                                            name: projectName.trim(),
                                          }
                                        : workspace,
                                  ),
                                });
                                setRenamingProject(null);
                              });
                            }
                          }}
                        />
                      ) : (
                        <button
                          type="button"
                          aria-current={
                            (project?.id ?? null) === (item?.id ?? null)
                              ? "true"
                              : undefined
                          }
                          onClick={() => {
                            setProjectOpen(false);
                            setRenamingProject(null);
                            void change(() =>
                              persistConfig({
                                ...config,
                                active_workspace_id: item?.id ?? null,
                              }),
                            );
                          }}
                        >
                          <span>
                            {item?.name ?? t.allProjects}
                            {item && <small>{shortPath(item.path)}</small>}
                          </span>
                          {(project?.id ?? null) === (item?.id ?? null) && (
                            <Check size={15} />
                          )}
                        </button>
                      )}
                      {(item ? runningByProject[item.path] : runningCount) >
                        0 && (
                        <span
                          className="project-running-badge"
                          title={t.runningInBackground}
                        >
                          {item ? runningByProject[item.path] : runningCount}
                        </span>
                      )}
                      {item?.agy_project_id && (
                        <span className="project-link-pill" title={t.agyLinked}>
                          AGY
                        </span>
                      )}
                      {item?.codex_project_id && (
                        <span
                          className="project-link-pill"
                          title={t.codexLinked}
                        >
                          Codex
                        </span>
                      )}
                      {item && (
                        <button
                          className="project-rename-button"
                          type="button"
                          title={t.renameProject}
                          aria-label={t.renameProject}
                          onClick={(event) => {
                            event.stopPropagation();
                            setRenamingProject(item.id);
                            setProjectName(item.name);
                          }}
                        >
                          <Pencil size={13} />
                        </button>
                      )}
                    </div>
                  ))}
                  <div className="project-popover-footer">
                    <button
                      type="button"
                      onClick={() => {
                        setProjectOpen(false);
                        browseProject();
                      }}
                    >
                      <Plus size={15} /> {t.addProject}
                    </button>
                    <button
                      type="button"
                      disabled={syncingProjects}
                      onClick={() =>
                        void change(async () => {
                          setSyncingProjects(true);
                          try {
                            const updated =
                              await api.syncExternalProjects(true);
                            setBootstrap((current) =>
                              current
                                ? { ...current, config: updated }
                                : current,
                            );
                          } finally {
                            setSyncingProjects(false);
                          }
                        })
                      }
                    >
                      <RefreshCw size={15} />{" "}
                      {syncingProjects ? t.syncingProjects : t.syncProjects}
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}
          <button
            className="new-session"
            disabled={!bootstrap}
            onClick={() => createSession()}
          >
            <Plus size={17} /> {t.newSession}
          </button>
          <div className="sidebar-section session-section">
            <h2>
              {t.sessions}{" "}
              <span className="session-count">{visibleSessions.length}</span>
            </h2>
            {visibleSessions.length ? (
              visibleSessions.map((session) => (
                <SessionRow
                  key={session.id}
                  session={session}
                  active={activeId === session.id}
                  running={Boolean(runningSessions[session.id])}
                  select={() => selectSession(session.id)}
                  remove={() => deleteSession(session)}
                  rename={(title) =>
                    void change(async () => {
                      const updated = await api.renameSession(
                        session.id,
                        title,
                      );
                      setSessions((current) =>
                        current.map((item) =>
                          item.id === session.id
                            ? {
                                ...item,
                                title: updated.title,
                                updated_at: updated.updated_at,
                              }
                            : item,
                        ),
                      );
                    })
                  }
                />
              ))
            ) : (
              <p className="muted">
                {bootstrap
                  ? t.noSessions
                  : error
                    ? t.sessionsUnavailable
                    : t.loadingSessions}
              </p>
            )}
          </div>
          <div className="sidebar-section providers">
            <div className="section-heading">
              <h2>{t.providers}</h2>
            </div>
            {bootstrap?.providers
              .filter((p) => enabledProviders.includes(p.provider))
              .map((provider) => (
                <div className="provider-row" key={provider.provider}>
                  <ProviderMark provider={provider.provider} />
                  <span>
                    {provider.provider === "gemini" && provider.binary === "agy"
                      ? "Antigravity"
                      : names[provider.provider]}
                  </span>
                  <Health health={provider} />
                  <AgentModelSwitcher
                    disabled={false}
                    model={
                      bootstrap.config.providers[provider.provider]?.model ??
                      null
                    }
                    catalog={
                      bootstrap.provider_models[provider.provider] ?? {
                        models: [],
                        default_efforts: [],
                      }
                    }
                    effort={
                      bootstrap.config.providers[provider.provider]
                        ?.reasoning_effort ?? null
                    }
                    onRefresh={() =>
                      change(async () => {
                        const catalogs = await api.refreshProviderModels();
                        setBootstrap((current) =>
                          current
                            ? { ...current, provider_models: catalogs }
                            : current,
                        );
                      })
                    }
                    onEffort={(reasoning_effort) =>
                      change(async () => {
                        const config = bootstrap.config;
                        const current = config.providers[provider.provider];
                        if (current)
                          await persistConfig({
                            ...config,
                            providers: {
                              ...config.providers,
                              [provider.provider]: {
                                ...current,
                                reasoning_effort,
                              },
                            },
                          });
                      })
                    }
                    onSelect={(model) =>
                      change(async () => {
                        const config = bootstrap.config;
                        const current = config.providers[provider.provider];
                        if (current)
                          await persistConfig({
                            ...config,
                            providers: {
                              ...config.providers,
                              [provider.provider]: { ...current, model },
                            },
                          });
                      })
                    }
                  />
                </div>
              ))}
          </div>
          <footer className="sidebar-footer">
            <button
              className={"icon-button " + (refreshing ? "spinning" : "")}
              title={t.refresh}
              aria-label={t.refresh}
              disabled={!bootstrap || refreshing}
              onClick={() => void refresh()}
            >
              <RefreshCw size={14} />
            </button>
            <button
              className="settings-button"
              disabled={!bootstrap || refreshing}
              onClick={() => setSettings(true)}
            >
              <Settings2 size={16} /> {t.settings}
            </button>
          </footer>
        </aside>
        <main className="center">
          {error && (
            <div className="error app-error" role="alert">
              {error}
              <button onClick={() => setError("")} aria-label={t.dismissError}>
                ×
              </button>
            </div>
          )}
          {view === "board" ? (
            <>
              <div
                ref={timeline}
                className="scroll-pane timeline"
                onScroll={(event) => {
                  const pane = event.currentTarget;
                  follow.current =
                    pane.scrollHeight - pane.scrollTop - pane.clientHeight < 96;
                }}
              >
                {active?.messages.length || activeStreams?.length ? (
                  <div
                    className="content-width message-list"
                    aria-label={t.conversation}
                  >
                    {active?.messages.map((message) => (
                      <MessageCard key={message.id} message={message} />
                    ))}
                    {activeStreams?.map((stream) => (
                      <article
                        key={stream.provider}
                        className={"message streaming " + stream.provider}
                      >
                        <header>
                          <ProviderMark provider={stream.provider} />
                          <strong>{names[stream.provider]}</strong>
                          <time dateTime={stream.started}>
                            {time(stream.started, language)}
                          </time>
                          <span className="mode">
                            <i /> {t.streaming} ·{" "}
                            <span className="duration">
                              {formatDuration(
                                Math.max(0, now - stream.startedMs),
                              )}
                            </span>
                          </span>
                        </header>
                        {stream.thinking.trim() && (
                          <LiveActivity content={stream.thinking} />
                        )}
                        {stream.text ? (
                          <Markdown content={stream.text} />
                        ) : (
                          !stream.thinking.trim() && (
                            <p className="thinking">
                              {t.waitingFirstToken}
                              <span className="typing-cursor" />
                            </p>
                          )
                        )}
                      </article>
                    ))}
                  </div>
                ) : (
                  <div className="board-empty">
                    <span className="empty-mark">
                      <Activity size={30} strokeWidth={1.5} />
                    </span>
                    <h1>{t.board}</h1>
                    <p>{active ? t.mentionStart : t.createStart}</p>
                    {bootstrap && (
                      <div className="quick-prompts">
                        {quickPrompts
                          .filter(
                            (prompt) =>
                              !providerKinds.some(
                                (p) =>
                                  prompt.includes("@" + p) &&
                                  !enabledProviders.includes(p),
                              ) &&
                              (!prompt.includes("@all") ||
                                enabledProviders.length >= 2),
                          )
                          .map((prompt) => (
                            <button
                              type="button"
                              key={prompt}
                              onClick={() => {
                                if (!active) {
                                  createSession(prompt);
                                  return;
                                }
                                setDraft(prompt);
                                composer.current?.focus();
                              }}
                            >
                              {prompt}
                            </button>
                          ))}
                      </div>
                    )}
                    {!active && bootstrap && (
                      <button
                        className="secondary"
                        onClick={() => createSession()}
                      >
                        <Plus size={16} /> {t.newSession}
                      </button>
                    )}
                  </div>
                )}
              </div>
              <div className="composer-wrap">
                <form
                  className="composer content-width"
                  onSubmit={(event) => {
                    event.preventDefault();
                    send();
                  }}
                  onDragOver={(event) => {
                    if (!event.dataTransfer.types.includes("Files")) return;
                    event.preventDefault();
                    event.dataTransfer.dropEffect =
                      active && !attachmentBusy ? "copy" : "none";
                  }}
                  onDrop={(event) => {
                    if (!event.dataTransfer.files.length) return;
                    event.preventDefault();
                    attachFiles(Array.from(event.dataTransfer.files));
                  }}
                >
                  {mentionCandidates.length > 0 && (
                    <div
                      className="mention-popover"
                      id="composer-mentions"
                      role="listbox"
                      aria-label={t.mention}
                    >
                      {mentionCandidates.map(({ tag, label }, index) => (
                        <button
                          className="mention-option"
                          id={`composer-mention-${tag}`}
                          key={tag}
                          role="option"
                          aria-selected={index === highlightedMention}
                          type="button"
                          tabIndex={-1}
                          onPointerDown={(event) => event.preventDefault()}
                          onClick={() => mention(tag, true)}
                        >
                          {tag === "all" ? (
                            <span className="provider-mark">
                              <Users size={15} />
                            </span>
                          ) : (
                            <ProviderMark provider={tag} />
                          )}
                          <strong>@{tag}</strong>
                          <span>{label}</span>
                        </button>
                      ))}
                    </div>
                  )}
                  {pendingAttachments.length > 0 && (
                    <div className="attachment-list composer-attachments">
                      {pendingAttachments.map((attachment) => (
                        <AttachmentChip
                          key={attachment.id}
                          attachment={attachment}
                          onRemove={() =>
                            setAttachmentsBySession((current) => ({
                              ...current,
                              [activeId]: (current[activeId] ?? []).filter(
                                (file) => file.id !== attachment.id,
                              ),
                            }))
                          }
                        />
                      ))}
                    </div>
                  )}
                  <textarea
                    ref={composer}
                    aria-label={t.boardMessage}
                    aria-autocomplete="list"
                    aria-controls={
                      mentionCandidates.length ? "composer-mentions" : undefined
                    }
                    aria-activedescendant={
                      mentionCandidates.length
                        ? `composer-mention-${mentionCandidates[highlightedMention].tag}`
                        : undefined
                    }
                    rows={3}
                    disabled={!active}
                    value={draft}
                    placeholder={t.composerPlaceholder}
                    onBlur={() => setCaret(null)}
                    onSelect={(event) => {
                      const { selectionStart, selectionEnd } =
                        event.currentTarget;
                      const position =
                        selectionStart === selectionEnd ? selectionStart : null;
                      if (caret !== position) {
                        setCaret(position);
                        setDismissedMention(false);
                        setMentionIndex(0);
                      }
                    }}
                    onChange={(event) => {
                      setDraft(event.target.value);
                      setCaret(event.target.selectionStart);
                      setDismissedMention(false);
                      setMentionIndex(0);
                    }}
                    onPaste={(event) => {
                      const files = Array.from(event.clipboardData.files);
                      if (!files.length) {
                        for (const item of event.clipboardData.items) {
                          if (
                            item.kind !== "file" ||
                            !item.type.startsWith("image/")
                          )
                            continue;
                          const file = item.getAsFile();
                          if (file) files.push(file);
                        }
                      }
                      if (!files.length) return;
                      event.preventDefault();
                      attachFiles(files);
                    }}
                    onKeyDown={(event) => {
                      if (
                        event.nativeEvent.isComposing ||
                        event.keyCode === 229
                      )
                        return;
                      const plain =
                        !event.shiftKey &&
                        !event.ctrlKey &&
                        !event.metaKey &&
                        !event.altKey;
                      if (mentionCandidates.length && plain) {
                        switch (event.key) {
                          case "ArrowDown":
                          case "ArrowUp": {
                            event.preventDefault();
                            const count = mentionCandidates.length;
                            setMentionIndex(
                              (highlightedMention +
                                (event.key === "ArrowDown" ? 1 : count - 1)) %
                                count,
                            );
                            return;
                          }
                          case "Enter":
                          case "Tab":
                            event.preventDefault();
                            mention(
                              mentionCandidates[highlightedMention].tag,
                              true,
                            );
                            return;
                          case "Escape":
                            event.preventDefault();
                            setDismissedMention(true);
                            return;
                        }
                      }
                      if (event.key === "Enter" && plain) {
                        event.preventDefault();
                        send();
                      }
                    }}
                  />
                  <div className="composer-toolbar">
                    <div className="mentions" aria-label={t.mention}>
                      <select
                        aria-label={language === "zh" ? "主控" : "Lead"}
                        value={effectiveLead ?? ""}
                        onChange={(event) => {
                          if (bootstrap)
                            void saveConfig({
                              ...bootstrap.config,
                              lead_provider: event.target.value as Provider,
                            });
                        }}
                      >
                        {enabledProviders.map((p) => (
                          <option key={p} value={p}>
                            {language === "zh" ? "主控" : "Lead"}: {names[p]}
                          </option>
                        ))}
                      </select>
                      {[
                        ...enabledProviders,
                        ...(enabledProviders.length >= 2 ? ["all"] : []),
                      ].map((tag) => (
                        <button
                          type="button"
                          className={tag}
                          key={tag}
                          disabled={!active}
                          onClick={() => mention(tag)}
                        >
                          @{tag}
                        </button>
                      ))}
                    </div>
                    <button
                      type="button"
                      className="attach-button"
                      disabled={!active || attachmentBusy}
                      title={t.attachFiles}
                      aria-label={t.attachFiles}
                      onClick={pickAttachments}
                    >
                      <Paperclip size={16} />
                    </button>
                    {active && (
                      <button
                        type="button"
                        className="attach-button"
                        disabled={
                          activeRunning ||
                          (!active.messages.length &&
                            !Object.keys(active.provider_threads ?? {}).length)
                        }
                        title={
                          activeRunning ? t.compacting : t.compactContext
                        }
                        aria-label={t.compactContext}
                        onClick={compactActiveSession}
                      >
                        <Minimize2 size={15} />
                      </button>
                    )}
                    {active && (
                      <button
                        type="button"
                        className="workspace-chip"
                        title={active.workspace_path}
                        aria-label={
                          t.sessionWorkspace + " · " + active.workspace_path
                        }
                        onClick={() => browseSessionWorkspace(active)}
                      >
                        <FolderOpen size={15} />{" "}
                        <span>
                          {active.workspace_path
                            .split(/[\\/]+/)
                            .filter(Boolean)
                            .pop() ?? active.workspace_path}
                        </span>
                      </button>
                    )}
                    {activeRunning && (
                      <button
                        type="button"
                        className="stop-button"
                        title={t.stop}
                        aria-label={t.stop}
                        onClick={cancelActiveRun}
                      >
                        <Square size={14} fill="currentColor" /> {t.stop}
                      </button>
                    )}
                    <button
                      className="primary send"
                      disabled={
                        !active ||
                        activeRunning ||
                        attachmentBusy ||
                        (!draft.trim() && !pendingAttachments.length)
                      }
                      title={t.sendShortcut}
                      aria-label={t.send}
                    >
                      <ArrowUp size={16} /> <kbd>↵</kbd>
                    </button>
                  </div>
                </form>
              </div>
            </>
          ) : (
            <>
              <Pipelines
                now={now}
                presets={(bootstrap?.presets ?? []).map((p) => ({
                  ...p,
                  stages: p.stages.map((s) => ({
                    ...s,
                    steps: s.steps.map((step) => ({
                      ...step,
                      provider: enabledProviders.includes(step.provider)
                        ? step.provider
                        : (effectiveLead ?? step.provider),
                    })),
                  })),
                }))}
                preset={preset}
                selectPreset={setPresetId}
                goal={goal}
                setGoal={setGoal}
                progress={
                  activeProgress?.presetId === preset?.id
                    ? activeProgress
                    : undefined
                }
                disabled={!active || activeRunning}
                run={runPipeline}
              />
            </>
          )}
        </main>
        {inspector && (
          <Inspector
            key={activeId}
            artifacts={active?.artifacts ?? []}
            workspacePath={
              active?.workspace_path ??
              project?.path ??
              config?.default_workspace
            }
            refreshKey={`${active?.updated_at ?? ""}:${active?.messages.length ?? 0}`}
            bootstrap={bootstrap}
            close={() => setInspector(false)}
          />
        )}
      </div>
      {settings && bootstrap && (
        <Settings
          config={bootstrap.config}
          presets={bootstrap.gemini_cli_presets}
          close={() => setSettings(false)}
          save={saveConfig}
        />
      )}
    </div>
  );
}
