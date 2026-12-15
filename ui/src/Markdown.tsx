import { useTranslations } from "./i18n";
import {
  createContext,
  Fragment,
  memo,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { ReactNode } from "react";
import { createPortal } from "react-dom";

export const WorkspacePathContext = createContext<string | undefined>(undefined);
import { api, desktop } from "./api";
import { parseChoicesJson } from "./choices";
import { MermaidBlock } from "./MermaidBlock";
import { names, ProviderMark } from "./ProviderMark";
import {
  AlertCircle,
  Check,
  CheckCircle2,
  Copy,
  FileCode2,
  FolderOpen,
  ExternalLink,
  Globe,
  MessageSquare,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import type { ImageDataUrl } from "./types";

export async function copyTextToClipboard(text: string): Promise<boolean> {
  if (desktop) {
    try {
      await api.writeClipboardText(text);
      return true;
    } catch {
      /* Fall through to browser clipboard APIs. */
    }
  }
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* Fall through to execCommand fallback. */
  }
  try {
    const field = document.createElement("textarea");
    field.value = text;
    field.style.position = "fixed";
    field.style.opacity = "0";
    field.style.pointerEvents = "none";
    const parent = document.querySelector("dialog[open]") ?? document.body;
    parent.append(field);
    field.focus();
    field.select();
    try {
      return document.execCommand("copy");
    } finally {
      field.remove();
    }
  } catch {
    return false;
  }
}

export async function readTextFromClipboard(): Promise<string> {
  if (desktop) {
    try {
      return await api.readClipboardText();
    } catch {
      /* Fall through to browser clipboard API. */
    }
  }
  if (navigator.clipboard?.readText) {
    return await navigator.clipboard.readText();
  }
  return "";
}

function useCopy(text: string) {
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");
  const timer = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    };
  }, []);

  async function copy() {
    if (timer.current !== null) window.clearTimeout(timer.current);
    const ok = await copyTextToClipboard(text);
    setStatus(ok ? "copied" : "failed");
    timer.current = window.setTimeout(() => {
      setStatus("idle");
      timer.current = null;
    }, 1800);
  }

  return { status, copy };
}

export function CopyButton({
  text,
  title,
  compact = false,
}: {
  text: string;
  title?: string;
  compact?: boolean;
}) {
  const t = useTranslations();
  const { status, copy } = useCopy(text);
  const label =
    status === "copied"
      ? t.copied
      : status === "failed"
        ? t.copyFailed
        : t.copy;

  return (
    <button
      className={
        "copy icon-only" +
        (compact ? " compact" : "") +
        (status !== "idle" ? " copy-" + status : "")
      }
      type="button"
      title={status === "idle" ? (title ?? label) : label}
      aria-label={status === "idle" ? (title ?? label) : label}
      onClick={(event) => {
        event.stopPropagation();
        void copy();
      }}
      aria-live="polite"
    >
      {status === "copied" ? (
        <Check size={13} />
      ) : status === "failed" ? (
        <AlertCircle size={13} />
      ) : (
        <Copy size={13} />
      )}
    </button>
  );
}

export function CodeBlock({ text, label }: { text: string; label?: string }) {
  const t = useTranslations();
  return (
    <div className="code-block">
      <div className="code-top">
        <span>{label ?? t.text}</span>
        <CopyButton text={text} />
      </div>
      <pre>
        <code>{text}</code>
      </pre>
    </div>
  );
}

const codexThread = /codex:\/\/threads\/([0-9a-fA-F-]+)/;

function ThreadPill({
  value,
  id,
  label,
}: {
  value: string;
  id: string;
  label?: string;
}) {
  const t = useTranslations();
  const { status, copy } = useCopy(value);
  const shortId = id.length > 8 ? id.slice(0, 8) + "…" : id;
  return (
    <button
      className="md-thread-link"
      type="button"
      title={`${t.copyThread} · ${shortId}`}
      onClick={copy}
      aria-live="polite"
    >
      {status === "copied" ? <Check size={13} /> : <Terminal size={13} />}
      <span>
        {status === "failed"
          ? t.copyFailed
          : status === "copied"
            ? t.copied
            : (label ?? shortId)}
      </span>
    </button>
  );
}

function resolveRelativeFilePath(
  rawPath: string,
  workspacePath?: string,
): string {
  if (rawPath.startsWith("/") || !workspacePath) return rawPath;
  const baseParts = workspacePath.replace(/\/+$/, "").split("/").filter(Boolean);
  const relParts = rawPath.split("/");
  const stack = [...baseParts];
  for (const part of relParts) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (stack.length > 0) stack.pop();
    } else {
      stack.push(part);
    }
  }
  return "/" + stack.join("/");
}

function isLocalFileLinkUrl(url: string): boolean {
  if (
    url.startsWith("file://") ||
    url.startsWith("./") ||
    url.startsWith("../")
  ) {
    return true;
  }
  if (url.startsWith("/")) {
    return (
      /^\/(?:Users|Volumes|Applications|Library|System|private|tmp|var|opt|etc|usr|bin|sbin|home|root|mnt|srv)\//.test(
        url,
      ) || /\.[a-z0-9]{1,8}(?:#[^\s]*)?(?::\d+(?:-\d+)?)?$/i.test(url)
    );
  }
  if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith("#")) {
    return false;
  }
  // Relative workspace file path like `docs/spec.md#L10` or `src/App.tsx:42`
  return (
    url.includes("/") ||
    /\.[a-z0-9]{1,8}(?:#[^\s]*)?(?::\d+(?:-\d+)?)?$/i.test(url)
  );
}

const IMAGE_EXT_RE = /\.(?:png|jpe?g|webp|gif|bmp|avif|svg|ico)$/i;
const IMAGE_DATA_CACHE = new Map<string, ImageDataUrl>();
const MAX_IMAGE_CACHE = 64;

function getCachedImageData(key: string): ImageDataUrl | undefined {
  const hit = IMAGE_DATA_CACHE.get(key);
  if (!hit) return undefined;
  IMAGE_DATA_CACHE.delete(key);
  IMAGE_DATA_CACHE.set(key, hit);
  return hit;
}

function setCachedImageData(key: string, value: ImageDataUrl) {
  if (IMAGE_DATA_CACHE.has(key)) {
    IMAGE_DATA_CACHE.delete(key);
  } else if (IMAGE_DATA_CACHE.size >= MAX_IMAGE_CACHE) {
    const oldest = IMAGE_DATA_CACHE.keys().next().value;
    if (oldest !== undefined) IMAGE_DATA_CACHE.delete(oldest);
  }
  IMAGE_DATA_CACHE.set(key, value);
}

export function extractLinkedImagePaths(
  content: string,
  workspacePath?: string,
): Array<{ label: string; src: string }> {
  if (!content || !content.includes("](")) return [];
  const embedded = new Set<string>();
  const linked: Array<{ label: string; src: string }> = [];
  const seen = new Set<string>();

  const normalizeKey = (rawUrl: string): string => {
    const trimmed = rawUrl.trim();
    if (/^(?:https?|data|blob):/i.test(trimmed)) return trimmed;
    const cleaned = trimmed.replace(/^file:\/\//i, "").split("#")[0];
    let decoded = cleaned;
    try {
      decoded = decodeURIComponent(cleaned);
    } catch {
      /* keep raw */
    }
    return resolveRelativeFilePath(decoded, workspacePath);
  };

  for (const m of content.matchAll(/!\[[^\]]*\]\(([^)\n]+)\)/g)) {
    embedded.add(normalizeKey(m[1]));
  }

  for (const m of content.matchAll(/(?<!!)\[([^\]]+)\]\(([^)\n]+)\)/g)) {
    const rawLabel = m[1].replace(/^`([^`]+)`$/, "$1").trim();
    const rawUrl = m[2].trim();
    if (!isLocalFileLinkUrl(rawUrl)) continue;
    const cleanPath = rawUrl.replace(/^file:\/\//i, "").split("#")[0];
    if (!IMAGE_EXT_RE.test(cleanPath)) continue;
    const key = normalizeKey(rawUrl);
    if (embedded.has(key) || seen.has(key)) continue;
    seen.add(key);
    linked.push({ label: rawLabel || key.split("/").pop() || "image", src: key });
    if (linked.length >= 6) break;
  }

  return linked;
}

export function MarkdownImage({
  src,
  alt,
  workspacePath: explicitWorkspacePath,
  compact = false,
  optional = false,
  initialDataUrl,
}: {
  src: string;
  alt?: string;
  workspacePath?: string;
  compact?: boolean;
  optional?: boolean;
  initialDataUrl?: string | null;
}) {
  const t = useTranslations();
  const contextWorkspacePath = useContext(WorkspacePathContext);
  const workspacePath = explicitWorkspacePath ?? contextWorkspacePath;
  const trimmedSrc = src.trim();
  const isDirectUrl = /^(?:https?:|data:image\/|blob:)/i.test(trimmedSrc);

  const localPath = (() => {
    if (isDirectUrl) return null;
    const cleaned = trimmedSrc.replace(/^file:\/\//i, "").split("#")[0];
    let decoded = cleaned;
    try {
      decoded = decodeURIComponent(cleaned);
    } catch {
      /* keep raw */
    }
    return resolveRelativeFilePath(decoded, workspacePath);
  })();

  const cacheKey = localPath ? `${workspacePath ?? ""}\0${localPath}` : "";
  const [resolved, setResolved] = useState<ImageDataUrl | null>(() => {
    if (initialDataUrl && localPath) {
      return {
        path: localPath,
        name: localPath.split(/[\\/]/).pop() || alt || "image",
        data_url: initialDataUrl,
      };
    }
    return cacheKey ? (getCachedImageData(cacheKey) ?? null) : null;
  });
  const [failed, setFailed] = useState(false);
  const [zoomed, setZoomed] = useState(false);

  useEffect(() => {
    if (isDirectUrl || !localPath || initialDataUrl) return;
    const cached = getCachedImageData(cacheKey);
    if (cached) {
      setResolved(cached);
      setFailed(false);
      return;
    }
    if (!desktop) {
      setFailed(true);
      return;
    }
    let cancelled = false;
    void api
      .readImageDataUrl(localPath, workspacePath)
      .then((data) => {
        if (cancelled) return;
        setCachedImageData(cacheKey, data);
        setResolved(data);
        setFailed(false);
      })
      .catch(() => {
        if (!cancelled) setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [isDirectUrl, localPath, cacheKey, workspacePath, initialDataUrl]);

  useEffect(() => {
    if (!zoomed) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setZoomed(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [zoomed]);

  const imgSrc = isDirectUrl ? trimmedSrc : (resolved?.data_url ?? "");
  const displayPath = resolved?.path ?? localPath ?? trimmedSrc;
  const caption =
    (alt && alt.trim() && alt.trim().toLowerCase() !== "image"
      ? alt.trim()
      : resolved?.name || displayPath.split(/[\\/]/).pop()) || "image";
  const openUrl = isDirectUrl
    ? trimmedSrc
    : displayPath.startsWith("/")
      ? `file://${encodeURI(displayPath).replace(/#/g, "%23")}`
      : trimmedSrc;

  if (failed) {
    if (optional) return null;
    if (localPath) {
      return (
        <button
          type="button"
          className="md-file-link"
          data-file-path={displayPath}
          title={displayPath}
          onClick={() => void api.openExternalLink(openUrl)}
        >
          <FileCode2 size={13} />
          <span>{caption}</span>
        </button>
      );
    }
    return null;
  }

  if (!imgSrc) {
    if (optional) return null;
    return <span className="md-image-loading">{caption}</span>;
  }

  return (
    <>
      <figure
        className={"md-image-card" + (compact ? " compact" : "")}
        data-file-path={localPath ? displayPath : undefined}
      >
        <img
          src={imgSrc}
          alt={caption}
          loading="lazy"
          onError={() => setFailed(true)}
          onClick={() => setZoomed(true)}
        />
        <figcaption className="md-image-caption">
          <span title={displayPath}>{caption}</span>
          <span className="md-image-actions">
            {localPath && (
              <button
                type="button"
                className="icon-button"
                title={t.revealInFolder}
                aria-label={t.revealInFolder}
                onClick={(event) => {
                  event.stopPropagation();
                  void api.revealInFolder(displayPath, workspacePath);
                }}
              >
                <FolderOpen size={12} />
              </button>
            )}
            <button
              type="button"
              className="icon-button"
              title={t.openFile}
              aria-label={t.openFile}
              onClick={(event) => {
                event.stopPropagation();
                void api.openExternalLink(openUrl);
              }}
            >
              <ExternalLink size={12} />
            </button>
          </span>
        </figcaption>
      </figure>
      {zoomed &&
        createPortal(
          <div
            className="md-image-lightbox"
            role="dialog"
            aria-modal="true"
            aria-label={caption}
            onClick={() => setZoomed(false)}
          >
            <div
              className="md-image-lightbox-inner"
              onClick={(event) => event.stopPropagation()}
            >
              <div className="md-image-lightbox-bar">
                <span title={displayPath}>{caption}</span>
                <div className="md-image-lightbox-actions">
                  {localPath && (
                    <button
                      type="button"
                      className="icon-button"
                      title={t.revealInFolder}
                      aria-label={t.revealInFolder}
                      onClick={() =>
                        void api.revealInFolder(displayPath, workspacePath)
                      }
                    >
                      <FolderOpen size={14} />
                    </button>
                  )}
                  <button
                    type="button"
                    className="icon-button"
                    title={t.openFile}
                    aria-label={t.openFile}
                    onClick={() => void api.openExternalLink(openUrl)}
                  >
                    <ExternalLink size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-button"
                    title={t.closeDialog}
                    aria-label={t.closeDialog}
                    onClick={() => setZoomed(false)}
                  >
                    <X size={15} />
                  </button>
                </div>
              </div>
              <img src={imgSrc} alt={caption} />
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}

function inline(
  text: string,
  workspacePath?: string,
  depth = 0,
): ReactNode {
  return text
    .split(
      /(!\[[^\]]*\]\([^)\n]+?\)|\[[^\]]+\]\([^)\n]+?\)|`[^`]+`|\*\*(?:(?!\*\*).)+\*\*|~~(?:(?!~~).)+~~|\*(?!\s)(?:(?!\*).)+(?<!\s)\*)/g,
    )
    .map((part, key) => {
      if (!part) return null;
      const img = part.match(/^!\[([^\]]*)\]\((.+)\)$/);
      if (img) {
        const [, rawAlt, rawUrl] = img;
        return (
          <MarkdownImage
            key={key}
            alt={rawAlt}
            src={rawUrl}
            workspacePath={workspacePath}
          />
        );
      }
      const link = part.match(/^\[([^\]]+)\]\((.+)\)$/);
      if (link) {
        const [, rawLabel, rawUrl] = link;
        const url = rawUrl.trim();
        const label = rawLabel.replace(/^`([^`]+)`$/, "$1");
        if (url.startsWith("agentdance://session/")) {
          const sessionId = url.slice("agentdance://session/".length).trim();
          const shortId = sessionId.slice(0, 8);
          return (
            <button
              key={key}
              type="button"
              className="md-file-link md-session-link"
              title={url}
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                window.dispatchEvent(
                  new CustomEvent("agentdance:open-session", {
                    detail: { sessionId },
                  }),
                );
              }}
            >
              <MessageSquare size={12} />
              <span>{label}</span>
              <small>#{shortId}</small>
            </button>
          );
        }
        if (url.startsWith("codex:") && url.match(codexThread)?.[0] !== url)
          return <Fragment key={key}>{part}</Fragment>;
        if (isLocalFileLinkUrl(url)) {
          const hashFragment = url.match(/#L(\d+)(?:-L?(\d+))?$/);
          const colonFragment = hashFragment
            ? null
            : url.match(/:(\d+)(?:-(\d+))?$/);
          const fragment = hashFragment ?? colonFragment;
          const rawPath = url
            .replace(/^file:\/\//, "")
            .split("#")[0]
            .replace(/:(\d+)(?:-(\d+))?$/, "");
          let decodedPath = rawPath;
          try {
            decodedPath = decodeURIComponent(rawPath);
          } catch {
            /* Keep malformed paths readable. */
          }
          const resolvedPath = resolveRelativeFilePath(
            decodedPath,
            workspacePath,
          );
          const normalizedFileUrl = resolvedPath.startsWith("/")
            ? `file://${encodeURI(resolvedPath).replace(/#/g, "%23")}${hashFragment?.[0] ?? ""}`
            : colonFragment
              ? `file://${resolvedPath}`
              : url;
          // Avoid duplicate line suffix if label already ends with `#L78` or `:78`.
          const displayLabel = fragment
            ? label.replace(/(?:#L\d+(?:-L?\d+)?|:\d+(?:-\d+)?)$/, "") || label
            : label;
          return (
            <button
              key={key}
              type="button"
              className="md-file-link"
              data-file-path={resolvedPath}
              title={resolvedPath}
              onClick={(event) => {
                if (event.metaKey || event.ctrlKey) {
                  event.preventDefault();
                  event.stopPropagation();
                  void api.revealInFolder(resolvedPath, workspacePath);
                  return;
                }
                void api.openExternalLink(normalizedFileUrl);
              }}
            >
              <FileCode2 size={13} />
              <span>{displayLabel}</span>
              {fragment && (
                <small>
                  :{fragment[1]}
                  {fragment[2] ? `-${fragment[2]}` : ""}
                </small>
              )}
            </button>
          );
        }
        return (
          <a
            key={key}
            className="md-web-link"
            href={url}
            onClick={(event) => {
              event.preventDefault();
              void api.openExternalLink(url);
            }}
          >
            {label}
            <ExternalLink size={12} />
          </a>
        );
      }
      if (part.startsWith("`") && part.endsWith("`") && part.length > 2) {
        return <code key={key}>{part.slice(1, -1)}</code>;
      }
      if (part.startsWith("**") && part.endsWith("**") && part.length > 4) {
        const inner = part.slice(2, -2);
        return (
          <strong key={key}>
            {depth < 4 ? inline(inner, workspacePath, depth + 1) : inner}
          </strong>
        );
      }
      if (part.startsWith("~~") && part.endsWith("~~") && part.length > 4) {
        const inner = part.slice(2, -2);
        return (
          <del key={key}>
            {depth < 4 ? inline(inner, workspacePath, depth + 1) : inner}
          </del>
        );
      }
      if (part.startsWith("*") && part.endsWith("*") && part.length > 2) {
        const inner = part.slice(1, -1);
        return (
          <em key={key}>
            {depth < 4 ? inline(inner, workspacePath, depth + 1) : inner}
          </em>
        );
      }
      return <Fragment key={key}>{part}</Fragment>;
    });
}

const fence = /^\s*```\s*([^`]*)$/;
const heading = /^\s*(#{1,6})\s+(.+)/;
const hrRule = /^\s*(?:---+|\*\*\*+|___+)\s*$/;
const blockquoteLine = /^\s*>\s?(.*)$/;
const directiveLine = /^\s*::([a-z][a-z0-9_-]*)\{([^}\n]*)\}\s*$/i;
const list = /^(\s*)([-+*]|\d+\.)\s+(.+)/;
const tableSeparator = /^\s*\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)*\|?\s*$/;

function parseDirectiveAttrs(raw: string): Record<string, string> {
  const attrs: Record<string, string> = {};
  const attrRe = /([a-zA-Z0-9_-]+)\s*=\s*(?:"((?:\\.|[^"])*)"|'((?:\\.|[^'])*)'|([^\s}]+))/g;
  let match: RegExpExecArray | null;
  while ((match = attrRe.exec(raw)) !== null) {
    const key = match[1].toLowerCase();
    const val = (match[2] ?? match[3] ?? match[4] ?? "").replace(/\\(["'\\])/g, "$1");
    attrs[key] = val;
  }
  return attrs;
}

function DirectiveCard({
  name,
  rawAttrs,
  workspacePath,
}: {
  name: string;
  rawAttrs: string;
  workspacePath?: string;
}) {
  const attrs = parseDirectiveAttrs(rawAttrs);
  const lower = name.toLowerCase();
  const title =
    attrs.title ||
    attrs.label ||
    attrs.summary ||
    attrs.message ||
    attrs.text ||
    name.replace(/[-_]+/g, " ");
  const detail = attrs.detail || attrs.subtitle || attrs.description;
  const imageSrc = attrs.image || attrs.screenshot || (attrs.src && IMAGE_EXT_RE.test(attrs.src) ? attrs.src : undefined) || (attrs.path && IMAGE_EXT_RE.test(attrs.path) ? attrs.path : undefined);
  const linkUrl = attrs.url || attrs.href;

  const isFailed =
    /fail|error|abort|denied/i.test(lower) ||
    /unavailable|failed|error/i.test(title);
  const isComplete = /complete|done|success|verified/i.test(lower) && !isFailed;
  const isBrowser = lower.startsWith("browser");
  const isTerminal = /^(?:terminal|shell|cmd|command|exec)/.test(lower);

  const badge = isBrowser
    ? "Browser"
    : isTerminal
      ? "Terminal"
      : name
          .replace(/[-_](?:complete|done|success|failed|error|start|started)$/i, "")
          .replace(/[-_]+/g, " ")
          .replace(/\b\w/g, (c) => c.toUpperCase());

  const LeadIcon = isBrowser ? Globe : isTerminal ? Terminal : Wrench;

  return (
    <div
      className={
        "md-directive-card" +
        (isFailed ? " tone-warn" : isComplete ? " tone-done" : "")
      }
      data-directive={name}
    >
      <div className="md-directive-row">
        <span className="md-directive-badge">
          <LeadIcon size={12} />
          <span>{badge}</span>
        </span>
        <span className="md-directive-title">{title}</span>
        {detail && <span className="md-directive-detail">{detail}</span>}
        <span className="md-directive-tail">
          {linkUrl && (
            <button
              type="button"
              className="icon-button"
              title={linkUrl}
              aria-label={linkUrl}
              onClick={() => void api.openExternalLink(linkUrl)}
            >
              <ExternalLink size={12} />
            </button>
          )}
          {isFailed ? (
            <AlertCircle size={13} className="md-directive-status warn" />
          ) : isComplete ? (
            <CheckCircle2 size={13} className="md-directive-status ok" />
          ) : null}
        </span>
      </div>
      {imageSrc && (
        <div className="md-directive-media">
          <MarkdownImage
            src={imageSrc}
            alt={title}
            workspacePath={workspacePath}
            compact
          />
        </div>
      )}
    </div>
  );
}

function splitTableRow(row: string): string[] {
  let trimmed = row.trim();
  if (trimmed.startsWith("|")) trimmed = trimmed.slice(1);
  if (trimmed.endsWith("|") && !trimmed.endsWith("\\|"))
    trimmed = trimmed.slice(0, -1);
  const cells: string[] = [];
  let current = "";
  let inCode = false;
  for (let i = 0; i < trimmed.length; i++) {
    const ch = trimmed[i];
    if (ch === "\\" && i + 1 < trimmed.length && trimmed[i + 1] === "|") {
      current += "|";
      i++;
      continue;
    }
    if (ch === "`") {
      inCode = !inCode;
      current += ch;
      continue;
    }
    if (ch === "|" && !inCode) {
      cells.push(current.trim());
      current = "";
      continue;
    }
    current += ch;
  }
  cells.push(current.trim());
  return cells;
}

function isTableStart(lines: string[], index: number): boolean {
  if (index + 1 >= lines.length) return false;
  const header = lines[index];
  const sep = lines[index + 1];
  if (!header.includes("|") || !sep.includes("-")) return false;
  if (!tableSeparator.test(sep)) return false;
  const headerCells = splitTableRow(header);
  const sepCells = splitTableRow(sep);
  return (
    headerCells.length >= 1 &&
    sepCells.length >= 1 &&
    (headerCells.length === sepCells.length || sep.includes("|"))
  );
}

function parseAlignments(sep: string): Array<"left" | "center" | "right" | undefined> {
  return splitTableRow(sep).map((cell) => {
    const left = cell.startsWith(":");
    const right = cell.endsWith(":");
    if (left && right) return "center";
    if (right) return "right";
    if (left) return "left";
    return undefined;
  });
}

function parseDelegation(value: unknown) {
  if (!value || typeof value !== "object") return;
  const {
    agent,
    provider,
    role,
    task,
    thread_id,
    session_id,
    conversation_id,
  } = value as Record<string, unknown>;
  const name = agent ?? provider;
  if (typeof name !== "string" || typeof task !== "string") return;
  const normalized = name.trim().toLowerCase();
  const target =
    normalized === "agy" || normalized === "antigravity"
      ? "gemini"
      : normalized;
  if (target !== "gemini" && target !== "codex" && target !== "claude") return;
  const id = thread_id ?? session_id ?? conversation_id;
  const thread =
    (typeof id === "string" && id.trim()) ||
    (target === "codex" ? task.match(codexThread)?.[1] : undefined);
  return {
    target,
    role: typeof role === "string" ? role : undefined,
    task,
    thread,
  } as const;
}

function DelegationBlock({ text, label }: { text: string; label: string }) {
  const t = useTranslations();
  let entries: unknown[];
  try {
    const json: unknown = JSON.parse(text);
    entries = Array.isArray(json) ? json : [json];
  } catch {
    return <CodeBlock text={text} label={label} />;
  }
  return (
    <div className="delegation-list">
      {entries.map((entry, index) => {
        const delegation = parseDelegation(entry);
        if (!delegation) {
          return (
            <p className="delegate-invalid" key={index}>
              {t.invalidDelegation}
            </p>
          );
        }
        const { target, role, task, thread } = delegation;
        return (
          <section
            className="delegate-card"
            key={index}
            aria-label={t.delegation}
          >
            <div className="delegate-header">
              <ProviderMark provider={target} />
              <strong>{names[target]}</strong>
              <span className="delegate-role">{role ?? t.subagent}</span>
              {thread && (
                <ThreadPill
                  value={
                    target === "codex" ? `codex://threads/${thread}` : thread
                  }
                  id={thread}
                />
              )}
            </div>
            <div className="delegate-task">
              <Markdown content={task} allowDelegation={false} />
            </div>
          </section>
        );
      })}
    </div>
  );
}

export const Markdown = memo(function Markdown({
  content,
  allowDelegation = true,
  workspacePath: explicitWorkspacePath,
}: {
  content: string;
  allowDelegation?: boolean;
  workspacePath?: string;
}) {
  const t = useTranslations();
  const contextWorkspacePath = useContext(WorkspacePathContext);
  const workspacePath = explicitWorkspacePath ?? contextWorkspacePath;
  const codeLabel = t.code;
  const blocks = useMemo(() => {
    const lines = content.split(/\r?\n/);
    const out: ReactNode[] = [];

    for (let index = 0; index < lines.length; ) {
      const key = index;
      const line = lines[index++];
      if (!line.trim()) continue;

      const opening = line.match(fence);
      if (opening) {
        const label = opening[1].trim();
        const isDelegation =
          allowDelegation && /^(?:json\s+)?delegate$/i.test(label);
        const isChoices = /^(?:json\s+)?choices$/i.test(label);
        const closingFence =
          isDelegation || isChoices ? /^\s*```/ : /^\s*```\s*$/;
        const code = [];
        while (index < lines.length && !closingFence.test(lines[index]))
          code.push(lines[index++]);
        if (index < lines.length) index++;
        const text = code.join("\n");
        if (isChoices) {
          const preview = parseChoicesJson(text);
          if (preview.length > 0) {
            out.push(
              <div className="quick-choices readonly" key={key}>
                {preview.map((q, qi) => (
                  <div className="quick-choice-group" key={qi}>
                    {q.question && (
                      <div className="quick-choice-question">{q.question}</div>
                    )}
                    <div className="quick-choice-chips">
                      {q.options.map((opt, oi) => (
                        <span className="quick-choice-chip" key={oi}>
                          {opt.label}
                        </span>
                      ))}
                    </div>
                  </div>
                ))}
              </div>,
            );
          }
          continue;
        }
        const isMermaid = /^mermaid$/i.test(label);
        out.push(
          isDelegation ? (
            <DelegationBlock key={key} text={text} label={label} />
          ) : isMermaid ? (
            <MermaidBlock key={key} code={text} />
          ) : (
            <CodeBlock key={key} text={text} label={label || codeLabel} />
          ),
        );
        continue;
      }

      if (hrRule.test(line)) {
        out.push(<hr className="md-hr" key={key} />);
        continue;
      }

      const directive = line.match(directiveLine);
      if (directive) {
        out.push(
          <DirectiveCard
            key={key}
            name={directive[1]}
            rawAttrs={directive[2]}
            workspacePath={workspacePath}
          />,
        );
        continue;
      }

      const quoteMatch = line.match(blockquoteLine);
      if (quoteMatch) {
        const quoteLines = [quoteMatch[1]];
        while (index < lines.length) {
          const nextQuote = lines[index].match(blockquoteLine);
          if (!nextQuote) break;
          quoteLines.push(nextQuote[1]);
          index++;
        }
        out.push(
          <blockquote className="md-quote" key={key}>
            <Markdown
              content={quoteLines.join("\n")}
              allowDelegation={false}
              workspacePath={workspacePath}
            />
          </blockquote>,
        );
        continue;
      }

      const title = line.match(heading);
      if (title) {
        const Tag = (["h1", "h2", "h3", "h4", "h5", "h6"] as const)[
          title[1].length - 1
        ];
        out.push(<Tag key={key}>{inline(title[2], workspacePath)}</Tag>);
        continue;
      }

      const item = line.match(list);
      if (item) {
        const ordered = item[2].endsWith(".");
        const Tag = ordered ? "ol" : "ul";
        const baseIndent = item[1].length;
        const items: Array<{ text: string; indent: number }> = [
          { text: item[3], indent: 0 },
        ];
        while (index < lines.length) {
          const next = lines[index].match(list);
          if (!next || next[2].endsWith(".") !== ordered) break;
          const level = Math.max(
            0,
            Math.min(3, Math.floor((next[1].length - baseIndent) / 2)),
          );
          items.push({ text: next[3], indent: level });
          index++;
        }
        out.push(
          <Tag key={key} start={ordered ? parseInt(item[2], 10) : undefined}>
            {items.map((entry, i) => {
              const task = !ordered
                ? entry.text.match(/^\[([ xX])\]\s+(.+)$/)
                : null;
              return (
                <li
                  key={i}
                  className={task ? "md-task-item" : undefined}
                  style={
                    entry.indent > 0
                      ? { marginLeft: `${entry.indent * 16}px` }
                      : undefined
                  }
                >
                  {task ? (
                    <>
                      <input
                        type="checkbox"
                        className="md-task-checkbox"
                        checked={task[1].toLowerCase() === "x"}
                        readOnly
                      />
                      <span>{inline(task[2], workspacePath)}</span>
                    </>
                  ) : (
                    inline(entry.text, workspacePath)
                  )}
                </li>
              );
            })}
          </Tag>,
        );
        continue;
      }

      if (isTableStart(lines, key)) {
        const headers = splitTableRow(line);
        const alignments = parseAlignments(lines[index++]);
        const rows: string[][] = [];
        while (
          index < lines.length &&
          lines[index].trim() &&
          lines[index].includes("|") &&
          !fence.test(lines[index]) &&
          !heading.test(lines[index]) &&
          !hrRule.test(lines[index])
        ) {
          rows.push(splitTableRow(lines[index++]));
        }
        const cols = Math.max(
          headers.length,
          alignments.length,
          ...rows.map((r) => r.length),
        );
        out.push(
          <div className="md-table-wrap" key={key}>
            <table className="md-table">
              <thead>
                <tr>
                  {Array.from({ length: cols }, (_, c) => (
                    <th key={c} style={{ textAlign: alignments[c] }}>
                      {inline(headers[c] ?? "", workspacePath)}
                    </th>
                  ))}
                </tr>
              </thead>
              {rows.length > 0 && (
                <tbody>
                  {rows.map((row, r) => (
                    <tr key={r}>
                      {Array.from({ length: cols }, (_, c) => (
                        <td key={c} style={{ textAlign: alignments[c] }}>
                          {inline(row[c] ?? "", workspacePath)}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              )}
            </table>
          </div>,
        );
        continue;
      }

      const paragraph = [line];
      while (
        index < lines.length &&
        lines[index].trim() &&
        !fence.test(lines[index]) &&
        !heading.test(lines[index]) &&
        !hrRule.test(lines[index]) &&
        !directiveLine.test(lines[index]) &&
        !blockquoteLine.test(lines[index]) &&
        !list.test(lines[index]) &&
        !isTableStart(lines, index)
      ) {
        paragraph.push(lines[index++]);
      }
      out.push(<p key={key}>{inline(paragraph.join("\n"), workspacePath)}</p>);
    }
    return out;
  }, [content, allowDelegation, workspacePath, codeLabel]);
  return <div className="markdown">{blocks}</div>;
});
