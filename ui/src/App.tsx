import { formatDuration } from "./duration";
import {
  forwardRef,
  memo,
  useCallback,
  useContext,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  AppWindow,
  ArrowDown,
  ArrowUp,
  AtSign,
  Brain,
  ClipboardPaste,
  Copy,
  CornerDownRight,
  Crown,
  ExternalLink,
  Eye,
  FolderPlus,
  Gauge,
  Languages,
  Link2,
  Loader2,
  Square,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Monitor,
  Moon,
  Sun,
  FolderOpen,
  File as FileIcon,
  FileCode,
  Image as ImageIcon,
  ListEnd,
  MessagesSquare,
  Mic,
  Minimize2,
  MoreHorizontal,
  Quote,
  Terminal,
  User,
  Users,
  X,
  Zap,
  GitFork,
  PanelRight,
  MessageSquare,
  Plus,
  Pencil,
  RefreshCw,
  Search,
  Settings2,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  Workflow,
} from "lucide-react";
import { formatOptionReply } from "./choices";
import {
  LanguageContext,
  pipelineLabel,
  presetLabels,
  resolveLanguage,
  useTranslations,
} from "./i18n";
import {
  addProject,
  projectForPath,
  removeProject,
  shortPath,
} from "./projects";
import { api, desktop } from "./api";
import {
  Health,
  Inspector,
  Settings,
  WorkflowProgressCard,
} from "./components";
import { isPreviewablePath } from "./LivePreview";
import type { SidechatStream } from "./SidechatPanel";
import { SessionSearchModal } from "./SessionSearchModal";
import {
  rankSessionsByRelevance,
  splitHighlightSegments,
  type RankedSessionHit,
} from "./sessionSearch";
import {
  SIDEBAR_COMPACT_WIDTH,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_WIDTH_STORAGE_KEY,
  SIDECHAT_LAST_PROVIDER_STORAGE_KEY,
  clampSidebarWidth,
  extractLastSidechatAgentProvider,
  isCompactSidebarWidth,
  loadSavedSidechatProvider,
  loadSavedSidebarWidth,
  resolveSidechatProvider,
  sessionSummaryGlyph,
  sessionSummaryTone,
} from "./sidebarUtils";
import {
  names,
  PresetIcon,
  ProviderIcon,
  ProviderMark,
} from "./ProviderMark";
import type { Progress } from "./components";
import {
  CopyButton,
  copyTextToClipboard,
  extractLinkedImagePaths,
  Markdown,
  MarkdownImage,
  readTextFromClipboard,
  WorkspacePathContext,
} from "./Markdown";
import { providerKinds } from "./types";
import type {
  AppConfig,
  AutoCompactConfig,
  ChoiceQuestion,
  DiscoveredSkill,
  FileOpenWithInfo,
  PermissionMode,
  ProviderModelCatalog,
  ProviderUsage,
  PendingAttachment,
  PendingSteer,
  Preset,
  Bootstrap,
  Message,
  Provider,
  Session,
  ThemeMode,
  UsageCredits,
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

type TraceSegment =
  | { kind: "thought"; text: string }
  | { kind: "tool"; text: string }
  | { kind: "notice"; text: string; isError: boolean };

function summarizeActivityTrace(content: string): {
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

function parseActivityTrace(content: string): {
  segments: TraceSegment[];
  hasThought: boolean;
  toolCount: number;
} {
  const segments: TraceSegment[] = [];
  let thoughtBuf: string[] = [];
  let hasThought = false;
  let toolCount = 0;

  const flushThought = () => {
    const joined = thoughtBuf.join("\n").trim();
    if (joined) {
      hasThought = true;
      segments.push({ kind: "thought", text: joined });
    }
    thoughtBuf = [];
  };

  for (const raw of content.split(/\r?\n/)) {
    const trimmed = raw.trim();
    if (
      trimmed.startsWith("> ") ||
      trimmed.startsWith("Files: ") ||
      trimmed.startsWith("MCP ")
    ) {
      flushThought();
      toolCount++;
      segments.push({
        kind: "tool",
        text: trimmed.startsWith("> ") ? trimmed.slice(2) : trimmed,
      });
    } else if (
      trimmed.startsWith("Error:") ||
      trimmed.startsWith("⚠") ||
      trimmed.startsWith("↻")
    ) {
      flushThought();
      segments.push({
        kind: "notice",
        text: trimmed,
        isError: trimmed.startsWith("Error:") || trimmed.startsWith("⚠"),
      });
    } else {
      thoughtBuf.push(raw);
    }
  }
  flushThought();

  return { segments, hasThought, toolCount };
}

const ActivityTrace = memo(function ActivityTrace({
  content,
  live = false,
  defaultOpen = false,
}: {
  content: string;
  live?: boolean;
  defaultOpen?: boolean;
}) {
  const t = useTranslations();
  const bodyRef = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const [isOpen, setIsOpen] = useState(() => Boolean(defaultOpen || live));
  useEffect(() => {
    if (defaultOpen || live) setIsOpen(true);
  }, [defaultOpen, live]);

  // Avoid parsing & mounting megabytes of collapsed chain-of-thought DOM nodes in long chats.
  const summary = useMemo(() => summarizeActivityTrace(content), [content]);
  const parsed = useMemo(
    () => (isOpen ? parseActivityTrace(content) : null),
    [content, isOpen],
  );

  useEffect(() => {
    if (!live || !isOpen) return;
    const panel = bodyRef.current;
    if (panel && follow.current) panel.scrollTop = panel.scrollHeight;
  }, [content, live, isOpen]);

  return (
    <details
      className={"thinking" + (live ? " live" : "")}
      open={isOpen}
      onToggle={(event) => setIsOpen(event.currentTarget.open)}
    >
      <summary aria-label={live ? t.liveActivity : t.thinking}>
        <span className="thinking-summary-main">
          {live && <i className="live-dot" aria-hidden="true" />}
          {(summary.hasThought || summary.toolCount === 0) && (
            <span
              className="thinking-badge"
              title={summary.hasThought ? t.chainOfThought : t.thinking}
            >
              <Brain size={12} />
            </span>
          )}
          {summary.toolCount > 0 && (
            <span
              className="thinking-badge"
              title={`${t.toolActivity} · ${summary.toolCount}`}
            >
              <Terminal size={12} />
              <span>{summary.toolCount}</span>
            </span>
          )}
        </span>
        <span
          className="thinking-summary-actions"
          onClick={(event) => event.stopPropagation()}
        >
          <CopyButton text={content} compact />
        </span>
      </summary>
      {isOpen && parsed && (
        <div
          ref={bodyRef}
          className="thinking-body"
          onScroll={(event) => {
            const { scrollTop, clientHeight, scrollHeight } =
              event.currentTarget;
            follow.current = scrollHeight - clientHeight - scrollTop < 24;
          }}
        >
          {parsed.segments.map((seg, idx) =>
            seg.kind === "thought" ? (
              <div key={idx} className="activity-thought">
                {seg.text}
              </div>
            ) : seg.kind === "tool" ? (
              <div key={idx} className="activity-tool">
                <Terminal size={11} />
                <span>{seg.text}</span>
              </div>
            ) : (
              <div
                key={idx}
                className={"activity-notice" + (seg.isError ? " is-error" : "")}
              >
                {seg.text}
              </div>
            ),
          )}
        </div>
      )}
    </details>
  );
});

function sessionLastActivityAt(session: Session): string {
  let latest = "";
  for (const message of session.messages) {
    if (message.author === "system") continue;
    if (message.created_at > latest) latest = message.created_at;
  }
  return latest || session.created_at;
}

function compareSessionsByActivity(a: Session, b: Session): number {
  const actCmp = sessionLastActivityAt(b).localeCompare(
    sessionLastActivityAt(a),
  );
  if (actCmp !== 0) return actCmp;
  const createdCmp = b.created_at.localeCompare(a.created_at);
  if (createdCmp !== 0) return createdCmp;
  return a.id.localeCompare(b.id);
}

function formatSessionRelativeTime(
  iso: string,
  t: ReturnType<typeof useTranslations>,
  nowMs: number,
): string {
  const ts = Date.parse(iso);
  if (!Number.isFinite(ts)) return "";
  const diffSec = Math.max(0, Math.floor((nowMs - ts) / 1000));
  if (diffSec < 60) return t.timeJustNow;
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m`;
  const date = new Date(ts);
  const nowDate = new Date(nowMs);
  const sameDay =
    date.getFullYear() === nowDate.getFullYear() &&
    date.getMonth() === nowDate.getMonth() &&
    date.getDate() === nowDate.getDate();
  if (sameDay) {
    return `${Math.floor(diffMin / 60)}h`;
  }
  const yesterday = new Date(nowDate);
  yesterday.setDate(nowDate.getDate() - 1);
  if (
    date.getFullYear() === yesterday.getFullYear() &&
    date.getMonth() === yesterday.getMonth() &&
    date.getDate() === yesterday.getDate()
  ) {
    return t.timeYesterday;
  }
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  if (date.getFullYear() === nowDate.getFullYear()) {
    return `${m}-${d}`;
  }
  return `${String(date.getFullYear()).slice(-2)}-${m}-${d}`;
}

function SessionGlyphSvg({
  title,
  sessionId,
  active,
  running,
  hasSidechat,
}: {
  title: string;
  sessionId: string;
  active: boolean;
  running: boolean;
  hasSidechat: boolean;
}) {
  const glyph = useMemo(() => sessionSummaryGlyph(title), [title]);
  const tone = useMemo(() => sessionSummaryTone(sessionId), [sessionId]);
  const isCjk = /\p{Script=Han}/u.test(glyph);
  const fontSize = glyph.length <= 1 ? 15.5 : isCjk ? 12.5 : 13;

  return (
    <svg
      className={
        `session-glyph-svg tone-${tone}` +
        (active ? " active" : "") +
        (running ? " running" : "")
      }
      viewBox="0 0 40 40"
      width="38"
      height="38"
      aria-hidden="true"
    >
      <rect
        className="session-glyph-bg"
        x="2"
        y="2"
        width="36"
        height="36"
        rx="11"
      />
      <rect
        className="session-glyph-inner"
        x="3.5"
        y="3.5"
        width="33"
        height="33"
        rx="9.5"
      />
      <text
        className="session-glyph-text"
        x="20"
        y={isCjk ? "20.6" : "20.8"}
        textAnchor="middle"
        dominantBaseline="central"
        fontSize={fontSize}
        fontWeight="650"
        letterSpacing={isCjk ? "0.02em" : "-0.02em"}
      >
        {glyph}
      </text>
      {running && (
        <circle className="session-glyph-running-dot" cx="33" cy="7" r="4" />
      )}
      {!running && hasSidechat && (
        <circle className="session-glyph-sidechat-dot" cx="33" cy="33" r="3.2" />
      )}
    </svg>
  );
}

function SessionRow({
  session,
  active,
  running,
  regenerating,
  compact = false,
  nowMs,
  select,
  remove,
  rename,
  regenerateTitle,
  onExpandSidebar,
}: {
  session: Session;
  active: boolean;
  running: boolean;
  regenerating: boolean;
  compact?: boolean;
  nowMs: number;
  select: () => void;
  remove: () => void;
  rename: (title: string) => void;
  regenerateTitle: () => void;
  onExpandSidebar?: () => void;
}) {
  const t = useTranslations();
  const [menuPos, setMenuPos] = useState<{ left: number; top: number } | null>(
    null,
  );
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [copiedKind, setCopiedKind] = useState<"share" | "id" | null>(null);
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(session.title);
  const root = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const editOpen = useRef(false);

  const menuOpen = menuPos !== null;

  useEffect(() => {
    if (!menuOpen) return;
    const outside = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (
        target &&
        (menuRef.current?.contains(target) ||
          triggerRef.current?.contains(target))
      ) {
        return;
      }
      setMenuPos(null);
      setConfirmDelete(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setMenuPos(null);
        setConfirmDelete(false);
      }
    };
    const onScroll = () => {
      setMenuPos(null);
      setConfirmDelete(false);
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", escape);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [menuOpen]);

  useEffect(() => {
    if (editing) {
      input.current?.focus();
      input.current?.select();
    }
  }, [editing]);

  function openMenu(event: React.MouseEvent<HTMLElement>) {
    event.preventDefault();
    event.stopPropagation();
    if (menuOpen && event.type === "click") {
      setMenuPos(null);
      setConfirmDelete(false);
      return;
    }
    const rect = event.currentTarget.getBoundingClientRect();
    const menuWidth = 216;
    const menuHeight = 200;
    const anchorX =
      event.type === "contextmenu"
        ? event.clientX
        : compact
          ? rect.right + 6
          : rect.left;
    const anchorY =
      event.type === "contextmenu" ? event.clientY : rect.bottom + 6;
    const left = Math.min(
      Math.max(8, anchorX),
      Math.max(8, window.innerWidth - menuWidth - 8),
    );
    const top =
      anchorY + menuHeight > window.innerHeight
        ? Math.max(8, (event.type === "contextmenu" ? event.clientY : rect.top) - menuHeight - 6)
        : anchorY;
    setConfirmDelete(false);
    setMenuPos({ left, top });
  }

  function startRename() {
    setMenuPos(null);
    setConfirmDelete(false);
    if (compact) onExpandSidebar?.();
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

  async function copyShare(kind: "share" | "id") {
    const safeTitle = session.title.replace(/[\[\]()\r\n]/g, " ").trim() || t.sessionName;
    const payload =
      kind === "share"
        ? `[${safeTitle}](agentdance://session/${session.id})`
        : session.id;
    if (await copyTextToClipboard(payload)) {
      setCopiedKind(kind);
      window.setTimeout(() => {
        setCopiedKind((current) => (current === kind ? null : current));
        setMenuPos(null);
      }, 650);
    }
  }

  const lastAt = sessionLastActivityAt(session);
  const relativeTime = formatSessionRelativeTime(lastAt, t, nowMs);
  const hasMessages = session.messages.some((m) => m.author !== "system");
  const hasSidechat = (session.sidechat_messages?.length ?? 0) > 0;
  const tooltip = [
    session.title,
    relativeTime || null,
    `${session.messages.length}`,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <div
      ref={root}
      className={
        "session-row" +
        (active ? " active" : "") +
        (compact ? " compact" : "") +
        (menuOpen ? " menu-open" : "") +
        (regenerating ? " regenerating" : "")
      }
    >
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
      ) : compact ? (
        <button
          className="session-select session-select-compact"
          aria-current={active ? "true" : undefined}
          aria-label={session.title}
          title={tooltip}
          onClick={select}
          onContextMenu={openMenu}
        >
          <SessionGlyphSvg
            title={session.title}
            sessionId={session.id}
            active={active}
            running={running}
            hasSidechat={hasSidechat}
          />
        </button>
      ) : (
        <button
          className="session-select"
          aria-current={active ? "true" : undefined}
          title={tooltip}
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
          {relativeTime && (
            <small className="session-time">{relativeTime}</small>
          )}
        </button>
      )}
      {!editing && !compact && (
        <div className="session-row-actions">
          <button
            ref={triggerRef}
            type="button"
            className="icon-button session-more-trigger"
            title={regenerating ? t.regeneratingTitle : t.sessionMoreActions}
            aria-label={
              regenerating ? t.regeneratingTitle : t.sessionMoreActions
            }
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            onClick={openMenu}
          >
            {regenerating ? (
              <Loader2 size={13} className="spinning" />
            ) : (
              <MoreHorizontal size={14} />
            )}
          </button>
        </div>
      )}
      {menuPos && (
        <div
          ref={menuRef}
          className="session-more-menu"
          role="menu"
          style={{ left: menuPos.left, top: menuPos.top }}
          onClick={(event) => event.stopPropagation()}
        >
          {hasMessages && (
            <button
              type="button"
              role="menuitem"
              disabled={regenerating}
              onClick={() => {
                setMenuPos(null);
                regenerateTitle();
              }}
            >
              {regenerating ? (
                <Loader2 size={13} className="spinning" />
              ) : (
                <Sparkles size={13} />
              )}
              <span>
                {regenerating ? t.regeneratingTitle : t.regenerateTitle}
              </span>
            </button>
          )}
          <button type="button" role="menuitem" onClick={startRename}>
            <Pencil size={13} />
            <span>{t.renameSession}</span>
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => void copyShare("share")}
          >
            {copiedKind === "share" ? <Check size={13} /> : <Link2 size={13} />}
            <span>
              {copiedKind === "share"
                ? t.copiedSessionShare
                : t.shareSessionLink}
            </span>
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => void copyShare("id")}
          >
            {copiedKind === "id" ? <Check size={13} /> : <Copy size={13} />}
            <span>
              {copiedKind === "id" ? t.copiedSessionId : t.copySessionId}
            </span>
            <small className="session-id-hint">{session.id.slice(0, 8)}</small>
          </button>
          <div className="session-more-sep" role="separator" />
          {confirmDelete ? (
            <div className="session-more-confirm">
              <button
                type="button"
                className="danger"
                disabled={running}
                onClick={() => {
                  setMenuPos(null);
                  setConfirmDelete(false);
                  remove();
                }}
              >
                <Check size={13} />
                <span>{t.confirmDeleteAction}</span>
              </button>
              <button
                type="button"
                onClick={() => setConfirmDelete(false)}
              >
                <X size={13} />
                <span>{t.cancelDelete}</span>
              </button>
            </div>
          ) : (
            <button
              type="button"
              role="menuitem"
              className="danger"
              disabled={running}
              onClick={() => setConfirmDelete(true)}
            >
              <Trash2 size={13} />
              <span>{t.deleteSession}</span>
            </button>
          )}
        </div>
      )}
    </div>
  );
}

function effortLabel(
  t: ReturnType<typeof useTranslations>,
  level: string | null,
): string {
  switch (level) {
    case null:
    case "":
      return t.defaultEffort;
    case "low":
      return t.effortLow;
    case "medium":
      return t.effortMedium;
    case "high":
      return t.effortHigh;
    case "xhigh":
      return t.effortXhigh;
    case "max":
      return t.effortMax;
    case "ultra":
      return t.effortUltra;
    default:
      return level;
  }
}

function effortBarsCount(level: string | null): number {
  switch (level) {
    case "low":
      return 1;
    case "medium":
      return 2;
    case "high":
      return 3;
    case "xhigh":
    case "max":
    case "ultra":
      return 4;
    default:
      return 0;
  }
}

function EffortBars({ level }: { level: string | null }) {
  const filled = effortBarsCount(level);
  if (filled === 0) return null;
  return (
    <svg
      className="effort-bars"
      width="12"
      height="10"
      viewBox="0 0 12 10"
      aria-hidden="true"
    >
      {[0, 1, 2, 3].map((i) => {
        const h = 3 + i * 2;
        return (
          <rect
            key={i}
            x={i * 3}
            y={10 - h}
            width="2"
            height={h}
            rx="0.7"
            fill="currentColor"
            opacity={i < filled ? 1 : 0.22}
          />
        );
      })}
    </svg>
  );
}

function speedTierLabel(
  t: ReturnType<typeof useTranslations>,
  tier: string | null | undefined,
): string {
  if (tier === "ultrafast") return t.speedUltrafast;
  if (tier === "fast") return t.speedFast;
  return t.speedStandard;
}

function AgentModelSwitcher({
  provider,
  model,
  catalog,
  effort,
  serviceTier,
  onEffort,
  onServiceTier,
  onRefresh,
  disabled,
  onSelect,
}: {
  provider: Provider;
  model: string | null;
  catalog: ProviderModelCatalog;
  effort: string | null;
  serviceTier?: string | null;
  onEffort: (effort: string | null) => Promise<void>;
  onServiceTier?: (tier: string | null) => Promise<void>;
  onRefresh: () => Promise<void>;
  disabled: boolean;
  onSelect: (model: string | null) => Promise<void>;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(false);
  const [modelsOpen, setModelsOpen] = useState(false);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const [position, setPosition] = useState({ left: 12, bottom: 12 });
  const [custom, setCustom] = useState("");
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const track = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) {
      setModelsOpen(false);
      setDragIndex(null);
      return;
    }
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
    new Set([
      ...(selectedId ? [selectedId] : []),
      ...catalog.models.map((m) => m.id),
    ]),
  );
  const stops: Array<string | null> = [
    null,
    ...new Set([
      ...(selectedOption?.efforts.length
        ? selectedOption.efforts
        : catalog.default_efforts),
      ...(effort ? [effort] : []),
    ]),
  ];
  const committedIndex = Math.max(0, stops.indexOf(effort));
  const activeIndex = dragIndex ?? committedIndex;
  const displayEffort = stops[activeIndex] ?? null;
  const maxIndex = Math.max(1, stops.length - 1);
  const ratio = stops.length > 1 ? activeIndex / maxIndex : 0;
  const activeTier = serviceTier ?? null;

  function indexFromClientX(clientX: number): number {
    const el = track.current;
    if (!el || stops.length <= 1) return 0;
    const rect = el.getBoundingClientRect();
    const pad = 18;
    const usable = Math.max(1, rect.width - pad * 2);
    const clamped = Math.max(0, Math.min(1, (clientX - (rect.left + pad)) / usable));
    return Math.round(clamped * maxIndex);
  }

  function select(value: string | null) {
    setModelsOpen(false);
    setCustom("");
    void onSelect(value);
  }

  function cycleSpeedTier() {
    if (!onServiceTier || disabled) return;
    const order: Array<string | null> = [null, "fast", "ultrafast"];
    const next = order[(order.indexOf(activeTier) + 1) % order.length];
    void onServiceTier(next);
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
        title={`${t.selectModel}: ${selectedLabel}${effort ? ` · ${effortLabel(t, effort)}` : ""}${activeTier ? ` · ${speedTierLabel(t, activeTier)}` : ""}`}
        aria-label={`${t.selectModel}: ${selectedLabel}`}
        aria-expanded={open}
        onClick={() => {
          const rect = trigger.current?.getBoundingClientRect();
          if (rect)
            setPosition({
              left: Math.max(
                12,
                Math.min(window.innerWidth - 292, rect.right - 280),
              ),
              bottom: Math.max(12, window.innerHeight - rect.top + 6),
            });
          setOpen(!open);
        }}
      >
        {provider === "codex" && activeTier && (
          <Zap
            size={10}
            fill="currentColor"
            className={"agent-speed-bolt tier-" + activeTier}
          />
        )}
        <span>{selectedLabel}</span>
        {effort && <EffortBars level={effort} />}
        <ChevronDown size={11} />
      </button>
      {open && (
        <div
          className="agent-model-popover codex-effort-popover"
          style={{
            position: "fixed",
            right: "auto",
            ...position,
            maxHeight: `calc(100vh - ${position.bottom + 12}px)`,
          }}
          role="group"
          aria-label={t.selectModel}
        >
          <div className="effort-card-header">
            <div className="effort-header-side">
              {provider === "codex" && onServiceTier && (
                <button
                  type="button"
                  className={
                    "effort-speed-btn" +
                    (activeTier ? " active tier-" + activeTier : "")
                  }
                  disabled={disabled}
                  title={`${t.speedTier}: ${speedTierLabel(t, activeTier)}`}
                  aria-label={`${t.speedTier}: ${speedTierLabel(t, activeTier)}`}
                  onClick={cycleSpeedTier}
                >
                  <Zap
                    size={16}
                    fill={activeTier ? "currentColor" : "none"}
                  />
                </button>
              )}
            </div>
            <div className="effort-header-center">
              <strong className="effort-title">
                {effortLabel(t, displayEffort)}
              </strong>
              <button
                type="button"
                className={"effort-model-toggle" + (modelsOpen ? " open" : "")}
                aria-expanded={modelsOpen}
                onClick={() => setModelsOpen((v) => !v)}
              >
                <span>{selectedLabel}</span>
                <ChevronRight size={13} />
              </button>
            </div>
            <div className="effort-header-side effort-header-right">
              <button
                type="button"
                className="icon-button effort-refresh-btn"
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
                  size={15}
                  className={refreshingModels ? "spinning" : ""}
                />
              </button>
            </div>
          </div>

          <div
            ref={track}
            className="effort-slider"
            role="slider"
            tabIndex={disabled ? -1 : 0}
            aria-label={t.reasoningEffort}
            aria-valuemin={0}
            aria-valuemax={maxIndex}
            aria-valuenow={activeIndex}
            aria-valuetext={effortLabel(t, displayEffort)}
            onPointerDown={(event) => {
              if (disabled) return;
              event.preventDefault();
              event.currentTarget.setPointerCapture(event.pointerId);
              setDragIndex(indexFromClientX(event.clientX));
            }}
            onPointerMove={(event) => {
              if (dragIndex === null || disabled) return;
              setDragIndex(indexFromClientX(event.clientX));
            }}
            onPointerUp={(event) => {
              if (dragIndex === null) return;
              const finalIdx = indexFromClientX(event.clientX);
              setDragIndex(null);
              const target = stops[finalIdx] ?? null;
              if (target !== effort) void onEffort(target);
            }}
            onPointerCancel={() => setDragIndex(null)}
            onKeyDown={(event) => {
              if (disabled) return;
              let nextIdx: number | null = null;
              if (event.key === "ArrowLeft" || event.key === "ArrowDown") {
                nextIdx = Math.max(0, committedIndex - 1);
              } else if (event.key === "ArrowRight" || event.key === "ArrowUp") {
                nextIdx = Math.min(maxIndex, committedIndex + 1);
              } else if (event.key === "Home") {
                nextIdx = 0;
              } else if (event.key === "End") {
                nextIdx = maxIndex;
              }
              if (nextIdx !== null) {
                event.preventDefault();
                void onEffort(stops[nextIdx] ?? null);
              }
            }}
          >
            <div
              className="effort-slider-fill"
              style={{
                width: `calc(18px + (100% - 36px) * ${ratio} + 18px)`,
              }}
            >
              {activeIndex > 0 && (
                <span className="effort-slider-sparkles" aria-hidden="true">
                  <i />
                  <i />
                  <i />
                </span>
              )}
            </div>
            <div className="effort-slider-dots" aria-hidden="true">
              {stops.map((stop, idx) => (
                <span
                  key={stop ?? "default"}
                  className={
                    "effort-slider-dot" + (idx <= activeIndex ? " filled" : "")
                  }
                />
              ))}
            </div>
            <span
              className="effort-slider-thumb"
              style={{
                left: `calc(18px + (100% - 36px) * ${ratio})`,
              }}
            />
          </div>

          {provider === "codex" && onServiceTier && (
            <div
              className="effort-speed-pills"
              role="group"
              aria-label={t.speedTier}
            >
              {(
                [
                  [null, t.speedStandard],
                  ["fast", t.speedFast],
                  ["ultrafast", t.speedUltrafast],
                ] as const
              ).map(([tier, label]) => (
                <button
                  key={tier ?? "standard"}
                  type="button"
                  disabled={disabled}
                  title={label}
                  aria-label={label}
                  aria-pressed={activeTier === tier}
                  className={tier ? "tier-" + tier : ""}
                  onClick={() => void onServiceTier(tier)}
                >
                  {tier === null ? (
                    <Gauge size={13} />
                  ) : tier === "fast" ? (
                    <Zap size={13} fill="currentColor" />
                  ) : (
                    <span className="double-bolt" aria-hidden="true">
                      <Zap size={12} fill="currentColor" />
                      <Zap size={12} fill="currentColor" />
                    </span>
                  )}
                </button>
              ))}
            </div>
          )}

          {modelsOpen && (
            <div className="effort-models-drawer">
              <div className="agent-model-options">
                {[null, ...options].map((value) => (
                  <button
                    type="button"
                    key={value ?? "default"}
                    aria-pressed={value === selectedId}
                    onClick={() =>
                      select(
                        catalog.models.find(
                          (m) => m.id === value || m.label === value,
                        )?.id ?? value,
                      )
                    }
                  >
                    <span>
                      {catalog.models.find(
                        (m) => m.id === value || m.label === value,
                      )?.label ??
                        value ??
                        t.defaultModel}
                    </span>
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
                  value={custom}
                  onChange={(event) => setCustom(event.target.value)}
                  placeholder={t.customModelPlaceholder}
                  aria-label={t.customModelPlaceholder}
                />
                <button
                  type="submit"
                  className="icon-button"
                  title={t.applyModel}
                  aria-label={t.applyModel}
                  disabled={!custom.trim() || disabled}
                >
                  <Check size={13} />
                </button>
              </form>
            </div>
          )}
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

const OS_ABS_PATH_ROOT_RE =
  /^\/(?:Users|Volumes|Applications|Library|System|private|tmp|var|opt|etc|usr|bin|sbin|home|root|mnt|srv)\//;
const FILE_EXT_SUFFIX_RE =
  /\.[A-Za-z0-9]{1,10}(?::\d+(?:-\d+)?)?(?:#L\d+(?:-L?\d+)?)?$/;

function extractLikelyFilePath(raw: string): string | null {
  const cleaned = raw
    .trim()
    .replace(/^['"`(（\[]+|['"`.,;:)）\]]+$/g, "")
    .trim();
  if (!cleaned || cleaned.length > 512 || /[\r\n]/.test(cleaned)) return null;
  if (/^https?:\/\/|^codex:\/\/|^agentdance:\/\//i.test(cleaned)) return null;
  if (cleaned.startsWith("file://") || cleaned.startsWith("~/")) return cleaned;
  if (cleaned.startsWith("/")) {
    // Reject HTTP/REST routes like `/api/operations/client/workbenches`:
    // require either a real OS root prefix or a file extension.
    if (cleaned.startsWith("//") || cleaned.length <= 2) return null;
    if (OS_ABS_PATH_ROOT_RE.test(cleaned)) return cleaned;
    if (!/\s/.test(cleaned) && FILE_EXT_SUFFIX_RE.test(cleaned)) return cleaned;
    return null;
  }
  if (/\s/.test(cleaned)) return null;
  if (
    cleaned.startsWith("./") ||
    cleaned.startsWith("../") ||
    (/^[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.@-]+)+(?::\d+(?:-\d+)?)?(?:#L\d+(?:-L?\d+)?)?$/.test(
      cleaned,
    ) &&
      !cleaned.startsWith("//") &&
      FILE_EXT_SUFFIX_RE.test(cleaned))
  ) {
    return cleaned;
  }
  if (
    /^[A-Za-z0-9_.-]+\.(?:ts|tsx|js|jsx|mjs|cjs|rs|kt|kts|java|py|go|swift|c|cc|cpp|h|hpp|css|scss|html|json|toml|yaml|yml|md|txt|sh|zsh|xml|gradle|properties|sql|vue|svelte|rb|php|proto|lock)(?::\d+(?:-\d+)?)?(?:#L\d+(?:-L?\d+)?)?$/i.test(
      cleaned,
    )
  ) {
    return cleaned;
  }
  return null;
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
    <span
      className="attachment-chip"
      data-file-path={attachment.path}
      title={attachment.path}
    >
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

function LeadPicker({
  providers,
  lead,
  disabled,
  onSelect,
}: {
  providers: Provider[];
  lead: Provider | undefined;
  disabled: boolean;
  onSelect: (provider: Provider) => void;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const dismiss = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  if (!lead || providers.length === 0) return null;

  return (
    <div className="lead-picker" ref={root}>
      <button
        type="button"
        className={"lead-trigger " + lead}
        disabled={disabled}
        aria-expanded={open}
        aria-label={`${t.leadTitle}: ${names[lead]}`}
        title={`${t.leadTitle}: ${names[lead]}`}
        onClick={() => setOpen((v) => !v)}
      >
        <Crown size={11} className="lead-crown" />
        <ProviderIcon provider={lead} size={14} />
      </button>
      {open && (
        <div className="lead-popover" role="group" aria-label={t.leadAgent}>
          <div className="lead-popover-title">{t.leadAgent}</div>
          {providers.map((p) => {
            const active = p === lead;
            return (
              <button
                key={p}
                type="button"
                className="lead-option"
                aria-pressed={active}
                onClick={() => {
                  onSelect(p);
                  setOpen(false);
                }}
              >
                <ProviderMark provider={p} />
                <span>{names[p]}</span>
                {active && <Check size={13} className="lead-check" />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

function PermissionPicker({
  mode,
  disabled,
  onSelect,
}: {
  mode: PermissionMode;
  disabled: boolean;
  onSelect: (mode: PermissionMode) => void;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const dismiss = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const items: Array<{
    id: PermissionMode;
    label: string;
    hint: string;
    Icon: typeof Shield;
  }> = [
    {
      id: "sandbox",
      label: t.permissionSandbox,
      hint: t.permissionSandboxHint,
      Icon: Shield,
    },
    {
      id: "auto_review",
      label: t.permissionAutoReview,
      hint: t.permissionAutoReviewHint,
      Icon: ShieldCheck,
    },
    {
      id: "full_access",
      label: t.permissionFullAccess,
      hint: t.permissionFullAccessHint,
      Icon: ShieldAlert,
    },
  ];

  const current = items.find((item) => item.id === mode) ?? items[2];
  const CurrentIcon = current.Icon;

  return (
    <div className="permission-picker" ref={root}>
      <button
        type="button"
        className={`attach-button permission-trigger perm-${current.id}`}
        disabled={disabled}
        aria-expanded={open}
        aria-label={`${t.permissionMode}: ${current.label}`}
        title={`${t.permissionMode}: ${current.label}`}
        onClick={() => setOpen((v) => !v)}
      >
        <CurrentIcon size={15} />
      </button>
      {open && (
        <div
          className="permission-popover"
          role="group"
          aria-label={t.permissionMode}
        >
          {items.map(({ id, label, hint, Icon }) => {
            const selected = id === mode;
            return (
              <button
                key={id}
                type="button"
                className="workflow-option"
                aria-pressed={selected}
                onClick={() => {
                  onSelect(id);
                  setOpen(false);
                }}
              >
                <span className={`workflow-opt-icon perm-${id}`}>
                  <Icon size={14} />
                </span>
                <span className="workflow-opt-body">
                  <span className="workflow-option-top">
                    <strong>{label}</strong>
                    {selected && <Check size={13} />}
                  </span>
                  <span className="workflow-option-desc">{hint}</span>
                </span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

const USAGE_CACHE_TTL_MS = 60_000;
const WORKSPACE_FILES_TTL_MS = 15_000;
const SKILLS_CACHE_TTL_MS = 30_000;

type SlashCandidate =
  | { kind: "compact"; key: string; command: string; label: string; description: string }
  | { kind: "skill_prefix"; key: string; command: string; label: string; description: string }
  | { kind: "skill"; key: string; skill: DiscoveredSkill };

function estimateTextTokens(text: string): number {
  if (!text) return 0;
  let cjk = 0;
  let other = 0;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (
      (code >= 0x4e00 && code <= 0x9fff) ||
      (code >= 0x3400 && code <= 0x4dbf) ||
      (code >= 0x3000 && code <= 0x303f) ||
      (code >= 0xff00 && code <= 0xffef)
    ) {
      cjk++;
    } else {
      other++;
    }
  }
  return Math.round(cjk * 1.2 + other / 4);
}

function formatCompactCount(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

function ContextRingPicker({
  session,
  autoCompact,
  running,
  onCompact,
}: {
  session: Session | null;
  autoCompact?: AutoCompactConfig;
  running: boolean;
  onCompact: () => void;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const dismiss = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const metrics = useMemo(() => {
    const charThreshold = autoCompact?.char_threshold ?? 500_000;
    const msgThreshold = autoCompact?.message_threshold ?? 120;
    if (!session) {
      return {
        pct: 0,
        ratio: 0,
        uncompactedChars: 0,
        uncompactedMsgs: 0,
        compactedCount: 0,
        summaryChars: 0,
        estTokens: 0,
        charThreshold,
        msgThreshold,
        canCompact: false,
      };
    }
    const compactedCount = Math.min(
      session.compacted_message_count ?? 0,
      session.messages.length,
    );
    const uncompacted = session.messages
      .slice(compactedCount)
      .filter((m) => m.author !== "system");
    let uncompactedChars = 0;
    let estTokens = estimateTextTokens(session.summary ?? "");
    for (const msg of uncompacted) {
      uncompactedChars += msg.content.length;
      estTokens += estimateTextTokens(msg.content);
    }
    const summaryChars = session.summary?.length ?? 0;
    const charRatio = charThreshold > 0 ? uncompactedChars / charThreshold : 0;
    const msgRatio = msgThreshold > 0 ? uncompacted.length / msgThreshold : 0;
    const ratio = Math.min(1, Math.max(charRatio, msgRatio));
    const canCompact =
      session.messages.length > 0 ||
      Object.keys(session.provider_threads ?? {}).length > 0;
    return {
      pct: Math.round(ratio * 100),
      ratio,
      uncompactedChars,
      uncompactedMsgs: uncompacted.length,
      compactedCount,
      summaryChars,
      estTokens,
      charThreshold,
      msgThreshold,
      canCompact,
    };
  }, [session, autoCompact]);

  const tone =
    metrics.pct >= 85 ? "low" : metrics.pct >= 60 ? "mid" : "ok";
  const radius = 6.2;
  const circumference = 2 * Math.PI * radius;
  const dashOffset =
    circumference * (1 - Math.max(metrics.ratio > 0 ? 0.04 : 0, metrics.ratio));
  const charPct =
    metrics.charThreshold > 0
      ? Math.min(100, (metrics.uncompactedChars / metrics.charThreshold) * 100)
      : 0;
  const msgPct =
    metrics.msgThreshold > 0
      ? Math.min(100, (metrics.uncompactedMsgs / metrics.msgThreshold) * 100)
      : 0;

  const tooltip = `${t.contextTitle} ${metrics.pct}% · ${t.contextTokensEst.replace(
    "{n}",
    formatCompactCount(metrics.estTokens),
  )} · ${metrics.uncompactedMsgs}/${metrics.msgThreshold}`;

  return (
    <div className="context-picker" ref={root}>
      <button
        type="button"
        className={`attach-button context-trigger tone-${tone}${open ? " active" : ""}`}
        disabled={!session}
        aria-expanded={open}
        aria-label={tooltip}
        title={tooltip}
        onClick={() => setOpen((v) => !v)}
      >
        <svg
          className="context-ring-svg"
          width="16"
          height="16"
          viewBox="0 0 16 16"
          aria-hidden="true"
        >
          <circle
            className="context-ring-track"
            cx="8"
            cy="8"
            r={radius}
            fill="none"
            strokeWidth="2"
          />
          <circle
            className={`context-ring-arc tone-${tone}`}
            cx="8"
            cy="8"
            r={radius}
            fill="none"
            strokeWidth="2"
            strokeLinecap="round"
            strokeDasharray={circumference}
            strokeDashoffset={dashOffset}
            transform="rotate(-90 8 8)"
          />
        </svg>
      </button>
      {open && session && (
        <div
          className="context-popover"
          role="dialog"
          aria-label={t.contextTitle}
        >
          <div className="context-popover-head">
            <span className="context-popover-title">
              <strong>{t.contextTitle}</strong>
              <span className="context-tokens-pill">
                {t.contextTokensEst.replace(
                  "{n}",
                  formatCompactCount(metrics.estTokens),
                )}
              </span>
            </span>
            <span className={`context-pct-badge tone-${tone}`}>
              {metrics.pct}%
            </span>
          </div>
          <div className="context-metrics">
            <div className="context-metric-row">
              <div className="context-metric-labels">
                <span>{t.contextChars}</span>
                <span className="context-metric-val">
                  {formatCompactCount(metrics.uncompactedChars)} /{" "}
                  {formatCompactCount(metrics.charThreshold)}
                </span>
              </div>
              <span className="usage-bar-track" aria-hidden="true">
                <span
                  className={`context-bar-fill tone-${tone}`}
                  style={{ width: `${charPct}%` }}
                />
              </span>
            </div>
            <div className="context-metric-row">
              <div className="context-metric-labels">
                <span>{t.contextMessages}</span>
                <span className="context-metric-val">
                  {metrics.uncompactedMsgs} / {metrics.msgThreshold}
                </span>
              </div>
              <span className="usage-bar-track" aria-hidden="true">
                <span
                  className={`context-bar-fill tone-${tone}`}
                  style={{ width: `${msgPct}%` }}
                />
              </span>
            </div>
          </div>
          {(metrics.compactedCount > 0 || metrics.summaryChars > 0) && (
            <div className="context-compacted-meta">
              {metrics.compactedCount > 0 && (
                <span>
                  {t.contextCompactedCount.replace(
                    "{n}",
                    String(metrics.compactedCount),
                  )}
                </span>
              )}
              {metrics.summaryChars > 0 && (
                <span>
                  {t.contextSummaryChars.replace(
                    "{n}",
                    formatCompactCount(metrics.summaryChars),
                  )}
                </span>
              )}
            </div>
          )}
          <button
            type="button"
            className="context-compact-btn"
            disabled={running || !metrics.canCompact}
            onClick={() => {
              setOpen(false);
              onCompact();
            }}
          >
            <Minimize2 size={13} />
            <span>{running ? t.contextRunning : t.contextCompactNow}</span>
          </button>
        </div>
      )}
    </div>
  );
}

function rankSkills(
  skills: DiscoveredSkill[],
  rawQuery: string,
  limit = 16,
): DiscoveredSkill[] {
  const query = rawQuery.trim().toLowerCase();
  if (!query) return skills.slice(0, limit);
  const scored: Array<{ skill: DiscoveredSkill; score: number }> = [];
  for (const skill of skills) {
    const name = skill.name.toLowerCase();
    const desc = skill.description.toLowerCase();
    let score: number | null = null;
    if (name === query) {
      score = 1200;
    } else if (name.startsWith(query)) {
      score = 950 - name.length * 0.5;
    } else {
      const idx = name.indexOf(query);
      if (idx >= 0) {
        score = 700 - idx * 2 - name.length * 0.2;
      } else {
        const fuzzy = fuzzySubsequenceScore(name, query);
        if (fuzzy !== null) {
          score = 400 + fuzzy;
        } else if (desc.includes(query)) {
          score = 220;
        }
      }
    }
    if (score !== null) {
      scored.push({ skill, score });
    }
  }
  scored.sort(
    (a, b) =>
      b.score - a.score ||
      a.skill.name.toLowerCase().localeCompare(b.skill.name.toLowerCase()),
  );
  return scored.slice(0, limit).map((item) => item.skill);
}

type MentionCandidate =
  | { kind: "agent"; key: string; tag: Provider | "all"; label: string }
  | { kind: "file"; key: string; path: string; name: string; dir: string };

const CODE_FILE_EXTS = new Set([
  "rs",
  "ts",
  "tsx",
  "js",
  "jsx",
  "kt",
  "kts",
  "swift",
  "m",
  "mm",
  "py",
  "go",
  "java",
  "c",
  "cc",
  "cpp",
  "h",
  "hpp",
  "vue",
  "svelte",
  "css",
  "scss",
  "html",
  "json",
  "toml",
  "yaml",
  "yml",
  "md",
  "sql",
  "sh",
  "xml",
  "gradle",
]);

function splitRelPath(relPath: string): { name: string; dir: string } {
  const slash = relPath.lastIndexOf("/");
  if (slash < 0) return { name: relPath, dir: "" };
  return { name: relPath.slice(slash + 1), dir: relPath.slice(0, slash) };
}

function fuzzySubsequenceScore(haystack: string, needle: string): number | null {
  let hi = 0;
  let first = -1;
  let last = -1;
  let consecutive = 0;
  for (let ni = 0; ni < needle.length; ni++) {
    const ch = needle[ni];
    const found = haystack.indexOf(ch, hi);
    if (found < 0) return null;
    if (first < 0) first = found;
    if (found === hi && ni > 0) consecutive++;
    last = found;
    hi = found + 1;
  }
  const span = last - first + 1;
  return consecutive * 8 - (span - needle.length) * 2 - first * 0.5;
}

function rankWorkspaceFiles(files: string[], rawQuery: string, limit = 12): MentionCandidate[] {
  const query = rawQuery.trim().toLowerCase();
  if (!files.length) return [];
  if (!query) {
    const scored = files.map((path) => {
      const { name, dir } = splitRelPath(path);
      const dot = name.lastIndexOf(".");
      const ext = dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
      const isCode = CODE_FILE_EXTS.has(ext) ? 100 : 0;
      const depth = dir ? dir.split("/").length : 0;
      const hiddenPenalty = path.startsWith(".") ? -50 : 0;
      return { path, name, dir, score: isCode + hiddenPenalty - depth * 6 };
    });
    scored.sort((a, b) => b.score - a.score || a.path.localeCompare(b.path));
    return scored.slice(0, limit).map(({ path, name, dir }) => ({
      kind: "file" as const,
      key: `file:${path}`,
      path,
      name,
      dir,
    }));
  }

  const matches: Array<{ path: string; name: string; dir: string; score: number }> = [];
  for (const path of files) {
    const { name, dir } = splitRelPath(path);
    const lowerName = name.toLowerCase();
    const lowerPath = path.toLowerCase();
    let score: number | null = null;
    if (lowerName === query) {
      score = 1200;
    } else if (lowerName.startsWith(query)) {
      score = 950 - lowerName.length * 0.5;
    } else {
      const nameIdx = lowerName.indexOf(query);
      if (nameIdx >= 0) {
        score = 720 - nameIdx * 2 - lowerName.length * 0.3;
      } else {
        const pathIdx = lowerPath.indexOf(query);
        if (pathIdx >= 0) {
          score = 520 - pathIdx - lowerPath.length * 0.15;
        } else {
          const baseFuzzy = fuzzySubsequenceScore(lowerName, query);
          if (baseFuzzy !== null) {
            score = 320 + baseFuzzy - lowerName.length * 0.2;
          } else {
            const pathFuzzy = fuzzySubsequenceScore(lowerPath, query);
            if (pathFuzzy !== null) {
              score = 160 + pathFuzzy - lowerPath.length * 0.1;
            }
          }
        }
      }
    }
    if (score !== null) {
      matches.push({ path, name, dir, score });
    }
  }
  matches.sort((a, b) => b.score - a.score || a.path.localeCompare(b.path));
  return matches.slice(0, limit).map(({ path, name, dir }) => ({
    kind: "file" as const,
    key: `file:${path}`,
    path,
    name,
    dir,
  }));
}

function formatResetCountdown(iso: string | null | undefined, nowMs: number): string {
  if (!iso) return "";
  const target = Date.parse(iso);
  if (!Number.isFinite(target)) return "";
  const diffSecs = Math.max(0, Math.floor((target - nowMs) / 1000));
  if (diffSecs < 60) return "<1m";
  if (diffSecs < 3600) return `${Math.floor(diffSecs / 60)}m`;
  if (diffSecs < 86_400) {
    const h = Math.floor(diffSecs / 3600);
    const m = Math.floor((diffSecs % 3600) / 60);
    return m > 0 ? `${h}h${m}m` : `${h}h`;
  }
  const d = Math.floor(diffSecs / 86_400);
  const h = Math.floor((diffSecs % 86_400) / 3600);
  return h > 0 ? `${d}d${h}h` : `${d}d`;
}

function formatResetExact(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(undefined, {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function formatCreditsBadge(credits: UsageCredits, unlimitedLabel: string): string {
  if (credits.label) return credits.label;
  if (credits.unlimited) return unlimitedLabel;
  if (typeof credits.balance === "number" && Number.isFinite(credits.balance)) {
    const bal = credits.balance;
    if (bal >= 1_000_000) return `${(bal / 1_000_000).toFixed(1)}M credits`;
    if (bal >= 1_000) return `${(bal / 1_000).toFixed(1)}k credits`;
    return `${Math.round(bal)} credits`;
  }
  return "";
}

function usageTone(remaining: number): "ok" | "mid" | "low" {
  if (remaining <= 15) return "low";
  if (remaining <= 40) return "mid";
  return "ok";
}

function shortenGroupLabel(name: string): string {
  return name
    .replace(/\bmodels\b/i, "")
    .replace(/\band\b/i, "&")
    .replace(/\s+/g, " ")
    .trim();
}

function UsagePicker({
  enabledProviders,
  refreshSignal,
}: {
  enabledProviders: Provider[];
  refreshSignal: number;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<ProviderUsage[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadingProviders, setLoadingProviders] = useState<Set<Provider>>(
    () => new Set(),
  );
  const [error, setError] = useState<string | null>(null);
  const [fetchedAt, setFetchedAt] = useState<number | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const root = useRef<HTMLDivElement>(null);
  const inFlight = useRef(false);
  const staleRef = useRef(true);
  const loadGenRef = useRef(0);

  const loadUsage = async (force: boolean) => {
    if (!desktop || inFlight.current) return;
    if (
      !force &&
      !staleRef.current &&
      fetchedAt &&
      Date.now() - fetchedAt < USAGE_CACHE_TTL_MS
    ) {
      return;
    }
    if (enabledProviders.length === 0) {
      setItems([]);
      staleRef.current = false;
      return;
    }
    inFlight.current = true;
    const gen = ++loadGenRef.current;
    const targetProviders = [...enabledProviders];
    setLoading(true);
    setLoadingProviders(new Set(targetProviders));
    setError(null);
    try {
      await Promise.all(
        targetProviders.map(async (provider) => {
          try {
            const result = await api.checkUsage(provider);
            if (loadGenRef.current !== gen) return;
            const entry = result[0];
            if (entry) {
              setItems((prev) => {
                const map = new Map<Provider, ProviderUsage>();
                for (const existing of prev ?? []) {
                  map.set(existing.provider, existing);
                }
                map.set(entry.provider, entry);
                return targetProviders
                  .map((p) => map.get(p))
                  .filter((v): v is ProviderUsage => Boolean(v));
              });
            }
          } catch (err) {
            if (loadGenRef.current !== gen) return;
            const fallback: ProviderUsage = {
              provider,
              status: "error",
              plan: null,
              groups: [],
              credits: null,
              note: String(err),
              checked_at: new Date().toISOString(),
            };
            setItems((prev) => {
              const map = new Map<Provider, ProviderUsage>();
              for (const existing of prev ?? []) {
                map.set(existing.provider, existing);
              }
              map.set(provider, fallback);
              return targetProviders
                .map((p) => map.get(p))
                .filter((v): v is ProviderUsage => Boolean(v));
            });
          } finally {
            if (loadGenRef.current === gen) {
              setLoadingProviders((prev) => {
                const next = new Set(prev);
                next.delete(provider);
                return next;
              });
            }
          }
        }),
      );
      if (loadGenRef.current === gen) {
        const ts = Date.now();
        setFetchedAt(ts);
        setNowMs(ts);
        staleRef.current = false;
      }
    } finally {
      if (loadGenRef.current === gen) {
        inFlight.current = false;
        setLoading(false);
        setLoadingProviders(new Set());
      }
    }
  };

  const enabledKey = enabledProviders.join(",");
  useEffect(() => {
    staleRef.current = true;
    if (open) {
      void loadUsage(true);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [refreshSignal, enabledKey]);

  useEffect(() => {
    if (!open) return;
    setNowMs(Date.now());
    void loadUsage(false);
    const timer = window.setInterval(() => setNowMs(Date.now()), 30_000);
    const dismiss = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", onKey);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", onKey);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const visibleItems = useMemo(() => {
    if (!items) return null;
    const enabledSet = new Set(enabledProviders);
    return items.filter((item) => enabledSet.has(item.provider));
  }, [items, enabledProviders]);

  const minRemaining = useMemo(() => {
    if (!visibleItems) return null;
    let min: number | null = null;
    for (const item of visibleItems) {
      if (item.status !== "ok") continue;
      for (const group of item.groups) {
        for (const bucket of group.buckets) {
          min = min === null ? bucket.remaining_percent : Math.min(min, bucket.remaining_percent);
        }
      }
    }
    return min;
  }, [visibleItems]);

  const dotSeverity =
    minRemaining === null ? null : minRemaining <= 10 ? "low" : minRemaining <= 25 ? "mid" : null;

  const triggerTooltip = useMemo(() => {
    if (!visibleItems || visibleItems.length === 0) return t.usageTitle;
    const parts: string[] = [];
    for (const item of visibleItems) {
      if (item.status !== "ok") continue;
      const primary = item.groups[0]?.buckets ?? [];
      if (primary.length > 0) {
        const summary = primary
          .slice(0, 2)
          .map((b) => `${b.label} ${Math.round(b.remaining_percent)}%`)
          .join(" / ");
        parts.push(`${names[item.provider]} ${summary}`);
      }
    }
    return parts.length > 0 ? `${t.usageTitle} · ${parts.join(" · ")}` : t.usageTitle;
  }, [visibleItems, t.usageTitle]);

  const updatedLabel = useMemo(() => {
    if (!fetchedAt) return "";
    const mins = Math.floor(Math.max(0, nowMs - fetchedAt) / 60_000);
    return mins < 1
      ? t.usageJustNow
      : t.usageMinutesAgo.replace("{n}", String(mins));
  }, [fetchedAt, nowMs, t]);

  return (
    <div className="usage-picker" ref={root}>
      <button
        type="button"
        className={`attach-button usage-trigger${open ? " active" : ""}${dotSeverity ? ` severity-${dotSeverity}` : ""}`}
        aria-expanded={open}
        aria-label={triggerTooltip}
        title={triggerTooltip}
        onClick={() => setOpen((v) => !v)}
      >
        <Gauge size={15} />
        {dotSeverity && (
          <i className={`usage-dot severity-${dotSeverity}`} aria-hidden="true" />
        )}
      </button>
      {open && (
        <div
          className="usage-popover"
          role="dialog"
          aria-label={t.usageTitle}
        >
          <div className="usage-popover-head">
            <span className="usage-popover-title">
              <Gauge size={13} />
              <strong>{t.usageTitle}</strong>
              <span className="usage-popover-unit">{t.usageRemaining}</span>
            </span>
            <span className="usage-popover-meta">
              {updatedLabel && <span className="usage-updated">{updatedLabel}</span>}
              <button
                type="button"
                className={`usage-refresh-btn${loading ? " spinning" : ""}`}
                disabled={loading}
                aria-label={t.usageRefresh}
                title={t.usageRefresh}
                onClick={() => void loadUsage(true)}
              >
                <RefreshCw size={12} />
              </button>
            </span>
          </div>
          {error && <div className="usage-empty">{error}</div>}
          {!error && enabledProviders.length === 0 && (
            <div className="usage-empty">{t.usageEmpty}</div>
          )}
          {!error && enabledProviders.length > 0 && loading && (!visibleItems || visibleItems.length === 0) && (
            <div className="usage-empty">{t.usageLoading}</div>
          )}
          {enabledProviders.length > 0 && visibleItems && visibleItems.length > 0 && (
            <div className="usage-cards">
              {enabledProviders.map((provider) => {
                const item = visibleItems.find((entry) => entry.provider === provider);
                if (!item) {
                  if (!loadingProviders.has(provider)) return null;
                  return (
                    <div className="usage-card" key={provider}>
                      <div className="usage-card-head">
                        <span className="usage-card-provider">
                          <ProviderMark provider={provider} />
                          <strong>{names[provider]}</strong>
                        </span>
                      </div>
                      <div className="usage-status-note">{t.usageLoading}</div>
                    </div>
                  );
                }
                const creditsText = item.credits
                  ? formatCreditsBadge(item.credits, t.usageUnlimited)
                  : "";
                return (
                  <div className="usage-card" key={item.provider}>
                    <div className="usage-card-head">
                      <span className="usage-card-provider">
                        <ProviderMark provider={item.provider} />
                        <strong>{names[item.provider]}</strong>
                        {item.plan && <span className="usage-plan-pill">{item.plan}</span>}
                      </span>
                      {creditsText && (
                        <span className="usage-credits">{creditsText}</span>
                      )}
                    </div>
                    {item.status !== "ok" ? (
                      <div className="usage-status-note">
                        {item.status === "not_logged_in"
                          ? t.usageNotLoggedIn
                          : item.note || t.usageUnavailable}
                      </div>
                    ) : (
                      <div className="usage-groups">
                        {item.groups.map((group, gIdx) => {
                          const compactSecondary =
                            item.groups.length > 1 &&
                            gIdx > 0 &&
                            group.buckets.every(
                              (b) => b.remaining_percent >= 99.5 && !b.reset_at,
                            );
                          if (compactSecondary) {
                            return (
                              <div className="usage-group-compact" key={group.name ?? gIdx}>
                                {group.name && (
                                  <span className="usage-group-compact-name">
                                    {shortenGroupLabel(group.name)}
                                  </span>
                                )}
                                <span className="usage-group-compact-values">
                                  {group.buckets
                                    .map((b) => `${b.label} ${Math.round(b.remaining_percent)}%`)
                                    .join(" · ")}
                                </span>
                              </div>
                            );
                          }
                          return (
                            <div className="usage-group" key={group.name ?? gIdx}>
                              {group.name && (
                                <div className="usage-group-name">{group.name}</div>
                              )}
                              {group.buckets.map((bucket) => {
                                const pct = Math.round(bucket.remaining_percent);
                                const tone = usageTone(bucket.remaining_percent);
                                const countdown = formatResetCountdown(bucket.reset_at, nowMs);
                                const exactReset = bucket.reset_at
                                  ? t.usageResetAt.replace(
                                      "{time}",
                                      formatResetExact(bucket.reset_at),
                                    )
                                  : undefined;
                                return (
                                  <div
                                    className="usage-row"
                                    key={bucket.label}
                                    title={exactReset}
                                  >
                                    <span className="usage-window">{bucket.label}</span>
                                    <span className="usage-bar-track" aria-hidden="true">
                                      <span
                                        className={`usage-bar-fill tone-${tone}`}
                                        style={{
                                          width: `${Math.max(0, Math.min(100, bucket.remaining_percent))}%`,
                                        }}
                                      />
                                    </span>
                                    <span className={`usage-pct tone-${tone}`}>{pct}%</span>
                                    <span className="usage-reset">
                                      {countdown || "—"}
                                    </span>
                                  </div>
                                );
                              })}
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function WorkflowPicker({
  presets,
  selectedId,
  disabled,
  onSelect,
}: {
  presets: Preset[];
  selectedId: string | null;
  disabled: boolean;
  onSelect: (id: string | null) => void;
}) {
  const t = useTranslations();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const dismiss = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const current = presets.find((p) => p.id === selectedId) ?? null;
  const currentLabel = current
    ? presetLabels(t, current.id, current.name, current.description).name
    : t.noWorkflow;

  return (
    <div className="workflow-picker" ref={root}>
      <button
        type="button"
        className={"workflow-trigger" + (current ? " active" : "")}
        disabled={disabled}
        aria-expanded={open}
        aria-label={`${t.workflowMode}: ${currentLabel}`}
        title={`${t.workflowMode}: ${currentLabel}`}
        onClick={() => setOpen((v) => !v)}
      >
        {current ? (
          <PresetIcon presetId={current.id} size={15} />
        ) : (
          <Workflow size={15} />
        )}
        {current && <i className="workflow-active-dot" aria-hidden="true" />}
      </button>
      {open && (
        <div
          className="workflow-popover"
          role="group"
          aria-label={t.workflowMode}
        >
          <button
            type="button"
            className="workflow-option"
            aria-pressed={selectedId === null}
            onClick={() => {
              onSelect(null);
              setOpen(false);
            }}
          >
            <span className="workflow-opt-icon">
              <MessageSquare size={14} />
            </span>
            <span className="workflow-opt-body">
              <span className="workflow-option-top">
                <strong>{t.noWorkflow}</strong>
                {selectedId === null && <Check size={13} />}
              </span>
              <span className="workflow-option-desc">{t.noWorkflowHint}</span>
            </span>
          </button>
          <div className="workflow-popover-divider" />
          {presets.map((item) => {
            const labels = presetLabels(
              t,
              item.id,
              item.name,
              item.description,
            );
            const selected = selectedId === item.id;
            return (
              <button
                key={item.id}
                type="button"
                className="workflow-option"
                aria-pressed={selected}
                onClick={() => {
                  onSelect(item.id);
                  setOpen(false);
                }}
              >
                <span className={`workflow-opt-icon preset-${item.id}`}>
                  <PresetIcon presetId={item.id} size={14} />
                </span>
                <span className="workflow-opt-body">
                  <span className="workflow-option-top">
                    <strong>{labels.name}</strong>
                    {selected && <Check size={13} />}
                  </span>
                  <span className="workflow-option-desc">
                    {labels.description}
                  </span>
                  <span className="workflow-option-stages">
                    {item.stages.map((stage) => (
                      <span key={stage.id} className="workflow-mini-stage">
                        {pipelineLabel(t, stage.name)}
                      </span>
                    ))}
                  </span>
                </span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

function ChoiceQuestionPanel({
  questions,
  interactive,
  selected,
  onChangeSelected,
  onInsert,
  onSubmit,
}: {
  questions: ChoiceQuestion[];
  interactive: boolean;
  selected: Record<number, number[]>;
  onChangeSelected: (next: Record<number, number[]>) => void;
  onInsert: (text: string, quote?: boolean) => void;
  onSubmit: (text: string) => void;
}) {
  const t = useTranslations();

  if (!questions.length) return null;

  const isSingleInstant =
    questions.length === 1 && !questions[0].multi_select;

  function toggleOption(qIdx: number, optIdx: number, multi: boolean) {
    const current = selected[qIdx] ?? [];
    if (multi) {
      const next = current.includes(optIdx)
        ? current.filter((i) => i !== optIdx)
        : [...current, optIdx].sort((a, b) => a - b);
      onChangeSelected({ ...selected, [qIdx]: next });
      return;
    }
    onChangeSelected({
      ...selected,
      [qIdx]: current[0] === optIdx ? [] : [optIdx],
    });
  }

  function buildCombinedReply(): string {
    const parts: string[] = [];
    questions.forEach((q, qIdx) => {
      const indices = selected[qIdx] ?? [];
      if (!indices.length) return;
      const chosen = indices
        .map((idx) => q.options[idx])
        .filter(Boolean)
        .map(formatOptionReply);
      if (!chosen.length) return;
      if (questions.length > 1 && q.question) {
        parts.push(`${q.question}\n- ${chosen.join("\n- ")}`);
      } else {
        parts.push(chosen.join("；"));
      }
    });
    return parts.join("\n\n");
  }

  const totalSelected = Object.values(selected).reduce(
    (sum, list) => sum + list.length,
    0,
  );

  if (!interactive) {
    return (
      <div className="quick-choices readonly">
        {questions.map((q, qIdx) => (
          <div className="quick-choice-group" key={qIdx}>
            {(q.question || q.multi_select) && (
              <div className="quick-choice-question">
                {q.question && <span>{q.question}</span>}
                {q.multi_select && (
                  <span className="quick-choice-multi-badge">
                    {t.multiSelectBadge}
                  </span>
                )}
              </div>
            )}
            <div className="quick-choice-chips">
              {q.options.map((opt, oIdx) => (
                <span className="quick-choice-chip" key={oIdx}>
                  {opt.label}
                </span>
              ))}
            </div>
          </div>
        ))}
      </div>
    );
  }

  return (
    <div
      className="quick-choices"
      role="group"
      aria-label={t.quickReplyOption}
    >
      {questions.map((q, qIdx) => {
        const multi = Boolean(q.multi_select);
        const picked = selected[qIdx] ?? [];
        return (
          <div className="quick-choice-group" key={qIdx}>
            {(q.question || multi) && (
              <div className="quick-choice-question">
                {q.question && <span>{q.question}</span>}
                {multi && (
                  <span className="quick-choice-multi-badge">
                    {t.multiSelectBadge}
                  </span>
                )}
              </div>
            )}
            {q.options.map((opt, oIdx) => {
              const isPicked = picked.includes(oIdx);
              const replyValue = formatOptionReply(opt);
              return (
                <div
                  key={`${qIdx}-${oIdx}`}
                  className={
                    "quick-choice-row" +
                    (opt.recommended ? " recommended" : "") +
                    (isPicked ? " selected" : "")
                  }
                  role={multi ? "checkbox" : "button"}
                  aria-checked={multi ? isPicked : undefined}
                  aria-pressed={!multi && !isSingleInstant ? isPicked : undefined}
                  tabIndex={0}
                  title={t.quickReplyOption}
                  onClick={() => {
                    if (isSingleInstant) {
                      onSubmit(replyValue);
                    } else {
                      toggleOption(qIdx, oIdx, multi);
                    }
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault();
                      if (isSingleInstant) {
                        onSubmit(replyValue);
                      } else {
                        toggleOption(qIdx, oIdx, multi);
                      }
                    }
                  }}
                >
                  <span
                    className={
                      "quick-choice-num" + (multi ? " checkbox" : "")
                    }
                  >
                    {multi ? (
                      isPicked ? (
                        <Check size={12} />
                      ) : null
                    ) : isPicked ? (
                      <Check size={12} />
                    ) : (
                      oIdx + 1
                    )}
                  </span>
                  <span className="quick-choice-body">
                    <span className="quick-choice-title">
                      <strong>{opt.label}</strong>
                      {opt.recommended && (
                        <span
                          className="quick-choice-rec"
                          title={t.recommended}
                          aria-label={t.recommended}
                        >
                          <Sparkles size={11} />
                        </span>
                      )}
                    </span>
                    {opt.detail && <small>{opt.detail}</small>}
                  </span>
                  <span className="quick-choice-actions">
                    <button
                      type="button"
                      className="icon-button quick-choice-edit"
                      title={t.editOptionInInput}
                      aria-label={t.editOptionInInput}
                      onClick={(event) => {
                        event.stopPropagation();
                        onInsert(replyValue, false);
                      }}
                    >
                      <Pencil size={12} />
                    </button>
                    {isSingleInstant && (
                      <span className="quick-choice-send" aria-hidden="true">
                        <ArrowUp size={13} />
                      </span>
                    )}
                  </span>
                </div>
              );
            })}
          </div>
        );
      })}
      {!isSingleInstant && totalSelected > 0 && (
        <div className="quick-choices-footer">
          <button
            type="button"
            className="icon-button"
            title={t.editOptionInInput}
            aria-label={t.editOptionInInput}
            onClick={() => {
              const text = buildCombinedReply();
              if (text) onInsert(text, false);
            }}
          >
            <Pencil size={13} />
          </button>
          <button
            type="button"
            className="primary quick-choices-submit"
            title={t.send}
            aria-label={t.send}
            onClick={() => {
              const text = buildCombinedReply();
              if (text) {
                onChangeSelected({});
                onSubmit(text);
              }
            }}
          >
            <span>{totalSelected}</span>
            <ArrowUp size={14} />
          </button>
        </div>
      )}
    </div>
  );
}

interface ConversationTurn {
  id: string;
  index: number;
  preview: string;
  createdAt: string;
  replyCount: number;
  providers: Provider[];
  substantial: boolean;
}

function summarizeTurnPreview(message: Message): string {
  const cleaned = message.content
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/!\[[^\]]*\]\([^)\n]+\)/g, " ")
    .replace(/\[([^\]]+)\]\([^)\n]+\)/g, "$1")
    .replace(/^\s*#+\s*/gm, "")
    .replace(/\s+/g, " ")
    .trim();
  if (cleaned) {
    return cleaned.length > 96 ? cleaned.slice(0, 96) + "…" : cleaned;
  }
  const att = message.attachments?.[0]?.name;
  return att ? `[${att}]` : "…";
}

function buildConversationTurns(messages: Message[]): ConversationTurn[] {
  const turns: ConversationTurn[] = [];
  let current: {
    id: string;
    preview: string;
    createdAt: string;
    replyCount: number;
    providers: Provider[];
    totalChars: number;
  } | null = null;

  for (const msg of messages) {
    if (msg.author === "system") continue;
    if (msg.author === "user" || !current) {
      if (current) {
        turns.push({
          id: current.id,
          index: turns.length + 1,
          preview: current.preview,
          createdAt: current.createdAt,
          replyCount: current.replyCount,
          providers: current.providers,
          substantial: current.replyCount >= 2 || current.totalChars >= 1200,
        });
      }
      current = {
        id: msg.id,
        preview: summarizeTurnPreview(msg),
        createdAt: msg.created_at,
        replyCount: msg.author === "user" ? 0 : 1,
        providers:
          typeof msg.author === "object" ? [msg.author.agent] : [],
        totalChars: msg.content.length + (msg.thinking?.length ?? 0),
      };
    } else if (typeof msg.author === "object") {
      current.replyCount += 1;
      current.totalChars += msg.content.length + (msg.thinking?.length ?? 0);
      if (!current.providers.includes(msg.author.agent)) {
        current.providers.push(msg.author.agent);
      }
    }
  }
  if (current) {
    turns.push({
      id: current.id,
      index: turns.length + 1,
      preview: current.preview,
      createdAt: current.createdAt,
      replyCount: current.replyCount,
      providers: current.providers,
      substantial: current.replyCount >= 2 || current.totalChars >= 1200,
    });
  }
  return turns;
}

function formatTurnClock(iso: string): string {
  const ts = Date.parse(iso);
  if (!Number.isFinite(ts)) return "";
  const d = new Date(ts);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}

type TurnTimelineRailHandle = {
  setActiveTurnId: (id: string) => void;
};

const TurnTimelineRail = memo(
  forwardRef<
    TurnTimelineRailHandle,
    {
      turns: ConversationTurn[];
      onJump: (messageId: string) => void;
    }
  >(function TurnTimelineRail({ turns, onJump }, ref) {
    const t = useTranslations();
    const [activeTurnId, setActiveTurnId] = useState("");
    const [hovered, setHovered] = useState<{
      turn: ConversationTurn;
      top: number;
    } | null>(null);
    const railRef = useRef<HTMLDivElement>(null);

    useImperativeHandle(
      ref,
      () => ({
        setActiveTurnId(id: string) {
          setActiveTurnId((prev) => (prev === id ? prev : id));
        },
      }),
      [],
    );

    useEffect(() => {
      setHovered(null);
    }, [turns.length]);

    if (turns.length < 2) return null;

    const activeId = activeTurnId || turns[turns.length - 1]?.id || "";
    const compact = turns.length > 26;

    return (
      <nav
        ref={railRef}
        className={"turn-rail" + (compact ? " compact" : "")}
        aria-label={t.turnTimeline}
        onMouseLeave={() => setHovered(null)}
      >
        <div className="turn-rail-track">
          {turns.map((turn) => {
            const isActive = turn.id === activeId;
            const isHovered = hovered?.turn.id === turn.id;
            return (
              <button
                key={turn.id}
                type="button"
                className={
                  "turn-rail-item" +
                  (turn.substantial ? " pill" : " dot") +
                  (isActive ? " active" : "") +
                  (isHovered ? " hovered" : "")
                }
                aria-label={`#${turn.index} ${turn.preview}`}
                aria-current={isActive ? "step" : undefined}
                onMouseEnter={(event) => {
                  const railRect = railRef.current?.getBoundingClientRect();
                  const btnRect = event.currentTarget.getBoundingClientRect();
                  const relTop = railRect
                    ? btnRect.top + btnRect.height / 2 - railRect.top
                    : 0;
                  setHovered({ turn, top: relTop });
                }}
                onFocus={(event) => {
                  const railRect = railRef.current?.getBoundingClientRect();
                  const btnRect = event.currentTarget.getBoundingClientRect();
                  const relTop = railRect
                    ? btnRect.top + btnRect.height / 2 - railRect.top
                    : 0;
                  setHovered({ turn, top: relTop });
                }}
                onBlur={() => setHovered(null)}
                onClick={() => onJump(turn.id)}
              >
                <span className="turn-rail-mark" aria-hidden="true" />
              </button>
            );
          })}
        </div>
        {hovered && (
          <div
            className="turn-rail-popover"
            role="tooltip"
            style={{
              top: `${Math.max(24, hovered.top)}px`,
            }}
          >
            <div className="turn-rail-popover-head">
              <span className="turn-rail-index">#{hovered.turn.index}</span>
              {formatTurnClock(hovered.turn.createdAt) && (
                <span className="turn-rail-clock">
                  {formatTurnClock(hovered.turn.createdAt)}
                </span>
              )}
              {hovered.turn.providers.length > 0 && (
                <span className="turn-rail-providers">
                  {hovered.turn.providers.map((p) => (
                    <i key={p} className={`turn-rail-prov-dot ${p}`} />
                  ))}
                </span>
              )}
              {hovered.turn.replyCount > 0 && (
                <span className="turn-rail-replies">
                  {hovered.turn.replyCount} {t.turnReplies}
                </span>
              )}
            </div>
            <p className="turn-rail-popover-text">{hovered.turn.preview}</p>
          </div>
        )}
      </nav>
    );
  }),
);

type ScrollBottomButtonHandle = {
  setVisible: (visible: boolean) => void;
};

const ScrollBottomButton = memo(
  forwardRef<
    ScrollBottomButtonHandle,
    {
      activeRunning: boolean;
      onClick: () => void;
    }
  >(function ScrollBottomButton({ activeRunning, onClick }, ref) {
    const t = useTranslations();
    const [visible, setVisible] = useState(false);

    useImperativeHandle(
      ref,
      () => ({
        setVisible(next: boolean) {
          setVisible((prev) => (prev === next ? prev : next));
        },
      }),
      [],
    );

    return (
      <button
        type="button"
        className={
          "scroll-bottom-btn" +
          (visible ? " visible" : "") +
          (activeRunning ? " streaming-below" : "")
        }
        title={t.scrollToBottom}
        aria-label={t.scrollToBottom}
        aria-hidden={!visible}
        tabIndex={visible ? 0 : -1}
        onClick={onClick}
      >
        <ArrowDown size={16} />
      </button>
    );
  }),
);

const MessageCard = memo(function MessageCard({
  message,
  isLatest = false,
  choiceSelection,
  onChangeChoiceSelection,
  onInsert,
  onOpenCli,
  onSelectChoice,
}: {
  message: Message;
  isLatest?: boolean;
  choiceSelection?: Record<number, number[]>;
  onChangeChoiceSelection?: (
    messageId: string,
    next: Record<number, number[]>,
  ) => void;
  onInsert: (text: string, quote?: boolean) => void;
  onOpenCli?: (provider: Provider) => void;
  onSelectChoice?: (value: string) => void;
}) {
  const t = useTranslations();
  const language = useContext(LanguageContext);
  const workspacePath = useContext(WorkspacePathContext);
  const provider =
    typeof message.author === "object" ? message.author.agent : null;
  const structuredQuestions = message.questions ?? [];
  const linkedImages = useMemo(
    () => extractLinkedImagePaths(message.content, workspacePath),
    [message.content, workspacePath],
  );
  const imageAttachments = useMemo(
    () => (message.attachments ?? []).filter((a) => a.is_image),
    [message.attachments],
  );
  const fileAttachments = useMemo(
    () => (message.attachments ?? []).filter((a) => !a.is_image),
    [message.attachments],
  );
  const localizedRole = message.role
    ? message.role === "Lead" && language === "zh"
      ? "主控"
      : pipelineLabel(t, message.role)
    : null;
  return (
    <article
      data-message-id={message.id}
      className={
        "message " +
        (provider ?? message.author) +
        (message.delegated_by ? " delegated" : "")
      }
    >
      <header>
        {provider ? (
          <span
            className="message-avatar-wrap"
            title={names[provider]}
            aria-label={names[provider]}
          >
            <ProviderMark provider={provider} />
          </span>
        ) : (
          <span
            className="provider-mark"
            title={message.author === "user" ? t.you : t.pipeline}
            aria-label={message.author === "user" ? t.you : t.pipeline}
          >
            {message.author === "user" ? (
              <User size={14} />
            ) : (
              <Workflow size={15} />
            )}
          </span>
        )}
        {localizedRole && (
          <span
            className="role-badge"
            title={
              message.delegated_by
                ? `${names[message.delegated_by]} → ${localizedRole}`
                : localizedRole
            }
          >
            {message.delegated_by && (
              <>
                <ProviderIcon provider={message.delegated_by} size={11} />
                <CornerDownRight size={10} />
              </>
            )}
            <span>{localizedRole}</span>
          </span>
        )}
        <time dateTime={message.created_at}>
          {time(message.created_at, language)}
        </time>
        {message.latency_ms !== null && (
          <span className="latency">{formatDuration(message.latency_ms)}</span>
        )}
        {(message.content.trim() || (provider && onOpenCli)) && (
          <span className="message-actions">
            {provider && onOpenCli && (
              <button
                type="button"
                className="copy icon-only compact"
                title={`${t.openCli} · ${names[provider]}`}
                aria-label={`${t.openCli} · ${names[provider]}`}
                onClick={() => onOpenCli(provider)}
              >
                <Terminal size={13} />
              </button>
            )}
            {message.content.trim() && (
              <>
                <CopyButton
                  text={message.content}
                  title={t.copyMessage}
                  compact
                />
                <button
                  type="button"
                  className="copy icon-only compact"
                  title={t.quoteToInput}
                  aria-label={t.quoteToInput}
                  onClick={() => onInsert(message.content, true)}
                >
                  <Quote size={13} />
                </button>
              </>
            )}
          </span>
        )}
      </header>
      {message.thinking && (
        <ActivityTrace
          content={message.thinking}
          defaultOpen={!message.content.trim()}
        />
      )}
      {message.content.trim() ? (
        <Markdown content={message.content} />
      ) : (
        <p className="muted empty-reply">{t.emptyReply}</p>
      )}
      {linkedImages.length > 0 && (
        <div className="message-image-gallery">
          {linkedImages.map((img) => (
            <MarkdownImage
              key={img.src}
              src={img.src}
              alt={img.label}
              workspacePath={workspacePath}
              compact
              optional
            />
          ))}
        </div>
      )}
      {imageAttachments.length > 0 && (
        <div className="message-image-gallery">
          {imageAttachments.map((attachment) => (
            <MarkdownImage
              key={attachment.id}
              src={attachment.path}
              alt={attachment.name}
              workspacePath={workspacePath}
              compact
            />
          ))}
        </div>
      )}
      {fileAttachments.length > 0 && (
        <div className="attachment-list">
          {fileAttachments.map((attachment) => (
            <AttachmentChip key={attachment.id} attachment={attachment} />
          ))}
        </div>
      )}
      {structuredQuestions.length > 0 && onSelectChoice && (
        <ChoiceQuestionPanel
          questions={structuredQuestions}
          interactive={Boolean(isLatest)}
          selected={choiceSelection ?? {}}
          onChangeSelected={(next) =>
            onChangeChoiceSelection?.(message.id, next)
          }
          onInsert={onInsert}
          onSubmit={onSelectChoice}
        />
      )}
    </article>
  );
});

const EMPTY_MESSAGES: Message[] = [];

const MessageList = memo(function MessageList({
  messages,
  choiceSelections,
  onChangeChoiceSelection,
  onInsert,
  onOpenCli,
  onSelectChoice,
}: {
  messages: Message[];
  choiceSelections: Record<string, Record<number, number[]>>;
  onChangeChoiceSelection: (
    messageId: string,
    next: Record<number, number[]>,
  ) => void;
  onInsert: (text: string, quote?: boolean) => void;
  onOpenCli: (provider: Provider) => void;
  onSelectChoice: (value: string) => void;
}) {
  let lastUserIndex = -1;
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i].author === "user") {
      lastUserIndex = i;
      break;
    }
  }
  return (
    <>
      {messages.map((message, index) => (
        <MessageCard
          key={message.id}
          message={message}
          isLatest={index > lastUserIndex && message.author !== "system"}
          choiceSelection={choiceSelections[message.id]}
          onChangeChoiceSelection={onChangeChoiceSelection}
          onInsert={onInsert}
          onOpenCli={onOpenCli}
          onSelectChoice={onSelectChoice}
        />
      ))}
    </>
  );
});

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
  const titlebarRef = useRef<HTMLElement | null>(null);
  const [sessions, setSessions] = useState<Session[]>([]);
  const [sessionSearchOpen, setSessionSearchOpen] = useState(false);
  const [sessionQuery, setSessionQuery] = useState("");
  const sessionSearchInputRef = useRef<HTMLInputElement | null>(null);
  const [ragModal, setRagModal] = useState<{
    open: boolean;
    query: string;
    autoRun: boolean;
  }>({ open: false, query: "", autoRun: false });
  const [pendingJump, setPendingJump] = useState<{
    sessionId: string;
    messageId: string;
  } | null>(null);
  const [chatFindOpen, setChatFindOpen] = useState(false);
  const [chatFindQuery, setChatFindQuery] = useState("");
  const [chatFindIndex, setChatFindIndex] = useState(0);
  const [chatFindTotal, setChatFindTotal] = useState(0);
  const chatFindInputRef = useRef<HTMLInputElement | null>(null);
  const chatFindRangesRef = useRef<Range[]>([]);
  const turnRailRef = useRef<TurnTimelineRailHandle | null>(null);
  const scrollBottomRef = useRef<ScrollBottomButtonHandle | null>(null);
  const turnElementsRef = useRef<Array<{ id: string; el: HTMLElement }>>([]);
  const lastScrolledSessionIdRef = useRef<string>("");
  const scrollSyncRafRef = useRef<number | null>(null);
  const turnFlashTimerRef = useRef<number | null>(null);
  const [regeneratingTitleIds, setRegeneratingTitleIds] = useState<
    Record<string, boolean>
  >({});
  const [clockNowMs, setClockNowMs] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setClockNowMs(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  useEffect(() => {
    if (sessionSearchOpen) {
      sessionSearchInputRef.current?.focus();
    }
  }, [sessionSearchOpen]);
  const [activeId, setActiveId] = useState("");
  const [usageVersion, setUsageVersion] = useState(0);
  const [voiceState, setVoiceState] = useState<"idle" | "starting" | "listening">("idle");
  const [voiceLevel, setVoiceLevel] = useState(0);
  const voiceSessionRef = useRef<{ sessionId: string; baseDraft: string } | null>(null);
  const voiceStringsRef = useRef(t);
  voiceStringsRef.current = t;
  const [workspaceFiles, setWorkspaceFiles] = useState<string[]>([]);
  const workspaceFilesCacheRef = useRef<
    Record<string, { files: string[]; fetchedAt: number }>
  >({});
  const mentionListRef = useRef<HTMLDivElement>(null);
  const [skills, setSkills] = useState<DiscoveredSkill[]>([]);
  const skillsCacheRef = useRef<
    Record<string, { skills: DiscoveredSkill[]; fetchedAt: number }>
  >({});
  const [dismissedSlash, setDismissedSlash] = useState(false);
  const [slashIndex, setSlashIndex] = useState(0);
  const slashListRef = useRef<HTMLDivElement>(null);
  const [choiceSelections, setChoiceSelections] = useState<
    Record<string, Record<number, number[]>>
  >({});
  const [inspector, setInspector] = useState(true);
  const [previewRequest, setPreviewRequest] = useState<{
    path: string;
    seq: number;
  } | null>(null);
  const [sidechatRequest, setSidechatRequest] = useState<{
    text: string;
    seq: number;
  } | null>(null);
  const [sidechatStreams, setSidechatStreams] = useState<
    Record<string, SidechatStream | null>
  >({});
  const [sidechatRunning, setSidechatRunning] = useState<
    Record<string, boolean>
  >({});
  const sidechatRunningRef = useRef<Record<string, boolean>>({});
  sidechatRunningRef.current = sidechatRunning;
  const [sidechatErrors, setSidechatErrors] = useState<Record<string, string>>(
    {},
  );
  const [sidechatWatchEnabled, setSidechatWatchEnabled] = useState<
    Record<string, boolean>
  >({});
  const [sidechatWatching, setSidechatWatching] = useState<
    Record<string, boolean>
  >({});
  const sidechatWatchingRef = useRef<Record<string, boolean>>({});
  sidechatWatchingRef.current = sidechatWatching;
  const [lastSidechatProvider, setLastSidechatProvider] =
    useState<Provider | null>(() => {
      try {
        return loadSavedSidechatProvider(
          localStorage.getItem(SIDECHAT_LAST_PROVIDER_STORAGE_KEY),
        );
      } catch {
        return null;
      }
    });
  const rememberSidechatProvider = useCallback((provider: Provider | null) => {
    setLastSidechatProvider(provider);
    try {
      if (provider) {
        localStorage.setItem(SIDECHAT_LAST_PROVIDER_STORAGE_KEY, provider);
      } else {
        localStorage.removeItem(SIDECHAT_LAST_PROVIDER_STORAGE_KEY);
      }
    } catch {
      /* ignore */
    }
  }, []);
  const sidechatWatchLastRef = useRef<
    Record<
      string,
      { msgCount: number; lastMsgId: string; liveChars: number; lastRunAt: number }
    >
  >({});
  const sidechatWatchTimerRef = useRef<number | null>(null);
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    try {
      return loadSavedSidebarWidth(
        localStorage.getItem(SIDEBAR_WIDTH_STORAGE_KEY),
      );
    } catch {
      return SIDEBAR_DEFAULT_WIDTH;
    }
  });
  const sidebarCompact = isCompactSidebarWidth(sidebarWidth);
  const [inspectorWidth, setInspectorWidth] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem("agentdance:inspector-width"));
      if (Number.isFinite(saved) && saved >= 300 && saved <= 1100) return saved;
    } catch {
      /* ignore */
    }
    return 420;
  });
  const [settings, setSettings] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [runningSessions, setRunningSessions] = useState<
    Record<string, Operation>
  >({});
  const runningRef = useRef<Record<string, Operation>>({});
  const [pendingSteers, setPendingSteers] = useState<
    Record<string, PendingSteer[]>
  >({});
  const [steerMenuId, setSteerMenuId] = useState<string | null>(null);
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    selection: string;
    messageText: string | null;
    filePath: string | null;
  } | null>(null);
  const [openWithOpen, setOpenWithOpen] = useState(false);
  const [openWithInfo, setOpenWithInfo] = useState<FileOpenWithInfo | null>(
    null,
  );
  const [openWithLoading, setOpenWithLoading] = useState(false);
  const [openWithSetDefault, setOpenWithSetDefault] = useState(true);
  const [openWithQuery, setOpenWithQuery] = useState("");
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
  const [presetsBySession, setPresetsBySession] = useState<
    Record<string, string | null>
  >({});
  const selectedPresetId = presetsBySession[activeId] ?? null;
  const setSelectedPresetId = (id: string | null) =>
    setPresetsBySession((current) => ({ ...current, [activeId]: id }));

  const timeline = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const composer = useRef<HTMLTextAreaElement>(null);

  const config = bootstrap?.config;
  const [projectOpen, setProjectOpen] = useState(false);
  const [renamingProject, setRenamingProject] = useState<string | null>(null);
  const [deletingProject, setDeletingProject] = useState<string | null>(null);
  const [projectName, setProjectName] = useState("");
  const [syncingProjects, setSyncingProjects] = useState(false);
  const projectSwitcher = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!projectOpen) {
      setDeletingProject(null);
      setRenamingProject(null);
      return;
    }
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
  const workspaceNameMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const w of config?.workspaces ?? []) {
      map.set(w.path, w.name);
    }
    return map;
  }, [config?.workspaces]);
  const sortedAllSessions = useMemo(
    () => [...sessions].sort(compareSessionsByActivity),
    [sessions],
  );
  const visibleSessions = useMemo(() => {
    return project
      ? sortedAllSessions.filter(
          (session) => session.workspace_path === project.path,
        )
      : sortedAllSessions;
  }, [project, sortedAllSessions]);
  const sidebarSearchBuckets = useMemo(() => {
    if (!sessionQuery.trim()) return null;
    return rankSessionsByRelevance(sortedAllSessions, sessionQuery, {
      activeWorkspacePath: project?.path ?? null,
      workspaceNames: workspaceNameMap,
      includeCrossProject: true,
    });
  }, [sortedAllSessions, sessionQuery, project?.path, workspaceNameMap]);
  const sidebarHitsById = useMemo(() => {
    const map = new Map<string, RankedSessionHit>();
    if (!sidebarSearchBuckets) return map;
    for (const h of sidebarSearchBuckets.primary) map.set(h.session.id, h);
    for (const h of sidebarSearchBuckets.crossProject) map.set(h.session.id, h);
    return map;
  }, [sidebarSearchBuckets]);
  const filteredSessions = useMemo(() => {
    if (!sidebarSearchBuckets) return visibleSessions;
    return sidebarSearchBuckets.primary.map((h) => h.session);
  }, [sidebarSearchBuckets, visibleSessions]);
  const crossProjectSearchHits = sidebarSearchBuckets?.crossProject ?? [];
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
  const activePendingSteers = pendingSteers[activeId] ?? [];
  const activeProgress = progress[activeId];

  useEffect(() => {
    if (!steerMenuId) return;
    const dismiss = () => setSteerMenuId(null);
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setSteerMenuId(null);
    };
    window.addEventListener("pointerdown", dismiss);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", dismiss);
      window.removeEventListener("keydown", onKey);
    };
  }, [steerMenuId]);

  useEffect(() => {
    if (!contextMenu) return;
    const dismiss = () => setContextMenu(null);
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setContextMenu(null);
    };
    window.addEventListener("pointerdown", dismiss);
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", dismiss);
    return () => {
      window.removeEventListener("pointerdown", dismiss);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", dismiss);
    };
  }, [contextMenu]);

  useEffect(() => {
    setOpenWithOpen(false);
    setOpenWithSetDefault(true);
    setOpenWithQuery("");
    setOpenWithInfo(null);
    const target = contextMenu?.filePath;
    if (!desktop || !target) {
      setOpenWithLoading(false);
      return;
    }
    let cancelled = false;
    setOpenWithLoading(true);
    void api
      .listOpenWithApps(target, active?.workspace_path)
      .then((info) => {
        if (!cancelled) setOpenWithInfo(info);
      })
      .catch(() => {
        if (!cancelled) setOpenWithInfo(null);
      })
      .finally(() => {
        if (!cancelled) setOpenWithLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [contextMenu?.filePath, active?.workspace_path]);

  function openFileWithChoice(
    targetPath: string,
    appPath: string | null,
    setAsDefault: boolean,
  ) {
    setContextMenu(null);
    void api
      .openFileWithApp(targetPath, active?.workspace_path, appPath, setAsDefault)
      .then((updatedConfig) => {
        setBootstrap((current) =>
          current ? { ...current, config: updatedConfig } : current,
        );
      })
      .catch((error) => setError(explain(error)));
  }

  function chooseOtherAppForFile(targetPath: string, setAsDefault: boolean) {
    setContextMenu(null);
    void api
      .pickOpenWithApp(t.openWithChooseApp)
      .then((picked) => {
        if (!picked) return;
        return api
          .openFileWithApp(
            targetPath,
            active?.workspace_path,
            picked,
            setAsDefault,
          )
          .then((updatedConfig) => {
            setBootstrap((current) =>
              current ? { ...current, config: updatedConfig } : current,
            );
          });
      })
      .catch((error) => setError(explain(error)));
  }

  function startSidebarResize(event: React.PointerEvent<HTMLDivElement>) {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = sidebarWidth;
    document.body.classList.add("resizing-sidebar");
    const onMove = (moveEvent: PointerEvent) => {
      const next = clampSidebarWidth(
        startWidth + (moveEvent.clientX - startX),
        window.innerWidth,
      );
      setSidebarWidth(next);
    };
    const onUp = (upEvent: PointerEvent) => {
      document.body.classList.remove("resizing-sidebar");
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      const finalWidth = clampSidebarWidth(
        startWidth + (upEvent.clientX - startX),
        window.innerWidth,
      );
      setSidebarWidth(finalWidth);
      try {
        localStorage.setItem(SIDEBAR_WIDTH_STORAGE_KEY, String(finalWidth));
      } catch {
        /* ignore */
      }
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  function resetSidebarWidth() {
    const next =
      sidebarCompact || sidebarWidth !== SIDEBAR_DEFAULT_WIDTH
        ? SIDEBAR_DEFAULT_WIDTH
        : SIDEBAR_COMPACT_WIDTH;
    setSidebarWidth(next);
    try {
      localStorage.setItem(SIDEBAR_WIDTH_STORAGE_KEY, String(next));
    } catch {
      /* ignore */
    }
  }

  function expandSidebar() {
    if (!sidebarCompact) return;
    setSidebarWidth(SIDEBAR_DEFAULT_WIDTH);
    try {
      localStorage.setItem(
        SIDEBAR_WIDTH_STORAGE_KEY,
        String(SIDEBAR_DEFAULT_WIDTH),
      );
    } catch {
      /* ignore */
    }
  }

  function startInspectorResize(event: React.PointerEvent<HTMLDivElement>) {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = inspectorWidth;
    document.body.classList.add("resizing-inspector");
    const onMove = (moveEvent: PointerEvent) => {
      const max = Math.max(460, Math.floor(window.innerWidth * 0.72));
      const next = Math.max(300, Math.min(max, startWidth + (startX - moveEvent.clientX)));
      setInspectorWidth(next);
    };
    const onUp = (upEvent: PointerEvent) => {
      document.body.classList.remove("resizing-inspector");
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      const max = Math.max(460, Math.floor(window.innerWidth * 0.72));
      const finalWidth = Math.max(
        300,
        Math.min(max, startWidth + (startX - upEvent.clientX)),
      );
      try {
        localStorage.setItem("agentdance:inspector-width", String(finalWidth));
      } catch {
        /* ignore */
      }
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  function resetInspectorWidth() {
    setInspectorWidth(420);
    try {
      localStorage.setItem("agentdance:inspector-width", "420");
    } catch {
      /* ignore */
    }
  }

  function insertIntoComposer(text: string, quote = false) {
    if (!active) return;
    const cleaned = text.trim();
    if (!cleaned) return;
    const formatted = quote
      ? cleaned
          .split(/\r?\n/)
          .map((line) => `> ${line}`)
          .join("\n") + "\n\n"
      : text;
    const field = composer.current;
    setDraftsBySession((current) => {
      const existing = current[active.id] ?? "";
      if (field && document.activeElement === field) {
        const start = field.selectionStart;
        const end = field.selectionEnd;
        return {
          ...current,
          [active.id]: existing.slice(0, start) + formatted + existing.slice(end),
        };
      }
      const sep = existing && !existing.endsWith("\n") && !existing.endsWith(" ") ? "\n" : "";
      return {
        ...current,
        [active.id]: existing + sep + formatted,
      };
    });
    requestAnimationFrame(() => {
      const el = composer.current;
      if (el) {
        el.focus();
        el.setSelectionRange(el.value.length, el.value.length);
      }
    });
  }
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
        compareSessionsByActivity,
      );
    });
  }

  function combineVoiceDraft(base: string, spoken: string) {
    const clean = spoken.trim();
    if (!clean) return base;
    if (!base) return clean;
    if (/\s$/.test(base)) return base + clean;
    if (/[A-Za-z0-9]$/.test(base) && /^[A-Za-z0-9]/.test(clean)) {
      return `${base} ${clean}`;
    }
    return base + clean;
  }

  useEffect(() => {
    if (!desktop) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void api
      .onVoiceEvent((event) => {
        if (disposed) return;
        const strings = voiceStringsRef.current;
        if (event.kind === "started") {
          setVoiceState("listening");
          setVoiceLevel(0);
          return;
        }
        if (event.kind === "level") {
          setVoiceLevel(event.level);
          return;
        }
        if (event.kind === "partial" || event.kind === "final") {
          const ctx = voiceSessionRef.current;
          if (!ctx) return;
          const next = combineVoiceDraft(ctx.baseDraft, event.text ?? "");
          setDraftsBySession((current) => ({ ...current, [ctx.sessionId]: next }));
          if (event.kind === "final") {
            composer.current?.focus();
          }
          return;
        }
        if (event.kind === "stopped") {
          voiceSessionRef.current = null;
          setVoiceState("idle");
          setVoiceLevel(0);
          return;
        }
        if (event.kind === "error") {
          voiceSessionRef.current = null;
          setVoiceState("idle");
          setVoiceLevel(0);
          const code = event.text ?? "";
          if (code === "microphone_denied") {
            setError(strings.voiceMicDenied);
          } else if (code === "speech_denied") {
            setError(strings.voiceSpeechDenied);
          } else if (code === "no_microphone") {
            setError(strings.voiceNoMic);
          } else if (code === "recognizer_unavailable") {
            setError(strings.voiceUnavailable);
          } else if (code) {
            setError(code);
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      });
    return () => {
      disposed = true;
      unlisten?.();
      if (voiceSessionRef.current) {
        voiceSessionRef.current = null;
        void api.cancelVoiceInput();
      }
    };
  }, []);

  useEffect(() => {
    const ctx = voiceSessionRef.current;
    if (ctx && ctx.sessionId !== activeId) {
      void api.stopVoiceInput();
    }
  }, [activeId]);

  function toggleVoiceInput() {
    if (!desktop || !active) return;
    if (voiceState !== "idle") {
      void api.stopVoiceInput();
      return;
    }
    setError("");
    voiceSessionRef.current = { sessionId: active.id, baseDraft: draft };
    setVoiceState("starting");
    setVoiceLevel(0);
    const locale = language === "zh" ? "zh-CN" : "en-US";
    void api.startVoiceInput(locale).catch((err) => {
      voiceSessionRef.current = null;
      setVoiceState("idle");
      setVoiceLevel(0);
      setError(explain(err));
    });
  }

  function cancelVoiceInput() {
    const ctx = voiceSessionRef.current;
    voiceSessionRef.current = null;
    setVoiceState("idle");
    setVoiceLevel(0);
    if (ctx) {
      setDraftsBySession((current) => ({
        ...current,
        [ctx.sessionId]: ctx.baseDraft,
      }));
    }
    if (desktop) {
      void api.cancelVoiceInput();
    }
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
        if (event.type === "steer_queue_updated") {
          setPendingSteers((current) => ({
            ...current,
            [sessionId]: event.pending,
          }));
          return;
        }
        if (event.type === "message_added" || event.type === "artifact_added") {
          setSessions((current) => {
            let changed = false;
            const next = current.map((session) => {
              if (session.id !== sessionId) return session;
              if (event.type === "message_added") {
                if (
                  session.messages.some((item) => item.id === event.message.id)
                ) {
                  return session;
                }
                changed = true;
                return {
                  ...session,
                  messages: [...session.messages, event.message],
                  updated_at:
                    event.message.created_at > session.updated_at
                      ? event.message.created_at
                      : session.updated_at,
                };
              }
              if (
                session.artifacts.some((item) => item.id === event.artifact.id)
              ) {
                return session;
              }
              changed = true;
              return {
                ...session,
                artifacts: [...session.artifacts, event.artifact],
              };
            });
            return changed && event.type === "message_added"
              ? next.sort(compareSessionsByActivity)
              : next;
          });
          return;
        }
        if (sessionId.startsWith("sidechat:")) {
          const targetId = sessionId.slice("sidechat:".length);
          if (!sidechatRunningRef.current[targetId]) return;
          setSidechatStreams((current) => {
            const existing = current[targetId] ?? null;
            if (event.type === "agent_started") {
              return {
                ...current,
                [targetId]: {
                  provider: event.provider,
                  text: "",
                  thinking: "",
                  started: new Date().toISOString(),
                  startedMs: Date.now(),
                },
              };
            }
            if (event.type === "agent_finished") {
              return { ...current, [targetId]: null };
            }
            if (!existing || existing.provider !== event.provider) {
              return current;
            }
            return {
              ...current,
              [targetId]:
                event.type === "agent_thinking"
                  ? { ...existing, thinking: existing.thinking + event.chunk }
                  : event.type === "agent_stream_reset"
                    ? { ...existing, text: "" }
                    : { ...existing, text: existing.text + event.chunk },
            };
          });
          if (event.type === "agent_finished") {
            setUsageVersion((v) => v + 1);
          }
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
        if (event.type === "agent_finished") {
          setUsageVersion((v) => v + 1);
        }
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
    const pane = timeline.current;
    if (!pane || !follow.current) return;
    const isSessionSwitch = lastScrolledSessionIdRef.current !== activeId;
    lastScrolledSessionIdRef.current = activeId;
    if (isSessionSwitch || Boolean(activeStreams?.length)) {
      pane.scrollTop = pane.scrollHeight;
      if (isSessionSwitch) {
        // Re-align once after content-visibility lays out the bottom messages.
        const raf = window.requestAnimationFrame(() => {
          if (timeline.current && follow.current) {
            timeline.current.scrollTop = timeline.current.scrollHeight;
          }
        });
        return () => window.cancelAnimationFrame(raf);
      }
      return;
    }
    pane.scrollTo({
      top: pane.scrollHeight,
      behavior: "smooth",
    });
  }, [activeId, active?.messages, activeStreams, activeProgress]);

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
    setSidechatRequest(null);
    setPreviewRequest(null);
    setCaret(null);
    setDismissedMention(true);
    setError("");
    // Running sessions already receive live events; a snapshot can lag behind them.
    if (id && !runningRef.current[id])
      void api
        .getSession(id)
        .then((session) => {
          if (!runningRef.current[id]) putSession(session);
        })
        .catch((error) => setError(explain(error)));
  }

  function createSession(
    initialDraft = "",
    initialPresetId: string | null = null,
  ) {
    if (!bootstrap) return;
    void change(async () => {
      const titles = new Set(sessions.map((session) => session.title));
      let number = 1;
      while (titles.has(t.sessionName + " " + number)) number++;
      const session = await api.createSession(
        t.sessionName + " " + number,
        project?.path ?? null,
      );
      putSession(session);
      selectSession(session.id);
      setDraftsBySession((current) => ({
        ...current,
        [session.id]: initialDraft,
      }));
      if (initialPresetId) {
        setPresetsBySession((current) => ({
          ...current,
          [session.id]: initialPresetId,
        }));
      }
      if (initialDraft || initialPresetId)
        requestAnimationFrame(() => composer.current?.focus());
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

  function startBoardTurn(
    sessionId: string,
    content: string,
    attachmentsToSend: PendingAttachment[],
  ) {
    void runSession({ sessionId }, async () => {
      try {
        putSession(
          await api.postBoardMessage(
            sessionId,
            content,
            attachmentsToSend.map(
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
              attachmentsToSend.some(
                (attachment) => attachment.id === file.id,
              ),
            ),
          );
          if (!posted) addAttachments(sessionId, attachmentsToSend);
        }
        throw error;
      } finally {
        setStreams((current) => ({ ...current, [sessionId]: [] }));
        setPendingSteers((current) => ({ ...current, [sessionId]: [] }));
      }
    });
  }

  function startBoardWorkflow(
    sessionId: string,
    presetId: string,
    content: string,
    attachmentsToSend: PendingAttachment[],
  ) {
    void runSession(
      { sessionId, presetId, goal: content },
      async () => {
        setProgress((current) => ({
          ...current,
          [sessionId]: {
            presetId,
            status: "running",
            startedMs: Date.now(),
            stageStartedMs: Date.now(),
            output: {},
          },
        }));
        try {
          putSession(
            await api.runBoardWorkflow(
              sessionId,
              presetId,
              content,
              attachmentsToSend.map(
                ({ preview_url: _preview, ...attachment }) => attachment,
              ),
            ),
          );
          setProgress((current) => {
            const next = { ...current };
            delete next[sessionId];
            return next;
          });
        } catch (error) {
          const session = await api.getSession(sessionId).catch(() => undefined);
          if (session) {
            putSession(session);
            const posted = session.messages.some((message) =>
              message.attachments?.some((file) =>
                attachmentsToSend.some(
                  (attachment) => attachment.id === file.id,
                ),
              ),
            );
            if (!posted) addAttachments(sessionId, attachmentsToSend);
          }
          setProgress((current) => {
            const next = { ...current };
            delete next[sessionId];
            return next;
          });
          throw error;
        } finally {
          setStreams((current) => ({ ...current, [sessionId]: [] }));
          setPendingSteers((current) => ({ ...current, [sessionId]: [] }));
        }
      },
    );
  }

  function compactActiveSession() {
    if (!active || runningRef.current[active.id]) return;
    const session = active;
    if (
      !session.messages.length &&
      !Object.keys(session.provider_threads ?? {}).length
    ) {
      return;
    }
    void runSession({ sessionId: session.id }, async () => {
      const updated = await api.compactSession(session.id);
      putSession(updated);
    });
  }

  function send(interruptNow = false) {
    if (voiceState !== "idle") {
      voiceSessionRef.current = null;
      setVoiceState("idle");
      setVoiceLevel(0);
      if (desktop) void api.cancelVoiceInput();
    }
    const content = draft.trim();
    if (
      active &&
      !pendingAttachments.length &&
      (content.toLowerCase() === "/compact" ||
        content.toLowerCase() === "/compat")
    ) {
      setDraft("");
      setCaret(null);
      compactActiveSession();
      return;
    }
    if (
      !active ||
      (!content && !pendingAttachments.length) ||
      attachmentJob.current
    )
      return;
    const sessionId = active.id;
    const attachmentsToSend = pendingAttachments;
    const presetToRun = presetsBySession[sessionId] ?? null;
    follow.current = true;
    setDraft("");
    setCaret(null);
    setAttachmentsBySession((current) => ({ ...current, [sessionId]: [] }));

    if (runningRef.current[sessionId]) {
      void change(async () => {
        try {
          const result = await api.steerSessionMessage(
            sessionId,
            content,
            attachmentsToSend.map(
              ({ preview_url: _preview, ...attachment }) => attachment,
            ),
            interruptNow,
          );
          if (result.status === "not_running") {
            if (presetToRun) {
              setPresetsBySession((current) => ({
                ...current,
                [sessionId]: null,
              }));
              startBoardWorkflow(
                sessionId,
                presetToRun,
                content,
                attachmentsToSend,
              );
            } else {
              startBoardTurn(sessionId, content, attachmentsToSend);
            }
          }
        } catch (error) {
          setDraftsBySession((current) => ({
            ...current,
            [sessionId]: current[sessionId] ? current[sessionId] : content,
          }));
          if (attachmentsToSend.length)
            addAttachments(sessionId, attachmentsToSend);
          throw error;
        }
      });
      return;
    }

    if (presetToRun) {
      setPresetsBySession((current) => ({ ...current, [sessionId]: null }));
      startBoardWorkflow(sessionId, presetToRun, content, attachmentsToSend);
      return;
    }

    startBoardTurn(sessionId, content, attachmentsToSend);
  }

  function sendQuickReply(replyText: string) {
    const content = replyText.trim();
    if (!active || !content) return;
    const sessionId = active.id;
    follow.current = true;
    if (runningRef.current[sessionId]) {
      void change(async () => {
        const result = await api.steerSessionMessage(
          sessionId,
          content,
          [],
          false,
        );
        if (result.status === "not_running") {
          startBoardTurn(sessionId, content, []);
        }
      });
      return;
    }
    startBoardTurn(sessionId, content, []);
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

  function mention(tag: string, replaceToken = false) {
    const field = composer.current;
    if (!field) return;
    const start =
      replaceToken && mentionToken
        ? field.selectionStart - mentionToken[1].length - 1
        : field.selectionStart;
    const end = replaceToken
      ? field.selectionEnd +
        (draft.slice(field.selectionEnd).match(/^[^\s@]*/)?.[0].length ?? 0)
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

  function triggerAtMention() {
    const field = composer.current;
    if (!field) return;
    const start = field.selectionStart ?? draft.length;
    const end = field.selectionEnd ?? start;
    const prefix = start && !/\s/.test(draft[start - 1]) ? " " : "";
    const insert = `${prefix}@`;
    const nextCaret = start + insert.length;
    setDraft(draft.slice(0, start) + insert + draft.slice(end));
    setDismissedMention(false);
    setMentionIndex(0);
    setCaret(nextCaret);
    requestAnimationFrame(() => {
      field.focus();
      field.setSelectionRange(nextCaret, nextCaret);
    });
  }

  function applySlashCandidate(candidate: SlashCandidate) {
    const field = composer.current;
    if (!field || !slashToken) return;
    const start = field.selectionStart - slashToken[1].length - 1;
    const end =
      field.selectionEnd +
      (draft.slice(field.selectionEnd).match(/^[^\s/]*/)?.[0].length ?? 0);
    const before = draft.slice(0, start);
    const after = draft.slice(end);

    if (candidate.kind === "compact") {
      if (!before.trim() && !after.trim()) {
        setDraft("");
        setCaret(null);
        setDismissedSlash(true);
        compactActiveSession();
        return;
      }
      const insert = "/compat ";
      const nextCaret = start + insert.length;
      setDraft(before + insert + after);
      setCaret(null);
      setDismissedSlash(true);
      requestAnimationFrame(() => {
        field.focus();
        field.setSelectionRange(nextCaret, nextCaret);
      });
      return;
    }

    if (candidate.kind === "skill_prefix") {
      const insert = "/skill:";
      const nextCaret = start + insert.length;
      setDraft(before + insert + after);
      setDismissedSlash(false);
      setSlashIndex(0);
      setCaret(nextCaret);
      requestAnimationFrame(() => {
        field.focus();
        field.setSelectionRange(nextCaret, nextCaret);
      });
      return;
    }

    const insert = `/skill:${candidate.skill.name} `;
    const nextCaret = start + insert.length;
    setDraft(before + insert + after);
    setCaret(null);
    setDismissedSlash(true);
    requestAnimationFrame(() => {
      field.focus();
      field.setSelectionRange(nextCaret, nextCaret);
    });
  }

  const theme = config?.theme ?? "system";
  const ThemeIcon =
    theme === "system" ? Monitor : theme === "light" ? Sun : Moon;
  const enabledProviders = providerKinds.filter(
    (p) => bootstrap?.config.providers[p]?.enabled === true,
  );
  const effectiveLeadProvider =
    enabledProviders.find((p) => p === bootstrap?.config.lead_provider) ??
    enabledProviders[0] ??
    null;
  const activeSidechatProvider = resolveSidechatProvider({
    lastUsedProvider: lastSidechatProvider,
    sessionMessages: active?.sidechat_messages,
    enabledProviders,
    effectiveLead: effectiveLeadProvider,
  });
  const mentionToken =
    caret === null || dismissedMention
      ? null
      : draft.slice(0, caret).match(/(?:^|\s)@([^\s@]*)$/);
  const activeWorkspacePath = active?.workspace_path ?? "";
  const mentionOpen = Boolean(mentionToken && active);
  useEffect(() => {
    if (!desktop || !activeWorkspacePath) {
      setWorkspaceFiles([]);
      return;
    }
    const cached = workspaceFilesCacheRef.current[activeWorkspacePath];
    if (cached) {
      setWorkspaceFiles(cached.files);
      if (Date.now() - cached.fetchedAt < WORKSPACE_FILES_TTL_MS) {
        return;
      }
    } else {
      setWorkspaceFiles([]);
    }
    let cancelled = false;
    void api
      .listWorkspaceFiles(activeWorkspacePath)
      .then((files) => {
        if (cancelled) return;
        workspaceFilesCacheRef.current[activeWorkspacePath] = {
          files,
          fetchedAt: Date.now(),
        };
        setWorkspaceFiles(files);
      })
      .catch(() => {
        /* ignore non-fatal listing errors */
      });
    return () => {
      cancelled = true;
    };
  }, [activeWorkspacePath, mentionOpen]);

  const mentionCandidates: MentionCandidate[] = useMemo(() => {
    if (!mentionToken || !active) return [];
    const query = mentionToken[1].toLowerCase();
    const agentMatches: MentionCandidate[] = [
      ...enabledProviders,
      ...(enabledProviders.length >= 2 ? ["all" as const] : []),
    ]
      .map((tag) => ({
        kind: "agent" as const,
        key: `agent:${tag}`,
        tag,
        label:
          tag === "all"
            ? t.allAgents
            : tag === "gemini" &&
                config?.providers.gemini?.binary.split(/[\\/]/).pop() === "agy"
              ? "Antigravity"
              : names[tag],
      }))
      .filter(
        ({ tag, label }) =>
          !query ||
          tag.includes(query) ||
          label.toLowerCase().includes(query),
      );
    const fileMatches = rankWorkspaceFiles(workspaceFiles, query, 12);
    return [...agentMatches, ...fileMatches];
  }, [mentionToken, active, enabledProviders, t.allAgents, config, workspaceFiles]);

  const highlightedMention = mentionCandidates.length
    ? mentionIndex % mentionCandidates.length
    : 0;

  useEffect(() => {
    if (!mentionCandidates.length) return;
    const container = mentionListRef.current;
    if (!container) return;
    const selected = container.querySelector<HTMLElement>(
      '[aria-selected="true"]',
    );
    selected?.scrollIntoView({ block: "nearest" });
  }, [highlightedMention, mentionCandidates.length]);

  const slashToken =
    caret === null || dismissedSlash || mentionToken
      ? null
      : draft.slice(0, caret).match(/(?:^|\s)\/([^\s/]*)$/);
  const slashOpen = Boolean(slashToken && active);

  useEffect(() => {
    if (!desktop || !activeWorkspacePath) {
      setSkills([]);
      return;
    }
    const cached = skillsCacheRef.current[activeWorkspacePath];
    if (cached) {
      setSkills(cached.skills);
      if (Date.now() - cached.fetchedAt < SKILLS_CACHE_TTL_MS) {
        return;
      }
    }
    let cancelled = false;
    void api
      .listSkills(activeWorkspacePath)
      .then((list) => {
        if (cancelled) return;
        skillsCacheRef.current[activeWorkspacePath] = {
          skills: list,
          fetchedAt: Date.now(),
        };
        setSkills(list);
      })
      .catch(() => {
        /* ignore non-fatal skill discovery errors */
      });
    return () => {
      cancelled = true;
    };
  }, [activeWorkspacePath, slashOpen]);

  const slashCandidates: SlashCandidate[] = useMemo(() => {
    if (!slashToken || !active) return [];
    const rawQuery = slashToken[1];
    const query = rawQuery.toLowerCase();
    if (query.startsWith("skill:")) {
      const skillQuery = rawQuery.slice("skill:".length);
      return rankSkills(skills, skillQuery, 16).map((skill) => ({
        kind: "skill" as const,
        key: `skill:${skill.name}`,
        skill,
      }));
    }
    const items: SlashCandidate[] = [];
    if (
      !query ||
      "compact".startsWith(query) ||
      "compat".startsWith(query) ||
      "压缩".includes(query)
    ) {
      items.push({
        kind: "compact",
        key: "cmd:compact",
        command: "/compat",
        label: "/compat",
        description: t.slashCompactDesc,
      });
    }
    if (!query || "skill:".startsWith(query) || "技能".includes(query)) {
      items.push({
        kind: "skill_prefix",
        key: "cmd:skill",
        command: "/skill:",
        label: "/skill:",
        description: t.slashSkillDesc,
      });
    }
    if (query) {
      for (const skill of rankSkills(skills, rawQuery, 10)) {
        items.push({
          kind: "skill",
          key: `skill:${skill.name}`,
          skill,
        });
      }
    }
    return items;
  }, [slashToken, active, skills, t.slashCompactDesc, t.slashSkillDesc]);

  const highlightedSlash = slashCandidates.length
    ? slashIndex % slashCandidates.length
    : 0;

  useEffect(() => {
    if (!slashCandidates.length) return;
    const container = slashListRef.current;
    if (!container) return;
    const selected = container.querySelector<HTMLElement>(
      '[aria-selected="true"]',
    );
    selected?.scrollIntoView({ block: "nearest" });
  }, [highlightedSlash, slashCandidates.length]);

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
  const effectiveLead =
    enabledProviders.find((p) => p === bootstrap?.config.lead_provider) ??
    enabledProviders[0];
  const effectivePresets = (bootstrap?.presets ?? []).map((p) => ({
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
  }));
  const activePreset =
    effectivePresets.find((p) => p.id === selectedPresetId) ?? null;
  const runningWorkflowPreset =
    activeProgress?.status === "running"
      ? (effectivePresets.find((p) => p.id === activeProgress.presetId) ?? null)
      : null;

  useEffect(() => {
    const el = titlebarRef.current;
    if (!el) return;
    let downX = 0;
    let downY = 0;
    let armed = false;

    const isInteractive = (target: EventTarget | null): boolean => {
      if (!(target instanceof HTMLElement)) return false;
      return Boolean(
        target.closest(
          "button, a, input, select, textarea, label, [role='button'], .titlebar-actions",
        ),
      );
    };

    const onMouseDown = (event: MouseEvent) => {
      if (
        event.button !== 0 ||
        event.detail !== 2 ||
        isInteractive(event.target)
      ) {
        armed = false;
        return;
      }
      downX = event.clientX;
      downY = event.clientY;
      armed = true;
      event.preventDefault();
      event.stopPropagation();
    };

    const onMouseUp = (event: MouseEvent) => {
      if (
        event.button !== 0 ||
        event.detail !== 2 ||
        isInteractive(event.target)
      ) {
        armed = false;
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      const moved =
        Math.abs(event.clientX - downX) > 4 ||
        Math.abs(event.clientY - downY) > 4;
      if (armed && !moved) {
        void api.toggleSmartMaximize();
      }
      armed = false;
    };

    el.addEventListener("mousedown", onMouseDown);
    el.addEventListener("mouseup", onMouseUp);
    return () => {
      el.removeEventListener("mousedown", onMouseDown);
      el.removeEventListener("mouseup", onMouseUp);
    };
  }, []);

  function clearChatFindHighlights() {
    const cssApi = (
      globalThis as unknown as {
        CSS?: {
          highlights?: {
            set(name: string, h: unknown): void;
            delete(name: string): boolean;
          };
        };
      }
    ).CSS?.highlights;
    cssApi?.delete("session-find-match");
    cssApi?.delete("session-find-active");
    timeline.current
      ?.querySelectorAll(".chat-find-active-msg")
      .forEach((node) => node.classList.remove("chat-find-active-msg"));
  }

  function applyActiveChatFindMatch(index: number, shouldScroll: boolean) {
    const ranges = chatFindRangesRef.current;
    const cssApi = (
      globalThis as unknown as {
        CSS?: {
          highlights?: {
            set(name: string, h: unknown): void;
            delete(name: string): boolean;
          };
        };
        Highlight?: new (...ranges: Range[]) => unknown;
      }
    ).CSS?.highlights;
    const HighlightCtor = (
      globalThis as unknown as {
        Highlight?: new (...ranges: Range[]) => unknown;
      }
    ).Highlight;

    timeline.current
      ?.querySelectorAll(".chat-find-active-msg")
      .forEach((node) => node.classList.remove("chat-find-active-msg"));

    if (!ranges.length || index < 0 || index >= ranges.length) {
      cssApi?.delete("session-find-active");
      return;
    }

    const activeRange = ranges[index];
    if (cssApi && HighlightCtor) {
      try {
        cssApi.set("session-find-active", new HighlightCtor(activeRange));
      } catch {
        // Ignore stale range errors if DOM changed mid-frame.
      }
    }

    const startEl =
      activeRange.startContainer instanceof Element
        ? activeRange.startContainer
        : activeRange.startContainer.parentElement;
    const article = startEl?.closest<HTMLElement>("article[data-message-id]");
    article?.classList.add("chat-find-active-msg");

    if (shouldScroll && timeline.current) {
      const container = timeline.current;
      const rangeRect = activeRange.getBoundingClientRect();
      const containerRect = container.getBoundingClientRect();
      if (rangeRect.height > 0 || rangeRect.width > 0) {
        const targetTop =
          container.scrollTop +
          (rangeRect.top - containerRect.top) -
          container.clientHeight * 0.38;
        follow.current = false;
        container.scrollTo({
          top: Math.max(0, targetTop),
          behavior: "smooth",
        });
      } else {
        follow.current = false;
        article?.scrollIntoView({ behavior: "smooth", block: "center" });
      }
    }
  }

  function openChatFind() {
    if (!active) return;
    setChatFindOpen(true);
    requestAnimationFrame(() => {
      const input = chatFindInputRef.current;
      if (input) {
        input.focus();
        input.select();
      }
    });
  }

  function closeChatFind() {
    setChatFindOpen(false);
    chatFindRangesRef.current = [];
    setChatFindTotal(0);
    setChatFindIndex(0);
    clearChatFindHighlights();
  }

  function stepChatFind(delta: 1 | -1) {
    const total = chatFindRangesRef.current.length;
    if (!total) return;
    const next = (chatFindIndex + delta + total) % total;
    setChatFindIndex(next);
    applyActiveChatFindMatch(next, true);
  }

  const mergeSidechatSession = useCallback((updated: Session) => {
    setSessions((current) =>
      current.map((s) =>
        s.id === updated.id
          ? {
              ...s,
              sidechat_messages: updated.sidechat_messages ?? [],
              sidechat_threads: updated.sidechat_threads ?? {},
            }
          : s,
      ),
    );
  }, []);

  const openSidechat = useCallback((quotedText = "") => {
    setInspector(true);
    setSidechatRequest((prev) => ({
      text: quotedText,
      seq: (prev?.seq ?? 0) + 1,
    }));
  }, []);

  const sendSidechatMessage = useCallback(
    async (
      sessionId: string,
      content: string,
      provider: Provider | null,
      includeMainContext: boolean,
    ) => {
      if (!desktop || sidechatRunningRef.current[sessionId]) return;
      if (sidechatWatchTimerRef.current !== null) {
        window.clearTimeout(sidechatWatchTimerRef.current);
        sidechatWatchTimerRef.current = null;
      }
      if (sidechatWatchingRef.current[sessionId]) {
        void api.cancelSidechatWatch(sessionId);
      }
      const optimisticUser: Message = {
        id: `side-pending-${Date.now()}`,
        author: "user",
        content,
        thinking: null,
        mentions: [],
        latency_ms: null,
        created_at: new Date().toISOString(),
      };
      setSidechatErrors((current) => ({ ...current, [sessionId]: "" }));
      setSidechatRunning((current) => ({ ...current, [sessionId]: true }));
      sidechatRunningRef.current = {
        ...sidechatRunningRef.current,
        [sessionId]: true,
      };
      setSessions((current) =>
        current.map((s) =>
          s.id === sessionId
            ? {
                ...s,
                sidechat_messages: [
                  ...(s.sidechat_messages ?? []),
                  optimisticUser,
                ],
              }
            : s,
        ),
      );
      if (provider) {
        rememberSidechatProvider(provider);
      }
      try {
        const updated = await api.postSidechatMessage(
          sessionId,
          content,
          provider,
          includeMainContext,
        );
        mergeSidechatSession(updated);
        const repliedBy = extractLastSidechatAgentProvider(
          updated.sidechat_messages ?? [],
        );
        if (repliedBy) {
          rememberSidechatProvider(repliedBy);
        }
      } catch (err) {
        const fresh = await api.getSession(sessionId).catch(() => null);
        if (fresh) {
          mergeSidechatSession(fresh);
        }
        const msg = explain(err);
        if (!/cancel/i.test(msg)) {
          setSidechatErrors((current) => ({ ...current, [sessionId]: msg }));
        }
      } finally {
        setSidechatStreams((current) => ({ ...current, [sessionId]: null }));
        setSidechatRunning((current) => {
          const next = { ...current };
          delete next[sessionId];
          return next;
        });
        const nextRef = { ...sidechatRunningRef.current };
        delete nextRef[sessionId];
        sidechatRunningRef.current = nextRef;
      }
    },
    [mergeSidechatSession, rememberSidechatProvider],
  );

  const cancelSidechat = useCallback((sessionId: string) => {
    if (!desktop) return;
    void api.cancelSidechatRun(sessionId);
  }, []);

  const clearSidechat = useCallback(
    async (sessionId: string) => {
      if (!desktop || sidechatRunningRef.current[sessionId]) return;
      setSidechatErrors((current) => ({ ...current, [sessionId]: "" }));
      try {
        const updated = await api.clearSidechat(sessionId);
        mergeSidechatSession(updated);
        delete sidechatWatchLastRef.current[sessionId];
      } catch (err) {
        setSidechatErrors((current) => ({
          ...current,
          [sessionId]: explain(err),
        }));
      }
    },
    [mergeSidechatSession],
  );

  const toggleSidechatWatch = useCallback((sessionId: string) => {
    setSidechatWatchEnabled((current) => {
      const next = !current[sessionId];
      if (!next) {
        if (sidechatWatchTimerRef.current !== null) {
          window.clearTimeout(sidechatWatchTimerRef.current);
          sidechatWatchTimerRef.current = null;
        }
        if (desktop) void api.cancelSidechatWatch(sessionId);
      } else {
        delete sidechatWatchLastRef.current[sessionId];
      }
      return { ...current, [sessionId]: next };
    });
  }, []);

  const runSidechatWatchDigest = useCallback(
    async (
      sessionId: string,
      provider: Provider | null,
      liveStreamsSnapshot: Array<{
        provider: Provider;
        role: string | null;
        thinking: string;
        text: string;
      }>,
      marker: { msgCount: number; lastMsgId: string; liveChars: number },
    ) => {
      if (
        !desktop ||
        sidechatRunningRef.current[sessionId] ||
        sidechatWatchingRef.current[sessionId]
      ) {
        return;
      }
      sidechatWatchLastRef.current[sessionId] = {
        ...marker,
        lastRunAt: Date.now(),
      };
      setSidechatWatching((current) => ({ ...current, [sessionId]: true }));
      sidechatWatchingRef.current = {
        ...sidechatWatchingRef.current,
        [sessionId]: true,
      };
      if (provider) {
        rememberSidechatProvider(provider);
      }
      try {
        const updated = await api.summarizeSidechatWatch(
          sessionId,
          provider,
          liveStreamsSnapshot,
        );
        if (updated) {
          mergeSidechatSession(updated);
          const summarizedBy = extractLastSidechatAgentProvider(
            updated.sidechat_messages ?? [],
          );
          if (summarizedBy) {
            rememberSidechatProvider(summarizedBy);
          }
        }
      } catch {
        // Silent ignore for cancelled or transient background live digests.
      } finally {
        setSidechatWatching((current) => {
          const next = { ...current };
          delete next[sessionId];
          return next;
        });
        const nextRef = { ...sidechatWatchingRef.current };
        delete nextRef[sessionId];
        sidechatWatchingRef.current = nextRef;
      }
    },
    [mergeSidechatSession, rememberSidechatProvider],
  );

  const activeMainMsgCount = useMemo(
    () =>
      (active?.messages ?? []).filter((m) => m.author !== "system").length,
    [active?.messages],
  );
  const activeLastMainMsgId = active?.messages.at(-1)?.id ?? "";
  const activeLiveChars = useMemo(
    () =>
      (activeStreams ?? []).reduce(
        (sum, s) => sum + s.thinking.length + s.text.length,
        0,
      ),
    [activeStreams],
  );
  const activeStreamsRef = useRef(activeStreams);
  activeStreamsRef.current = activeStreams;

  useEffect(() => {
    const sessionId = active?.id;
    if (!sessionId || !desktop) return;
    if (!sidechatWatchEnabled[sessionId]) return;
    if (sidechatRunning[sessionId] || sidechatWatching[sessionId]) return;

    const prev = sidechatWatchLastRef.current[sessionId];
    const hasActivity = activeMainMsgCount > 0 || activeLiveChars > 0;
    if (!hasActivity) return;

    const msgChanged =
      !prev ||
      activeMainMsgCount !== prev.msgCount ||
      activeLastMainMsgId !== prev.lastMsgId;
    const liveDelta = Math.abs(activeLiveChars - (prev?.liveChars ?? 0));
    const liveChanged = activeLiveChars > 0 && liveDelta >= 220;

    if (!msgChanged && !liveChanged) return;

    const delay = !prev
      ? 300
      : msgChanged
        ? 750
        : Math.max(1200, 14_000 - (Date.now() - prev.lastRunAt));

    if (sidechatWatchTimerRef.current !== null) {
      window.clearTimeout(sidechatWatchTimerRef.current);
    }
    const provider = activeSidechatProvider;
    sidechatWatchTimerRef.current = window.setTimeout(() => {
      sidechatWatchTimerRef.current = null;
      const liveSnapshot = (activeStreamsRef.current ?? []).map((s) => ({
        provider: s.provider,
        role: s.role ?? null,
        thinking: s.thinking,
        text: s.text,
      }));
      void runSidechatWatchDigest(sessionId, provider, liveSnapshot, {
        msgCount: activeMainMsgCount,
        lastMsgId: activeLastMainMsgId,
        liveChars: liveSnapshot.reduce(
          (sum, s) => sum + s.thinking.length + s.text.length,
          0,
        ),
      });
    }, delay);

    return () => {
      if (sidechatWatchTimerRef.current !== null) {
        window.clearTimeout(sidechatWatchTimerRef.current);
        sidechatWatchTimerRef.current = null;
      }
    };
  }, [
    active?.id,
    activeMainMsgCount,
    activeLastMainMsgId,
    activeLiveChars,
    sidechatWatchEnabled,
    sidechatRunning,
    sidechatWatching,
    activeSidechatProvider,
    runSidechatWatchDigest,
  ]);

  const jumpToSession = useCallback(
    (targetId: string, messageId?: string | null) => {
      const target = sessions.find((s) => s.id === targetId);
      if (target && config) {
        const ws = config.workspaces.find(
          (w) => w.path === target.workspace_path,
        );
        if (ws && ws.id !== config.active_workspace_id) {
          void persistConfig({ ...config, active_workspace_id: ws.id });
        } else if (!ws && config.active_workspace_id !== null) {
          void persistConfig({ ...config, active_workspace_id: null });
        }
      }
      selectSession(targetId);
      if (messageId) {
        setPendingJump({ sessionId: targetId, messageId });
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [sessions, config, activeId],
  );

  useEffect(() => {
    if (!pendingJump || active?.id !== pendingJump.sessionId) return;
    const targetMsgId = pendingJump.messageId;
    const timer = window.setTimeout(() => {
      const container = timeline.current;
      const el = container?.querySelector<HTMLElement>(
        `article[data-message-id="${CSS.escape(targetMsgId)}"]`,
      );
      if (el) {
        follow.current = false;
        el.scrollIntoView({ behavior: "smooth", block: "center" });
        el.classList.remove("message-search-flash");
        void el.offsetWidth;
        el.classList.add("message-search-flash");
        window.setTimeout(() => el.classList.remove("message-search-flash"), 2000);
        setPendingJump(null);
      }
    }, 90);
    return () => window.clearTimeout(timer);
  }, [pendingJump, active?.id, active?.messages.length]);

  useEffect(() => {
    const onGlobalKeyDown = (event: KeyboardEvent) => {
      if (settings) return;
      const isMod = event.metaKey || event.ctrlKey;
      const key = event.key.toLowerCase();
      if (isMod && !event.altKey && !event.shiftKey && key === "k") {
        event.preventDefault();
        setRagModal((prev) =>
          prev.open
            ? { ...prev, open: false }
            : { open: true, query: sessionQuery, autoRun: false },
        );
        return;
      }
      if (ragModal.open) return;
      if (isMod && !event.altKey && event.shiftKey && key === "l") {
        event.preventDefault();
        openSidechat("");
        return;
      }
      if (isMod && !event.altKey && !event.shiftKey && key === "f") {
        if (!active) return;
        event.preventDefault();
        openChatFind();
        return;
      }
      if (!chatFindOpen) return;
      if ((isMod && !event.altKey && key === "g") || event.key === "F3") {
        event.preventDefault();
        stepChatFind(event.shiftKey ? -1 : 1);
      } else if (event.key === "Escape") {
        event.preventDefault();
        closeChatFind();
      }
    };
    window.addEventListener("keydown", onGlobalKeyDown);
    return () => window.removeEventListener("keydown", onGlobalKeyDown);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settings, active, chatFindOpen, chatFindIndex, ragModal.open, sessionQuery]);

  useEffect(() => {
    if (!chatFindOpen) {
      chatFindRangesRef.current = [];
      setChatFindTotal(0);
      setChatFindIndex(0);
      clearChatFindHighlights();
      return;
    }
    const query = chatFindQuery.trim();
    if (!query || !timeline.current) {
      chatFindRangesRef.current = [];
      setChatFindTotal(0);
      setChatFindIndex(0);
      clearChatFindHighlights();
      return;
    }

    const frame = requestAnimationFrame(() => {
      const container = timeline.current;
      if (!container) return;
      const lowerQuery = query.toLowerCase();
      const queryLen = query.length;
      const ranges: Range[] = [];
      const MAX_MATCHES = 500;
      const articles = container.querySelectorAll<HTMLElement>(
        "article[data-message-id]",
      );

      for (const article of articles) {
        if (ranges.length >= MAX_MATCHES) break;
        const walker = document.createTreeWalker(article, NodeFilter.SHOW_TEXT);
        let node: Node | null;
        while ((node = walker.nextNode())) {
          if (ranges.length >= MAX_MATCHES) break;
          const textNode = node as Text;
          const raw = textNode.data;
          if (!raw || raw.length < queryLen) continue;
          const parent = textNode.parentElement;
          if (
            !parent ||
            parent.closest(
              "button, svg, .message-actions, .choice-card-actions, [aria-hidden='true']",
            )
          ) {
            continue;
          }
          // Skip collapsed/hidden disclosure content.
          if (parent.offsetParent === null && getComputedStyle(parent).position !== "fixed") {
            continue;
          }
          const lowerText = raw.toLowerCase();
          let pos = 0;
          while (ranges.length < MAX_MATCHES) {
            const hit = lowerText.indexOf(lowerQuery, pos);
            if (hit === -1) break;
            const range = document.createRange();
            range.setStart(textNode, hit);
            range.setEnd(textNode, hit + queryLen);
            ranges.push(range);
            pos = hit + queryLen;
          }
        }
      }

      chatFindRangesRef.current = ranges;
      setChatFindTotal(ranges.length);

      const cssApi = (
        globalThis as unknown as {
          CSS?: {
            highlights?: {
              set(name: string, h: unknown): void;
              delete(name: string): boolean;
            };
          };
        }
      ).CSS?.highlights;
      const HighlightCtor = (
        globalThis as unknown as {
          Highlight?: new (...ranges: Range[]) => unknown;
        }
      ).Highlight;

      if (cssApi && HighlightCtor) {
        if (ranges.length) {
          cssApi.set("session-find-match", new HighlightCtor(...ranges));
        } else {
          cssApi.delete("session-find-match");
        }
      }

      const nextIndex = ranges.length ? 0 : 0;
      setChatFindIndex(nextIndex);
      applyActiveChatFindMatch(nextIndex, ranges.length > 0);
    });

    return () => {
      cancelAnimationFrame(frame);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chatFindOpen, chatFindQuery, active?.id, active?.messages.length]);

  useEffect(() => {
    const onOpenSharedSession = (event: Event) => {
      const targetId = (event as CustomEvent<{ sessionId?: string }>).detail
        ?.sessionId;
      if (!targetId) return;
      const target = sessions.find((s) => s.id === targetId);
      if (target && config) {
        const ws = config.workspaces.find(
          (w) => w.path === target.workspace_path,
        );
        if (ws && ws.id !== config.active_workspace_id) {
          void persistConfig({ ...config, active_workspace_id: ws.id });
        } else if (!ws && config.active_workspace_id !== null) {
          void persistConfig({ ...config, active_workspace_id: null });
        }
      }
      selectSession(targetId);
    };
    window.addEventListener("agentdance:open-session", onOpenSharedSession);
    const onInsertPrompt = (event: Event) => {
      const text = (event as CustomEvent<{ text?: string }>).detail?.text;
      if (text?.trim()) {
        insertIntoComposerRef.current(text.trim(), false);
      }
    };
    window.addEventListener("agentdance:insert-prompt", onInsertPrompt);
    const onOpenPreview = (event: Event) => {
      const targetPath = (event as CustomEvent<{ path?: string }>).detail?.path;
      if (!targetPath?.trim()) return;
      setInspector(true);
      setPreviewRequest((prev) => ({
        path: targetPath.trim(),
        seq: (prev?.seq ?? 0) + 1,
      }));
    };
    window.addEventListener("agentdance:open-preview", onOpenPreview);
    return () => {
      window.removeEventListener(
        "agentdance:open-session",
        onOpenSharedSession,
      );
      window.removeEventListener("agentdance:insert-prompt", onInsertPrompt);
      window.removeEventListener("agentdance:open-preview", onOpenPreview);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessions, config, activeId]);

  const conversationTurns = useMemo(
    () => buildConversationTurns(active?.messages ?? []),
    [active?.messages],
  );
  const conversationTurnsRef = useRef(conversationTurns);
  conversationTurnsRef.current = conversationTurns;

  const rebuildTurnElementCache = useCallback(() => {
    const pane = timeline.current;
    const turns = conversationTurnsRef.current;
    if (!pane || turns.length < 2) {
      turnElementsRef.current = [];
      return;
    }
    const articleById = new Map<string, HTMLElement>();
    pane
      .querySelectorAll<HTMLElement>("article[data-message-id]")
      .forEach((node) => {
        const id = node.dataset.messageId;
        if (id) articleById.set(id, node);
      });
    const list: Array<{ id: string; el: HTMLElement }> = [];
    for (const turn of turns) {
      const el = articleById.get(turn.id);
      if (el) list.push({ id: turn.id, el });
    }
    turnElementsRef.current = list;
  }, []);

  const syncTimelinePosition = useCallback(() => {
    const pane = timeline.current;
    if (!pane) return;
    const turns = conversationTurnsRef.current;
    const distFromBottom =
      pane.scrollHeight - pane.scrollTop - pane.clientHeight;
    follow.current = distFromBottom < 96;
    scrollBottomRef.current?.setVisible(
      distFromBottom > 120 && pane.scrollHeight > pane.clientHeight + 120,
    );
    if (turns.length < 2) {
      turnRailRef.current?.setActiveTurnId(turns[0]?.id ?? "");
      return;
    }
    if (distFromBottom < 48) {
      turnRailRef.current?.setActiveTurnId(turns[turns.length - 1].id);
      return;
    }
    let cached = turnElementsRef.current;
    if (cached.length === 0 || !cached[0].el.isConnected) {
      rebuildTurnElementCache();
      cached = turnElementsRef.current;
    }
    if (cached.length === 0) return;

    // O(log N) binary search over offsetTop (zero querySelector & zero getBoundingClientRect loop).
    const anchorTop = pane.scrollTop + Math.min(180, pane.clientHeight * 0.32);
    const useOffsetTop = cached[0].el.offsetParent === pane;
    const paneTop = useOffsetTop ? 0 : pane.getBoundingClientRect().top;
    const itemTop = (el: HTMLElement) =>
      useOffsetTop
        ? el.offsetTop
        : el.getBoundingClientRect().top - paneTop + pane.scrollTop;

    let lo = 0;
    let hi = cached.length - 1;
    let best = 0;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      if (itemTop(cached[mid].el) <= anchorTop) {
        best = mid;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
    turnRailRef.current?.setActiveTurnId(cached[best].id);
  }, [rebuildTurnElementCache]);

  const scheduleTimelineSync = useCallback(() => {
    if (scrollSyncRafRef.current !== null) return;
    scrollSyncRafRef.current = window.requestAnimationFrame(() => {
      scrollSyncRafRef.current = null;
      syncTimelinePosition();
    });
  }, [syncTimelinePosition]);

  const jumpToTurn = useCallback((messageId: string) => {
    const pane = timeline.current;
    if (!pane) return;
    const cached = turnElementsRef.current.find((item) => item.id === messageId);
    const article =
      (cached?.el.isConnected ? cached.el : null) ??
      pane.querySelector<HTMLElement>(
        `article[data-message-id="${messageId}"]`,
      );
    if (!article) return;
    follow.current = false;
    turnRailRef.current?.setActiveTurnId(messageId);
    const paneRect = pane.getBoundingClientRect();
    const articleRect = article.getBoundingClientRect();
    const delta = articleRect.top - paneRect.top - 20;
    const targetTop = Math.max(0, pane.scrollTop + delta);
    const isFar = Math.abs(delta) > pane.clientHeight * 3;
    pane.scrollTo({ top: targetTop, behavior: isFar ? "auto" : "smooth" });
    if (isFar) {
      // Re-align once after content-visibility lays out the target region.
      window.requestAnimationFrame(() => {
        if (!timeline.current || !article.isConnected) return;
        const pRect = timeline.current.getBoundingClientRect();
        const aRect = article.getBoundingClientRect();
        const drift = aRect.top - pRect.top - 20;
        if (Math.abs(drift) > 24) {
          timeline.current.scrollTop = Math.max(
            0,
            timeline.current.scrollTop + drift,
          );
        }
      });
    }
    pane
      .querySelectorAll(".turn-jump-flash")
      .forEach((node) => node.classList.remove("turn-jump-flash"));
    article.classList.add("turn-jump-flash");
    if (turnFlashTimerRef.current !== null) {
      window.clearTimeout(turnFlashTimerRef.current);
    }
    turnFlashTimerRef.current = window.setTimeout(() => {
      article.classList.remove("turn-jump-flash");
      turnFlashTimerRef.current = null;
    }, 950);
  }, []);

  const scrollToBottom = useCallback(() => {
    const pane = timeline.current;
    if (!pane) return;
    follow.current = true;
    const distFromBottom =
      pane.scrollHeight - pane.scrollTop - pane.clientHeight;
    const isFar = distFromBottom > pane.clientHeight * 3;
    pane.scrollTo({
      top: pane.scrollHeight,
      behavior: isFar ? "auto" : "smooth",
    });
    if (isFar) {
      window.requestAnimationFrame(() => {
        if (timeline.current && follow.current) {
          timeline.current.scrollTop = timeline.current.scrollHeight;
        }
      });
    }
    scrollBottomRef.current?.setVisible(false);
    const turns = conversationTurnsRef.current;
    if (turns.length) {
      turnRailRef.current?.setActiveTurnId(turns[turns.length - 1].id);
    }
  }, []);

  const insertIntoComposerRef = useRef(insertIntoComposer);
  insertIntoComposerRef.current = insertIntoComposer;
  const stableInsertIntoComposer = useCallback(
    (text: string, quote = false) => insertIntoComposerRef.current(text, quote),
    [],
  );

  const sendQuickReplyRef = useRef(sendQuickReply);
  sendQuickReplyRef.current = sendQuickReply;
  const stableSendQuickReply = useCallback(
    (replyText: string) => sendQuickReplyRef.current(replyText),
    [],
  );

  const activeIdRef = useRef(activeId);
  activeIdRef.current = activeId;
  const stableOpenCli = useCallback((provider: Provider) => {
    const sid = activeIdRef.current;
    if (!sid) return;
    void api
      .openProviderCli(sid, provider)
      .catch((error) => setError(explain(error)));
  }, []);

  const stableChangeChoiceSelection = useCallback(
    (messageId: string, next: Record<number, number[]>) => {
      setChoiceSelections((current) => ({
        ...current,
        [messageId]: next,
      }));
    },
    [],
  );

  useEffect(() => {
    const frame = window.requestAnimationFrame(() => {
      rebuildTurnElementCache();
      syncTimelinePosition();
    });
    return () => {
      window.cancelAnimationFrame(frame);
      if (scrollSyncRafRef.current !== null) {
        window.cancelAnimationFrame(scrollSyncRafRef.current);
        scrollSyncRafRef.current = null;
      }
    };
  }, [
    active?.id,
    active?.messages.length,
    activeStreams?.length,
    rebuildTurnElementCache,
    syncTimelinePosition,
  ]);

  useEffect(() => {
    return () => {
      clearChatFindHighlights();
      if (turnFlashTimerRef.current !== null) {
        window.clearTimeout(turnFlashTimerRef.current);
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <WorkspacePathContext.Provider
      value={active?.workspace_path ?? project?.path}
    >
      <div
        className="app"
        data-antigravity={bootstrap?.config.providers.gemini?.binary === "agy"}
      >
      <header ref={titlebarRef} className="titlebar" data-tauri-drag-region>
        <span className="brand" data-tauri-drag-region>
          <GitFork size={16} /> AgentDance
        </span>
        <div className="titlebar-actions">
          <button
            type="button"
            className="titlebar-rag-trigger"
            title={t.ragSearchTitle}
            aria-label={t.ragSearchTitle}
            disabled={!bootstrap || settings}
            onClick={() =>
              setRagModal({ open: true, query: sessionQuery, autoRun: false })
            }
          >
            <Sparkles size={13} />
            <kbd>⌘K</kbd>
          </button>
          <button
            type="button"
            className="icon-button"
            title={t.findInSession}
            aria-label={t.findInSession}
            aria-pressed={chatFindOpen}
            disabled={!active || settings}
            onClick={() => (chatFindOpen ? closeChatFind() : openChatFind())}
          >
            <Search size={15} />
          </button>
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
            className="icon-button"
            title={`${t.language} · ${language === "zh" ? "中文" : "English"}`}
            aria-label={`${t.language} · ${language === "zh" ? "中文" : "English"}`}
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
            <Languages size={15} />
          </button>
          <button
            type="button"
            className="icon-button"
            title={t.sidechatShortcut}
            aria-label={t.sidechatTab}
            disabled={!active || settings}
            onClick={() => openSidechat("")}
          >
            <MessagesSquare size={15} />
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
      <div
        className={"studio " + (inspector ? "with-inspector" : "")}
        onContextMenu={(event) => {
          if (event.defaultPrevented) return;
          const target = event.target as HTMLElement | null;
          const fileEl = target?.closest<HTMLElement>("[data-file-path]");
          const filePath = fileEl?.dataset.filePath;
          if (!filePath) return;
          event.preventDefault();
          setContextMenu({
            x: Math.min(event.clientX, window.innerWidth - 240),
            y: Math.min(event.clientY, window.innerHeight - 280),
            selection: "",
            messageText: null,
            filePath,
          });
        }}
        style={
          {
            "--sidebar-width": `${sidebarWidth}px`,
            ...(inspector ? { "--inspector-width": `${inspectorWidth}px` } : {}),
          } as React.CSSProperties
        }
      >
        <aside
          className={"sidebar" + (sidebarCompact ? " compact" : "")}
          aria-label={t.sidebar}
        >
          <div
            className="sidebar-resizer"
            role="separator"
            aria-orientation="vertical"
            aria-label={t.resizeSidebar}
            title={t.resizeSidebar}
            onPointerDown={startSidebarResize}
            onDoubleClick={resetSidebarWidth}
          />
          {config && (
            <div className="project-switcher" ref={projectSwitcher}>
              <button
                className="project-trigger"
                type="button"
                aria-expanded={projectOpen}
                title={
                  project
                    ? `${project.name} · ${shortPath(project.path)}`
                    : t.allProjects
                }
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
                        <span
                          className="project-link-icon gemini"
                          title={t.agyLinked}
                          aria-label={t.agyLinked}
                        >
                          <ProviderIcon provider="gemini" size={11} />
                        </span>
                      )}
                      {item?.codex_project_id && (
                        <span
                          className="project-link-icon codex"
                          title={t.codexLinked}
                          aria-label={t.codexLinked}
                        >
                          <ProviderIcon provider="codex" size={11} />
                        </span>
                      )}
                      {item && deletingProject === item.id ? (
                        <div
                          className="session-confirm project-confirm"
                          onClick={(event) => event.stopPropagation()}
                        >
                          <button
                            type="button"
                            className="icon-button confirm-delete-icon"
                            title={t.confirmDeleteAction}
                            aria-label={t.confirmDeleteAction}
                            disabled={
                              config.workspaces.length <= 1 ||
                              (runningByProject[item.path] ?? 0) > 0
                            }
                            onClick={() => {
                              setDeletingProject(null);
                              void change(() =>
                                persistConfig(removeProject(config, item.id)),
                              );
                            }}
                          >
                            <Check size={13} />
                          </button>
                          <button
                            type="button"
                            className="icon-button"
                            title={t.cancelDelete}
                            aria-label={t.cancelDelete}
                            onClick={() => setDeletingProject(null)}
                          >
                            <X size={13} />
                          </button>
                        </div>
                      ) : (
                        item && (
                          <>
                            <button
                              className="project-rename-button"
                              type="button"
                              title={t.renameProject}
                              aria-label={t.renameProject}
                              onClick={(event) => {
                                event.stopPropagation();
                                setDeletingProject(null);
                                setRenamingProject(item.id);
                                setProjectName(item.name);
                              }}
                            >
                              <Pencil size={13} />
                            </button>
                            <button
                              className="project-delete-button"
                              type="button"
                              title={t.removeProject}
                              aria-label={t.removeProject + " · " + item.name}
                              disabled={
                                config.workspaces.length <= 1 ||
                                (runningByProject[item.path] ?? 0) > 0
                              }
                              onClick={(event) => {
                                event.stopPropagation();
                                setRenamingProject(null);
                                setDeletingProject(item.id);
                              }}
                            >
                              <Trash2 size={13} />
                            </button>
                          </>
                        )
                      )}
                    </div>
                  ))}
                  <div className="project-popover-footer">
                    <button
                      type="button"
                      className="icon-button"
                      title={t.addProject}
                      aria-label={t.addProject}
                      onClick={() => {
                        setProjectOpen(false);
                        browseProject();
                      }}
                    >
                      <FolderPlus size={15} />
                    </button>
                    <button
                      type="button"
                      className="icon-button"
                      title={
                        syncingProjects ? t.syncingProjects : t.syncProjects
                      }
                      aria-label={t.syncProjects}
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
                      <RefreshCw
                        size={14}
                        className={syncingProjects ? "spinning" : ""}
                      />
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}
          <div className="sidebar-section session-section">
            <div className="section-heading session-heading">
              <span className="session-heading-icon" title={t.sessions}>
                <MessageSquare size={13} />
                <span className="session-count">{filteredSessions.length}</span>
              </span>
              <div className="session-heading-actions">
                <button
                  type="button"
                  className={
                    "icon-button new-session-icon" +
                    (sessionSearchOpen || sessionQuery ? " active" : "")
                  }
                  title={t.searchSessions}
                  aria-label={t.searchSessions}
                  aria-pressed={sessionSearchOpen || Boolean(sessionQuery)}
                  disabled={!bootstrap}
                  onClick={() => {
                    if (sessionSearchOpen && !sessionQuery) {
                      setSessionSearchOpen(false);
                    } else if (sessionSearchOpen && sessionQuery) {
                      setSessionQuery("");
                      setSessionSearchOpen(false);
                    } else {
                      setSessionSearchOpen(true);
                    }
                  }}
                >
                  <Search size={14} />
                </button>
                <button
                  type="button"
                  className="icon-button new-session-icon"
                  title={t.newSession}
                  aria-label={t.newSession}
                  disabled={!bootstrap}
                  onClick={() => createSession()}
                >
                  <Plus size={15} />
                </button>
              </div>
            </div>
            {!sidebarCompact && (sessionSearchOpen || sessionQuery) && (
              <div className="session-search-bar">
                <Search size={12} />
                <input
                  ref={sessionSearchInputRef}
                  type="text"
                  value={sessionQuery}
                  placeholder={t.searchSessions}
                  aria-label={t.searchSessions}
                  onChange={(event) => setSessionQuery(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Escape") {
                      setSessionQuery("");
                      setSessionSearchOpen(false);
                    } else if (
                      event.key === "Enter" &&
                      (event.metaKey || event.ctrlKey || filteredSessions.length === 0) &&
                      sessionQuery.trim()
                    ) {
                      event.preventDefault();
                      setRagModal({
                        open: true,
                        query: sessionQuery,
                        autoRun: true,
                      });
                    }
                  }}
                />
                {sessionQuery && (
                  <button
                    type="button"
                    className="icon-button session-search-clear"
                    aria-label={t.cancelDelete}
                    onClick={() => {
                      setSessionQuery("");
                      sessionSearchInputRef.current?.focus();
                    }}
                  >
                    <X size={12} />
                  </button>
                )}
                <button
                  type="button"
                  className="icon-button session-search-ai-btn"
                  title={t.ragSearchAiHint}
                  aria-label={t.ragSearchAiButton}
                  disabled={!bootstrap}
                  onClick={() =>
                    setRagModal({
                      open: true,
                      query: sessionQuery,
                      autoRun: Boolean(sessionQuery.trim()),
                    })
                  }
                >
                  <Sparkles size={12} />
                </button>
              </div>
            )}
            {filteredSessions.length ? (
              filteredSessions.map((session) => {
                const hit = sidebarHitsById.get(session.id);
                return (
                  <div key={session.id} className="session-item-wrap">
                    <SessionRow
                      session={session}
                      active={activeId === session.id}
                      running={Boolean(runningSessions[session.id])}
                      regenerating={Boolean(regeneratingTitleIds[session.id])}
                      compact={sidebarCompact}
                      nowMs={clockNowMs}
                      select={() =>
                        jumpToSession(session.id, hit?.messageId ?? null)
                      }
                      onExpandSidebar={expandSidebar}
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
                                    title_source: updated.title_source,
                                    updated_at: updated.updated_at,
                                  }
                                : item,
                            ),
                          );
                        })
                      }
                      regenerateTitle={() => {
                        if (regeneratingTitleIds[session.id]) return;
                        setRegeneratingTitleIds((prev) => ({
                          ...prev,
                          [session.id]: true,
                        }));
                        void change(async () => {
                          try {
                            const updated = await api.regenerateSessionTitle(
                              session.id,
                            );
                            setSessions((current) =>
                              current.map((item) =>
                                item.id === session.id
                                  ? {
                                      ...item,
                                      title: updated.title,
                                      title_source: updated.title_source,
                                      updated_at: updated.updated_at,
                                    }
                                  : item,
                              ),
                            );
                          } finally {
                            setRegeneratingTitleIds((prev) => {
                              const next = { ...prev };
                              delete next[session.id];
                              return next;
                            });
                          }
                        });
                      }}
                    />
                    {!sidebarCompact &&
                      hit &&
                      hit.snippet &&
                      hit.matchedSource !== "title" && (
                        <button
                          type="button"
                          className="session-hit-snippet"
                          title={hit.snippet}
                          onClick={() =>
                            jumpToSession(session.id, hit.messageId)
                          }
                        >
                          {splitHighlightSegments(
                            hit.snippet,
                            hit.highlightTerms,
                          ).map((seg, i) =>
                            seg.hit ? (
                              <mark key={i} className="rag-mark">
                                {seg.text}
                              </mark>
                            ) : (
                              <span key={i}>{seg.text}</span>
                            ),
                          )}
                        </button>
                      )}
                  </div>
                );
              })
            ) : (
              !crossProjectSearchHits.length && (
                <div className="sidebar-empty-search">
                  <p className="muted">
                    {sessionQuery.trim()
                      ? t.noMatchingSessions
                      : bootstrap
                        ? t.noSessions
                        : error
                          ? t.sessionsUnavailable
                          : t.loadingSessions}
                  </p>
                  {!sidebarCompact && sessionQuery.trim() && bootstrap && (
                    <button
                      type="button"
                      className="secondary sidebar-ai-rag-btn"
                      onClick={() =>
                        setRagModal({
                          open: true,
                          query: sessionQuery,
                          autoRun: true,
                        })
                      }
                    >
                      <Sparkles size={12} />
                      <span>{t.ragSearchAiButton}</span>
                    </button>
                  )}
                </div>
              )
            )}
            {!sidebarCompact &&
              sessionQuery.trim() &&
              crossProjectSearchHits.length > 0 && (
                <div className="sidebar-cross-project">
                  <div className="sidebar-cross-header">
                    <span>{t.ragCrossProjectMatches}</span>
                    <span>{crossProjectSearchHits.length}</span>
                  </div>
                  {crossProjectSearchHits.slice(0, 6).map((hit) => (
                    <button
                      key={hit.session.id}
                      type="button"
                      className="sidebar-cross-row"
                      onClick={() =>
                        jumpToSession(hit.session.id, hit.messageId)
                      }
                    >
                      <div className="sidebar-cross-top">
                        <strong>{hit.session.title}</strong>
                        <span className="rag-project-badge">
                          <FolderOpen size={9} />
                          <span>{hit.projectName}</span>
                        </span>
                      </div>
                      {hit.snippet && (
                        <p className="sidebar-cross-snippet">
                          {splitHighlightSegments(
                            hit.snippet,
                            hit.highlightTerms,
                          ).map((seg, i) =>
                            seg.hit ? (
                              <mark key={i} className="rag-mark">
                                {seg.text}
                              </mark>
                            ) : (
                              <span key={i}>{seg.text}</span>
                            ),
                          )}
                        </p>
                      )}
                    </button>
                  ))}
                </div>
              )}
          </div>
          <div className="sidebar-section providers" aria-label={t.providers}>
            {bootstrap?.providers
              .filter((p) => enabledProviders.includes(p.provider))
              .map((provider) => {
                const displayName =
                  provider.provider === "gemini" && provider.binary === "agy"
                    ? "Antigravity"
                    : names[provider.provider];
                const activeModel =
                  bootstrap.config.providers[provider.provider]?.model ??
                  t.defaultModel;
                return (
                  <div className="provider-row" key={provider.provider}>
                    <span
                      className="provider-avatar-badge"
                      title={`${displayName} · ${activeModel} · ${t[provider.status]}`}
                      aria-label={`${displayName} · ${activeModel} · ${t[provider.status]}`}
                    >
                      <ProviderMark provider={provider.provider} />
                      <Health health={provider} />
                    </span>
                    <AgentModelSwitcher
                    provider={provider.provider}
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
                    serviceTier={
                      bootstrap.config.providers[provider.provider]
                        ?.service_tier ?? null
                    }
                    onServiceTier={
                      provider.provider === "codex"
                        ? (service_tier) =>
                            change(async () => {
                              const config = bootstrap.config;
                              const current =
                                config.providers[provider.provider];
                              if (current)
                                await persistConfig({
                                  ...config,
                                  providers: {
                                    ...config.providers,
                                    [provider.provider]: {
                                      ...current,
                                      service_tier,
                                    },
                                  },
                                });
                            })
                        : undefined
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
                );
              })}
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
              className="icon-button"
              title={t.settings}
              aria-label={t.settings}
              disabled={!bootstrap || refreshing}
              onClick={() => setSettings(true)}
            >
              <Settings2 size={15} />
            </button>
          </footer>
        </aside>
        <main className="center">
          {chatFindOpen && (
            <div
              className="chat-find-bar"
              role="search"
              aria-label={t.findInSession}
            >
              <Search size={13} className="chat-find-icon" />
              <input
                ref={chatFindInputRef}
                type="text"
                className="chat-find-input"
                value={chatFindQuery}
                placeholder={t.findInSessionPlaceholder}
                aria-label={t.findInSessionPlaceholder}
                onChange={(event) => setChatFindQuery(event.target.value)}
                onKeyDown={(event) => {
                  if (event.nativeEvent.isComposing || event.keyCode === 229)
                    return;
                  if (event.key === "Enter") {
                    event.preventDefault();
                    stepChatFind(event.shiftKey ? -1 : 1);
                  } else if (event.key === "Escape") {
                    event.preventDefault();
                    closeChatFind();
                  }
                }}
              />
              {chatFindQuery.trim() && (
                <span
                  className={
                    "chat-find-count" + (chatFindTotal === 0 ? " empty" : "")
                  }
                >
                  {chatFindTotal > 0
                    ? `${chatFindIndex + 1} / ${chatFindTotal}`
                    : t.findNoMatches}
                </span>
              )}
              <button
                type="button"
                className="icon-button chat-find-nav"
                title={t.findPrevMatch}
                aria-label={t.findPrevMatch}
                disabled={chatFindTotal === 0}
                onClick={() => stepChatFind(-1)}
              >
                <ChevronUp size={14} />
              </button>
              <button
                type="button"
                className="icon-button chat-find-nav"
                title={t.findNextMatch}
                aria-label={t.findNextMatch}
                disabled={chatFindTotal === 0}
                onClick={() => stepChatFind(1)}
              >
                <ChevronDown size={14} />
              </button>
              <button
                type="button"
                className="icon-button chat-find-nav"
                title={t.closeFind}
                aria-label={t.closeFind}
                onClick={closeChatFind}
              >
                <X size={13} />
              </button>
            </div>
          )}
          {error && (
            <div className="error app-error" role="alert">
              {error}
              <button onClick={() => setError("")} aria-label={t.dismissError}>
                ×
              </button>
            </div>
          )}
          <div className="timeline-stage">
            <TurnTimelineRail
              ref={turnRailRef}
              turns={conversationTurns}
              onJump={jumpToTurn}
            />
            <div
              ref={timeline}
              className={
                "scroll-pane timeline" +
                (conversationTurns.length >= 2 ? " has-turn-rail" : "")
              }
              onScroll={scheduleTimelineSync}
                onClick={(event) => {
                  if (!event.metaKey && !event.ctrlKey) return;
                  const target = event.target as HTMLElement | null;
                  if (!target) return;
                  const fileEl = target.closest<HTMLElement>("[data-file-path]");
                  const directPath = fileEl?.dataset.filePath;
                  if (directPath) {
                    event.preventDefault();
                    void api
                      .revealInFolder(directPath, active?.workspace_path)
                      .catch((error) => setError(explain(error)));
                    return;
                  }
                  // Never hijack Cmd/Ctrl clicks while the user has an active text selection
                  // (e.g. selecting `/api/...` text to copy with Cmd+C).
                  if (window.getSelection()?.toString().trim()) return;
                  const codeEl = target.closest<HTMLElement>("code");
                  const codePath = codeEl?.textContent
                    ? extractLikelyFilePath(codeEl.textContent)
                    : null;
                  if (codePath) {
                    event.preventDefault();
                    void api
                      .revealInFolder(codePath, active?.workspace_path)
                      .catch(() => {
                        /* Ignore non-existent heuristic paths inside inline code. */
                      });
                  }
                }}
                onContextMenu={(event) => {
                  const selection = window.getSelection()?.toString() ?? "";
                  const target = event.target as HTMLElement | null;
                  const article = target?.closest<HTMLElement>(
                    "article[data-message-id]",
                  );
                  const msgId = article?.dataset.messageId;
                  const msg = active?.messages.find((m) => m.id === msgId);
                  const messageText = msg?.content.trim() ? msg.content : null;
                  const fileEl = target?.closest<HTMLElement>(
                    "[data-file-path]",
                  );
                  const codeEl = target?.closest<HTMLElement>("code");
                  const filePath =
                    fileEl?.dataset.filePath ??
                    extractLikelyFilePath(selection) ??
                    (codeEl?.textContent
                      ? extractLikelyFilePath(codeEl.textContent)
                      : null);
                  if (!selection.trim() && !messageText && !filePath && !active)
                    return;
                  event.preventDefault();
                  setContextMenu({
                    x: Math.min(event.clientX, window.innerWidth - 220),
                    y: Math.min(event.clientY, window.innerHeight - 260),
                    selection,
                    messageText,
                    filePath,
                  });
                }}
                onKeyDown={(event) => {
                  if (
                    (event.metaKey || event.ctrlKey) &&
                    event.key.toLowerCase() === "c"
                  ) {
                    const selected = window.getSelection()?.toString();
                    if (selected) {
                      void copyTextToClipboard(selected);
                    }
                  }
                }}
              >
                {active?.messages.length ||
                activeStreams?.length ||
                runningWorkflowPreset ? (
                  <div
                    className="content-width message-list"
                    aria-label={t.conversation}
                  >
                    <MessageList
                      messages={active?.messages ?? EMPTY_MESSAGES}
                      choiceSelections={choiceSelections}
                      onChangeChoiceSelection={stableChangeChoiceSelection}
                      onInsert={stableInsertIntoComposer}
                      onOpenCli={stableOpenCli}
                      onSelectChoice={stableSendQuickReply}
                    />
                    {runningWorkflowPreset && activeProgress && (
                      <WorkflowProgressCard
                        now={now}
                        preset={runningWorkflowPreset}
                        progress={activeProgress}
                      />
                    )}
                    {activeStreams?.map((stream) => (
                      <article
                        key={stream.provider}
                        className={"message streaming " + stream.provider}
                      >
                        <header>
                          <span
                            className="message-avatar-wrap"
                            title={names[stream.provider]}
                            aria-label={names[stream.provider]}
                          >
                            <ProviderMark provider={stream.provider} />
                          </span>
                          <time dateTime={stream.started}>
                            {time(stream.started, language)}
                          </time>
                          <span
                            className="mode"
                            title={t.streaming}
                            aria-label={t.streaming}
                          >
                            <i />
                            <span className="duration">
                              {formatDuration(
                                Math.max(0, now - stream.startedMs),
                              )}
                            </span>
                          </span>
                          <button
                            type="button"
                            className="icon-button live-cli-btn"
                            title={`${t.openCliLive} · ${names[stream.provider]}`}
                            aria-label={`${t.openCliLive} · ${names[stream.provider]}`}
                            onClick={() => {
                              if (!activeId) return;
                              void api
                                .openProviderCli(activeId, stream.provider)
                                .catch((error) => setError(explain(error)));
                            }}
                          >
                            <Terminal size={13} />
                          </button>
                        </header>
                        {stream.thinking.trim() && (
                          <ActivityTrace
                            content={stream.thinking}
                            live
                            defaultOpen
                          />
                        )}
                        {stream.text ? (
                          <Markdown content={stream.text} />
                        ) : (
                          !stream.thinking.trim() && (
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
                    ))}
                  </div>
                ) : (
                  <div className="board-empty">
                    <span className="empty-mark" aria-hidden="true">
                      <GitFork size={26} strokeWidth={1.6} />
                    </span>
                    {effectivePresets.length > 0 && (
                      <div
                        className="empty-workflows"
                        aria-label={t.pipelinePresets}
                      >
                        {effectivePresets.map((item) => {
                          const labels = presetLabels(
                            t,
                            item.id,
                            item.name,
                            item.description,
                          );
                          const selected = selectedPresetId === item.id;
                          return (
                            <button
                              key={item.id}
                              type="button"
                              className="empty-workflow-pill"
                              aria-pressed={selected}
                              title={`${labels.name} · ${labels.description}`}
                              onClick={() => {
                                if (!active) {
                                  createSession("", item.id);
                                  return;
                                }
                                setSelectedPresetId(selected ? null : item.id);
                                composer.current?.focus();
                              }}
                            >
                              <PresetIcon presetId={item.id} size={14} />{" "}
                              {labels.name}
                            </button>
                          );
                        })}
                      </div>
                    )}
                    {!active && bootstrap && (
                      <button
                        type="button"
                        className="icon-button empty-new-session"
                        title={t.newSession}
                        aria-label={t.newSession}
                        onClick={() => createSession()}
                      >
                        <Plus size={18} />
                      </button>
                    )}
                  </div>
                )}
              </div>
            <ScrollBottomButton
              ref={scrollBottomRef}
              activeRunning={activeRunning}
              onClick={scrollToBottom}
            />
          </div>
              <div className="composer-wrap">
                <div className="composer-shell content-width">
                  {activePreset &&
                    !activeRunning &&
                    activePendingSteers.length === 0 && (
                      <div
                        className="workflow-tray"
                        role="region"
                        aria-label={t.workflowMode}
                      >
                        <div className="workflow-tray-main">
                          <span className="workflow-tray-name">
                            <PresetIcon presetId={activePreset.id} size={13} />
                            {
                              presetLabels(
                                t,
                                activePreset.id,
                                activePreset.name,
                                activePreset.description,
                              ).name
                            }
                          </span>
                          <span className="workflow-tray-chain">
                            {activePreset.stages.map((stage, idx) => (
                              <span key={stage.id} className="workflow-tray-chain">
                                {idx > 0 && (
                                  <span className="workflow-tray-step-arrow">
                                    →
                                  </span>
                                )}
                                <span className="workflow-tray-step">
                                  {pipelineLabel(t, stage.name)}
                                </span>
                              </span>
                            ))}
                          </span>
                        </div>
                        <button
                          type="button"
                          className="icon-button steer-tray-btn"
                          title={t.clearWorkflow}
                          aria-label={t.clearWorkflow}
                          onClick={() => setSelectedPresetId(null)}
                        >
                          <X size={13} />
                        </button>
                      </div>
                    )}
                  {activePendingSteers.length > 0 && (
                    <div
                      className="steer-tray"
                      role="region"
                      aria-label={t.queuedGuidance}
                    >
                      {activePendingSteers.map((item) => (
                        <div key={item.id} className="steer-tray-row">
                          <ListEnd size={14} className="steer-tray-icon" />
                          <span className="steer-tray-text" title={item.content}>
                            {item.content ||
                              `(${item.attachments?.length ?? 0} files)`}
                          </span>
                          <div className="steer-tray-actions">
                            <button
                              type="button"
                              className="icon-button steer-tray-btn steer-now-btn"
                              title={t.steerNowShortcut}
                              aria-label={t.steerNow}
                              onClick={() => {
                                setSteerMenuId(null);
                                if (activeId)
                                  void api
                                    .promotePendingSteers(activeId, item.id)
                                    .catch((error) => setError(explain(error)));
                              }}
                            >
                              <CornerDownRight size={14} />
                            </button>
                            <button
                              type="button"
                              className="icon-button steer-tray-btn"
                              title={t.removeQueued}
                              aria-label={t.removeQueued}
                              onClick={() => {
                                setSteerMenuId(null);
                                if (activeId)
                                  void api
                                    .removePendingSteer(activeId, item.id)
                                    .catch((error) => setError(explain(error)));
                              }}
                            >
                              <Trash2 size={13} />
                            </button>
                            <div
                              className="steer-more-wrap"
                              onPointerDown={(event) => event.stopPropagation()}
                            >
                              <button
                                type="button"
                                className="icon-button steer-tray-btn"
                                title={t.moreActions}
                                aria-label={t.moreActions}
                                aria-expanded={steerMenuId === item.id}
                                onClick={() =>
                                  setSteerMenuId((cur) =>
                                    cur === item.id ? null : item.id,
                                  )
                                }
                              >
                                <MoreHorizontal size={14} />
                              </button>
                              {steerMenuId === item.id && (
                                <div className="steer-more-menu" role="menu">
                                  <button
                                    type="button"
                                    role="menuitem"
                                    onClick={() => {
                                      setSteerMenuId(null);
                                      if (activeId) {
                                        void api
                                          .removePendingSteer(activeId, item.id)
                                          .catch(() => {});
                                      }
                                      if (item.content) {
                                        insertIntoComposer(item.content, false);
                                      }
                                    }}
                                  >
                                    <Pencil size={13} /> {t.editQueued}
                                  </button>
                                  <button
                                    type="button"
                                    role="menuitem"
                                    onClick={() => {
                                      setSteerMenuId(null);
                                      if (item.content) {
                                        void copyTextToClipboard(item.content);
                                      }
                                    }}
                                  >
                                    <Copy size={13} /> {t.copy}
                                  </button>
                                </div>
                              )}
                            </div>
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                  <form
                    className="composer"
                    onSubmit={(event) => {
                      event.preventDefault();
                      send(false);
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
                        ref={mentionListRef}
                      >
                        {mentionCandidates.map((item, index) => {
                          const prev = index > 0 ? mentionCandidates[index - 1] : null;
                          const showSection =
                            (!prev &&
                              mentionCandidates.some((c) => c.kind !== item.kind)) ||
                            (prev && prev.kind !== item.kind);
                          const insertValue =
                            item.kind === "agent" ? item.tag : item.path;
                          return (
                            <div key={item.key}>
                              {showSection && (
                                <div className="mention-section-label">
                                  {item.kind === "agent"
                                    ? t.mentionAgents
                                    : t.mentionFiles}
                                </div>
                              )}
                              <button
                                className={`mention-option${item.kind === "file" ? " file" : ""}`}
                                id={`composer-mention-${index}`}
                                role="option"
                                aria-selected={index === highlightedMention}
                                type="button"
                                tabIndex={-1}
                                onPointerDown={(event) => event.preventDefault()}
                                onClick={() => mention(insertValue, true)}
                              >
                                {item.kind === "agent" ? (
                                  <>
                                    {item.tag === "all" ? (
                                      <span className="provider-mark">
                                        <Users size={15} />
                                      </span>
                                    ) : (
                                      <ProviderMark provider={item.tag} />
                                    )}
                                    <strong>@{item.tag}</strong>
                                    <span>{item.label}</span>
                                  </>
                                ) : (
                                  <>
                                    <span className="mention-file-icon">
                                      <FileCode size={14} />
                                    </span>
                                    <strong className="mention-file-name">
                                      {item.name}
                                    </strong>
                                    <span
                                      className="mention-file-dir"
                                      title={item.path}
                                    >
                                      {item.dir}
                                    </span>
                                  </>
                                )}
                              </button>
                            </div>
                          );
                        })}
                      </div>
                    )}
                    {slashToken && active && (
                      <div
                        className="mention-popover slash-popover"
                        id="composer-slash"
                        role="listbox"
                        aria-label={t.slashCommands}
                        ref={slashListRef}
                      >
                        {slashCandidates.length === 0 ? (
                          <div className="slash-empty">{t.slashNoSkills}</div>
                        ) : (
                          slashCandidates.map((item, index) => {
                            const prev =
                              index > 0 ? slashCandidates[index - 1] : null;
                            const isCmd = item.kind !== "skill";
                            const prevIsCmd = prev ? prev.kind !== "skill" : null;
                            const showSection =
                              (!prev &&
                                slashCandidates.some(
                                  (c) => (c.kind !== "skill") !== isCmd,
                                )) ||
                              (prev !== null && prevIsCmd !== isCmd);
                            return (
                              <div key={item.key}>
                                {showSection && (
                                  <div className="mention-section-label">
                                    {isCmd ? t.slashCommands : t.slashSkills}
                                  </div>
                                )}
                                <button
                                  className={`mention-option slash-option${item.kind === "skill" ? " skill" : ""}`}
                                  id={`composer-slash-${index}`}
                                  role="option"
                                  aria-selected={index === highlightedSlash}
                                  type="button"
                                  tabIndex={-1}
                                  onPointerDown={(event) => event.preventDefault()}
                                  onClick={() => applySlashCandidate(item)}
                                >
                                  {item.kind === "compact" ? (
                                    <>
                                      <span className="slash-cmd-icon">
                                        <Minimize2 size={14} />
                                      </span>
                                      <strong>{item.label}</strong>
                                      <span className="slash-desc">
                                        {item.description}
                                      </span>
                                    </>
                                  ) : item.kind === "skill_prefix" ? (
                                    <>
                                      <span className="slash-cmd-icon skill">
                                        <Sparkles size={14} />
                                      </span>
                                      <strong>{item.label}</strong>
                                      <span className="slash-desc">
                                        {item.description}
                                      </span>
                                    </>
                                  ) : (
                                    <>
                                      <span className="slash-skill-providers">
                                        {item.skill.providers.map((p) => (
                                          <span
                                            key={p}
                                            className={`slash-prov-dot ${p}`}
                                            title={names[p]}
                                          >
                                            <ProviderIcon provider={p} size={12} />
                                          </span>
                                        ))}
                                      </span>
                                      <strong className="slash-skill-name">
                                        {item.skill.name}
                                      </strong>
                                      <span
                                        className="slash-desc"
                                        title={item.skill.description}
                                      >
                                        {item.skill.description}
                                      </span>
                                    </>
                                  )}
                                </button>
                              </div>
                            );
                          })
                        )}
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
                        mentionCandidates.length
                          ? "composer-mentions"
                          : undefined
                      }
                      aria-activedescendant={
                        mentionCandidates.length
                          ? `composer-mention-${highlightedMention}`
                          : undefined
                      }
                      rows={3}
                      disabled={!active}
                      value={draft}
                      placeholder={
                        activeRunning
                          ? t.steerPlaceholder
                          : activePreset
                            ? t.workflowPlaceholder
                            : t.composerPlaceholder
                      }
                      onBlur={() => setCaret(null)}
                      onSelect={(event) => {
                        const { selectionStart, selectionEnd } =
                          event.currentTarget;
                        const position =
                          selectionStart === selectionEnd
                            ? selectionStart
                            : null;
                        if (caret !== position) {
                          setCaret(position);
                          setDismissedMention(false);
                          setMentionIndex(0);
                          setDismissedSlash(false);
                          setSlashIndex(0);
                        }
                      }}
                      onChange={(event) => {
                        setDraft(event.target.value);
                        setCaret(event.target.selectionStart);
                        setDismissedMention(false);
                        setMentionIndex(0);
                        setDismissedSlash(false);
                        setSlashIndex(0);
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
                            case "Tab": {
                              event.preventDefault();
                              const picked = mentionCandidates[highlightedMention];
                              mention(
                                picked.kind === "agent" ? picked.tag : picked.path,
                                true,
                              );
                              return;
                            }
                            case "Escape":
                              event.preventDefault();
                              setDismissedMention(true);
                              return;
                          }
                        }
                        if (slashCandidates.length && plain) {
                          switch (event.key) {
                            case "ArrowDown":
                            case "ArrowUp": {
                              event.preventDefault();
                              const count = slashCandidates.length;
                              setSlashIndex(
                                (highlightedSlash +
                                  (event.key === "ArrowDown" ? 1 : count - 1)) %
                                  count,
                              );
                              return;
                            }
                            case "Enter":
                            case "Tab": {
                              event.preventDefault();
                              applySlashCandidate(
                                slashCandidates[highlightedSlash],
                              );
                              return;
                            }
                            case "Escape":
                              event.preventDefault();
                              setDismissedSlash(true);
                              return;
                          }
                        }
                        if (event.key === "Escape" && voiceState !== "idle") {
                          event.preventDefault();
                          cancelVoiceInput();
                          return;
                        }
                        if (event.key === "Enter" && plain) {
                          event.preventDefault();
                          send(false);
                          return;
                        }
                        if (
                          event.key === "Enter" &&
                          (event.metaKey || event.ctrlKey) &&
                          !event.shiftKey &&
                          !event.altKey
                        ) {
                          event.preventDefault();
                          send(activeRunning);
                        }
                      }}
                    />
                    <div className="composer-toolbar">
                      <div className="composer-left">
                        <WorkflowPicker
                          presets={effectivePresets}
                          selectedId={selectedPresetId}
                          disabled={!active || activeRunning}
                          onSelect={setSelectedPresetId}
                        />
                        {!activePreset && (
                          <>
                            <LeadPicker
                              providers={enabledProviders}
                              lead={effectiveLead}
                              disabled={!active || activeRunning}
                              onSelect={(provider) => {
                                if (bootstrap)
                                  void saveConfig({
                                    ...bootstrap.config,
                                    lead_provider: provider,
                                  });
                              }}
                            />
                            <span
                              className="toolbar-sep"
                              aria-hidden="true"
                            />
                            <div
                              className="mention-group"
                              role="group"
                              aria-label={t.mention}
                            >
                              <button
                                type="button"
                                className="mention-icon-btn mention-at-btn"
                                disabled={!active}
                                title={t.mentionTrigger}
                                aria-label={t.mentionTrigger}
                                onClick={triggerAtMention}
                              >
                                <AtSign size={13} />
                              </button>
                              {enabledProviders.map((provider) => (
                                <button
                                  type="button"
                                  className={"mention-icon-btn " + provider}
                                  key={provider}
                                  disabled={!active}
                                  title={`@${provider} · ${names[provider]}`}
                                  aria-label={`@${provider}`}
                                  onClick={() => mention(provider)}
                                >
                                  <ProviderIcon provider={provider} size={14} />
                                </button>
                              ))}
                              {enabledProviders.length >= 2 && (
                                <button
                                  type="button"
                                  className="mention-icon-btn all"
                                  key="all"
                                  disabled={!active}
                                  title={`@all · ${t.allAgents}`}
                                  aria-label="@all"
                                  onClick={() => mention("all")}
                                >
                                  <Users size={14} />
                                </button>
                              )}
                            </div>
                          </>
                        )}
                      </div>
                      <div className="composer-right">
                        {bootstrap && (
                          <ContextRingPicker
                            session={active ?? null}
                            autoCompact={bootstrap.config.auto_compact}
                            running={activeRunning}
                            onCompact={compactActiveSession}
                          />
                        )}
                        {bootstrap && (
                          <UsagePicker
                            enabledProviders={enabledProviders}
                            refreshSignal={usageVersion}
                          />
                        )}
                        {bootstrap && (
                          <PermissionPicker
                            mode={bootstrap.config.permission_mode ?? "full_access"}
                            disabled={!active || activeRunning}
                            onSelect={(permission_mode) => {
                              void saveConfig({
                                ...bootstrap.config,
                                permission_mode,
                              });
                            }}
                          />
                        )}
                        <button
                          type="button"
                          className={`attach-button voice-button${voiceState !== "idle" ? " listening" : ""}`}
                          disabled={!active || !desktop}
                          aria-pressed={voiceState !== "idle"}
                          title={voiceState !== "idle" ? t.voiceStop : t.voiceInput}
                          aria-label={voiceState !== "idle" ? t.voiceStop : t.voiceInput}
                          style={
                            voiceState === "listening"
                              ? ({ "--voice-level": voiceLevel.toFixed(3) } as React.CSSProperties)
                              : undefined
                          }
                          onClick={toggleVoiceInput}
                        >
                          <Mic size={15} />
                        </button>
                        {activeRunning ? (
                          draft.trim() || pendingAttachments.length > 0 ? (
                            <>
                              <button
                                type="button"
                                className="stop-icon-button"
                                title={t.stop}
                                aria-label={t.stop}
                                onClick={cancelActiveRun}
                              >
                                <Square size={12} fill="currentColor" />
                              </button>
                              <button
                                className="primary send"
                                disabled={!active || attachmentBusy}
                                title={t.queueSteerShortcut}
                                aria-label={t.queueSteer}
                              >
                                <ArrowUp size={16} />
                              </button>
                            </>
                          ) : (
                            <button
                              type="button"
                              className="stop-icon-button"
                              title={t.stop}
                              aria-label={t.stop}
                              onClick={cancelActiveRun}
                            >
                              <Square size={12} fill="currentColor" />
                            </button>
                          )
                        ) : (
                          <button
                            className="primary send"
                            disabled={
                              !active ||
                              attachmentBusy ||
                              (!draft.trim() && !pendingAttachments.length)
                            }
                            title={t.sendShortcut}
                            aria-label={t.send}
                          >
                            <ArrowUp size={16} />
                          </button>
                        )}
                      </div>
                    </div>
                  </form>
                </div>
              </div>
        </main>
        {inspector && (
          <Inspector
            key={activeId}
            sessionId={active?.id}
            artifacts={active?.artifacts ?? []}
            messages={active?.messages ?? []}
            sidechatMessages={active?.sidechat_messages ?? EMPTY_MESSAGES}
            sidechatStream={active ? (sidechatStreams[active.id] ?? null) : null}
            sidechatRunning={Boolean(active && sidechatRunning[active.id])}
            sidechatWatchEnabled={Boolean(
              active && sidechatWatchEnabled[active.id],
            )}
            sidechatWatching={Boolean(active && sidechatWatching[active.id])}
            sidechatProvider={active ? activeSidechatProvider : null}
            sidechatError={active ? (sidechatErrors[active.id] ?? "") : ""}
            sidechatRequest={sidechatRequest}
            workspacePath={active?.workspace_path ?? project?.path}
            refreshKey={`${active?.updated_at ?? ""}:${active?.messages.length ?? 0}`}
            bootstrap={bootstrap}
            previewRequest={previewRequest}
            onSelectSidechatProvider={(provider) => {
              rememberSidechatProvider(provider);
            }}
            onToggleSidechatWatch={() => {
              if (active) toggleSidechatWatch(active.id);
            }}
            onSendSidechat={(content, provider, includeMainContext) => {
              if (!active) return;
              void sendSidechatMessage(
                active.id,
                content,
                provider,
                includeMainContext,
              );
            }}
            onCancelSidechat={() => {
              if (active) cancelSidechat(active.id);
            }}
            onClearSidechat={() => {
              if (active) void clearSidechat(active.id);
            }}
            onInsertReference={(text) => insertIntoComposer(text, false)}
            onStartResize={startInspectorResize}
            onResetWidth={resetInspectorWidth}
            close={() => setInspector(false)}
          />
        )}
      </div>
      {contextMenu && (
        <div
          className="context-menu"
          role="menu"
          style={{ left: contextMenu.x, top: contextMenu.y }}
          onPointerDown={(event) => event.stopPropagation()}
        >
          {contextMenu.selection.trim() && (
            <>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const text = contextMenu.selection;
                  setContextMenu(null);
                  void copyTextToClipboard(text);
                }}
              >
                <Copy size={13} /> {t.copySelection}
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const text = contextMenu.selection;
                  setContextMenu(null);
                  insertIntoComposer(text, false);
                }}
              >
                <ClipboardPaste size={13} /> {t.pasteToInput}
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const text = contextMenu.selection;
                  setContextMenu(null);
                  insertIntoComposer(text, true);
                }}
              >
                <Quote size={13} /> {t.quoteToInput}
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const text = contextMenu.selection;
                  setContextMenu(null);
                  openSidechat(text);
                }}
              >
                <MessagesSquare size={13} /> {t.sidechatAskSelection}
              </button>
            </>
          )}
          {contextMenu.messageText && (
            <>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const text = contextMenu.messageText!;
                  setContextMenu(null);
                  void copyTextToClipboard(text);
                }}
              >
                <Copy size={13} /> {t.copyMessage}
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const text = contextMenu.messageText!;
                  setContextMenu(null);
                  insertIntoComposer(text, true);
                }}
              >
                <Quote size={13} /> {t.quoteToInput}
              </button>
            </>
          )}
          {contextMenu.filePath && (
            <>
              {isPreviewablePath(contextMenu.filePath) && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    const targetPath = contextMenu.filePath!;
                    setContextMenu(null);
                    setInspector(true);
                    setPreviewRequest((prev) => ({
                      path: targetPath,
                      seq: (prev?.seq ?? 0) + 1,
                    }));
                  }}
                >
                  <Eye size={13} />
                  <span className="context-menu-label">
                    {t.previewInSidePane}
                  </span>
                </button>
              )}
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const targetPath = contextMenu.filePath!;
                  openFileWithChoice(targetPath, null, false);
                }}
              >
                <ExternalLink size={13} />
                <span className="context-menu-label">
                  {t.openFile}
                  {openWithInfo?.apps.find((a) => a.is_default)?.name ? (
                    <small className="context-menu-hint">
                      {" "}
                      · {openWithInfo.apps.find((a) => a.is_default)?.name}
                    </small>
                  ) : null}
                </span>
              </button>
              <div
                className="context-submenu-wrap"
                onMouseEnter={() => setOpenWithOpen(true)}
                onMouseLeave={(event) => {
                  if (
                    !openWithQuery &&
                    !event.currentTarget.contains(document.activeElement)
                  ) {
                    setOpenWithOpen(false);
                  }
                }}
              >
                <button
                  type="button"
                  role="menuitem"
                  aria-haspopup="menu"
                  aria-expanded={openWithOpen}
                  className={openWithOpen ? "active" : undefined}
                  onClick={() => setOpenWithOpen((v) => !v)}
                >
                  <AppWindow size={13} />
                  <span className="context-menu-label">{t.openWith}</span>
                  <ChevronRight size={13} className="context-submenu-chevron" />
                </button>
                {openWithOpen && (
                  <div
                    className={
                      "context-submenu" +
                      (contextMenu.x > window.innerWidth - 480
                        ? " align-left"
                        : "")
                    }
                    role="menu"
                    aria-label={t.openWith}
                  >
                    <label
                      className="context-default-toggle"
                      onClick={(event) => event.stopPropagation()}
                    >
                      <input
                        type="checkbox"
                        checked={openWithSetDefault}
                        onChange={(event) =>
                          setOpenWithSetDefault(event.target.checked)
                        }
                      />
                      <span>
                        {openWithInfo?.extension
                          ? t.openWithSetDefaultExt.replace(
                              "{ext}",
                              openWithInfo.extension,
                            )
                          : t.openWithSetDefault}
                      </span>
                    </label>
                    <input
                      type="text"
                      className="context-app-search"
                      placeholder={t.openWithSearchPlaceholder}
                      value={openWithQuery}
                      onClick={(event) => event.stopPropagation()}
                      onKeyDown={(event) => event.stopPropagation()}
                      onChange={(event) => setOpenWithQuery(event.target.value)}
                    />
                    <div className="context-sep" />
                    {openWithLoading && !openWithInfo ? (
                      <div className="context-submenu-note">
                        {t.openWithLoading}
                      </div>
                    ) : (
                      <div className="context-submenu-list">
                        {(() => {
                          const q = openWithQuery.trim().toLowerCase();
                          const pool = q
                            ? (openWithInfo?.all_apps ?? openWithInfo?.apps ?? [])
                            : (openWithInfo?.apps ?? []);
                          const filtered = q
                            ? pool.filter(
                                (app) =>
                                  app.name.toLowerCase().includes(q) ||
                                  app.path.toLowerCase().includes(q),
                              )
                            : pool;
                          if (filtered.length === 0) {
                            return (
                              <div className="context-submenu-note">
                                {t.openWithNoMatch}
                              </div>
                            );
                          }
                          return filtered.map((app) => (
                            <button
                              key={app.path}
                              type="button"
                              role="menuitem"
                              className={app.is_default ? "is-default" : undefined}
                              title={app.path}
                              onClick={() =>
                                openFileWithChoice(
                                  contextMenu.filePath!,
                                  app.path,
                                  openWithSetDefault,
                                )
                              }
                            >
                              <span className="context-app-check">
                                {app.is_default ? <Check size={12} /> : null}
                              </span>
                              <span className="context-menu-label">
                                {app.name}
                              </span>
                              {app.is_default && (
                                <span className="context-app-tag">
                                  {t.openWithDefaultTag}
                                </span>
                              )}
                            </button>
                          ));
                        })()}
                      </div>
                    )}
                    <div className="context-sep" />
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() =>
                        chooseOtherAppForFile(
                          contextMenu.filePath!,
                          openWithSetDefault,
                        )
                      }
                    >
                      <FolderOpen size={13} />
                      <span>{t.openWithChooseApp}</span>
                    </button>
                    {openWithInfo?.configured_app && (
                      <button
                        type="button"
                        role="menuitem"
                        onClick={() =>
                          openFileWithChoice(contextMenu.filePath!, null, true)
                        }
                      >
                        <RefreshCw size={12} />
                        <span>{t.openWithResetDefault}</span>
                      </button>
                    )}
                  </div>
                )}
              </div>
            </>
          )}
          {(contextMenu.filePath || active?.workspace_path) && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                const targetPath =
                  contextMenu.filePath ?? active?.workspace_path ?? "";
                setContextMenu(null);
                if (targetPath) {
                  void api
                    .revealInFolder(targetPath, active?.workspace_path)
                    .catch((error) => setError(explain(error)));
                }
              }}
            >
              <FolderOpen size={13} />{" "}
              {contextMenu.filePath
                ? t.revealInFolder
                : t.openWorkspaceInFolder}
            </button>
          )}
          {active && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setContextMenu(null);
                void readTextFromClipboard()
                  .then((text) => {
                    if (text) insertIntoComposer(text, false);
                  })
                  .catch(() => {});
              }}
            >
              <ClipboardPaste size={13} /> {t.pasteClipboardToInput}
            </button>
          )}
        </div>
      )}
      {settings && bootstrap && (
        <Settings
          config={bootstrap.config}
          presets={bootstrap.gemini_cli_presets}
          close={() => setSettings(false)}
          save={saveConfig}
        />
      )}
      <SessionSearchModal
        open={ragModal.open}
        initialQuery={ragModal.query}
        autoRunRag={ragModal.autoRun}
        sessions={sortedAllSessions}
        activeWorkspacePath={project?.path ?? null}
        workspaceNames={workspaceNameMap}
        enabledProviders={enabledProviders}
        defaultProvider={activeSidechatProvider}
        onSelectResult={(sessionId, messageId) => {
          jumpToSession(sessionId, messageId);
        }}
        onClose={() => setRagModal((prev) => ({ ...prev, open: false }))}
      />
      </div>
    </WorkspacePathContext.Provider>
  );
}
