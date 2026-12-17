import { memo, useEffect, useMemo, useRef, useState } from "react";
import {
  Code2,
  ExternalLink,
  Eye,
  FileCode2,
  Monitor,
  RefreshCw,
  Smartphone,
  Tablet,
} from "lucide-react";
import { api } from "./api";
import { buildVisualizationDocument, CopyButton, Markdown } from "./Markdown";
import { useTranslations } from "./i18n";
import type { Artifact, Message, PreviewFileData } from "./types";

const PREVIEW_FILE_RE = /\.(?:html?|md|markdown|mdx|svg)$/i;
// Linear-time extension anchor: matches ONLY previewable extensions with zero nested quantifiers.
const PREVIEW_EXT_RE = /\.(?:html?|md|markdown|mdx|svg)(?=$|[\s"'`<>()[\],;，；:#?])/gi;
const MAX_SESSION_PREVIEW_CANDIDATES = 80;
const MAX_PATH_LOOKBACK = 260;

const messagePathCache = new WeakMap<Message, string[]>();
const previewFileCache = new Map<string, PreviewFileData>();
const MAX_PREVIEW_FILE_CACHE = 24;

function getCachedPreviewFile(key: string): PreviewFileData | undefined {
  return previewFileCache.get(key);
}

function setCachedPreviewFile(key: string, data: PreviewFileData) {
  if (previewFileCache.has(key)) {
    previewFileCache.delete(key);
  } else if (previewFileCache.size >= MAX_PREVIEW_FILE_CACHE) {
    const oldest = previewFileCache.keys().next().value;
    if (oldest !== undefined) previewFileCache.delete(oldest);
  }
  previewFileCache.set(key, data);
}

export function isPreviewablePath(path: string | null | undefined): boolean {
  if (!path) return false;
  const clean = path.split("#")[0].replace(/:\d+(?:-\d+)?$/, "");
  return PREVIEW_FILE_RE.test(clean);
}

function cleanCandidatePath(raw: string): string | null {
  let value = raw.trim().replace(/^@+/, "").replace(/^['"`]+|['"`]+$/g, "");
  if (!value) return null;
  if (/^(?:https?|mailto|codex|data|blob):/i.test(value)) return null;
  if (value.toLowerCase().startsWith("file://")) {
    value = value.slice("file://".length);
    try {
      value = decodeURIComponent(value);
    } catch {
      // Keep original if percent-encoding is malformed.
    }
  }
  value = value.split("#")[0].replace(/:\d+(?:-\d+)?$/, "").trim();
  if (!value || !isPreviewablePath(value)) return null;
  return value;
}

const TOKEN_STOP_RE = /[\s"'`<>()[\],;，；：（）「」《》【】=]/;

function extractPathsFromText(text: string | null | undefined, out: string[], seen: Set<string>) {
  if (!text || out.length >= MAX_SESSION_PREVIEW_CANDIDATES) return;

  PREVIEW_EXT_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = PREVIEW_EXT_RE.exec(text)) !== null) {
    if (out.length >= MAX_SESSION_PREVIEW_CANDIDATES) break;
    const extEnd = match.index + match[0].length;
    const nextChar = text[extEnd];
    const minStart = Math.max(0, match.index - MAX_PATH_LOOKBACK);

    let start = match.index;
    if (nextChar === '"') {
      // Quoted path (may contain spaces, e.g. tool JSON arguments).
      const openQuote = text.lastIndexOf('"', match.index - 1);
      if (openQuote >= minStart) {
        const newline = text.indexOf("\n", openQuote);
        if (newline === -1 || newline > extEnd) {
          start = openQuote + 1;
        }
      }
    }

    if (start === match.index) {
      let i = match.index - 1;
      while (i >= minStart) {
        const ch = text[i];
        if (TOKEN_STOP_RE.test(ch)) break;
        if (ch === ":" && text.slice(Math.max(0, i - 6), i + 3).toLowerCase().includes("://")) {
          // Keep scheme prefix (`file://` or `https://`) so cleanCandidatePath can filter or strip it.
          i -= 1;
          continue;
        }
        if (ch === ":") break;
        i -= 1;
      }
      start = i + 1;
    }

    let raw = text.slice(start, extEnd);
    if (!raw) continue;
    // Handle `file://` if stopped right after `//` or scheme prefix.
    if (start >= 7 && text.slice(start - 7, start).toLowerCase() === "file://") {
      raw = "file://" + raw;
    } else if (
      (start >= 7 && text.slice(start - 7, start).toLowerCase() === "http://") ||
      (start >= 8 && text.slice(start - 8, start).toLowerCase() === "https://")
    ) {
      continue;
    }

    const cleaned = cleanCandidatePath(raw);
    if (cleaned && !seen.has(cleaned)) {
      seen.add(cleaned);
      out.push(cleaned);
    }
  }
}

function extractPathsFromMessage(msg: Message): string[] {
  const cached = messagePathCache.get(msg);
  if (cached) return cached;

  const found: string[] = [];
  const seen = new Set<string>();

  if (msg.attachments?.length) {
    for (const attachment of msg.attachments) {
      const cleaned = cleanCandidatePath(attachment.path);
      if (cleaned && !seen.has(cleaned)) {
        seen.add(cleaned);
        found.push(cleaned);
      }
    }
  }
  extractPathsFromText(msg.content, found, seen);
  extractPathsFromText(msg.thinking, found, seen);

  messagePathCache.set(msg, found);
  return found;
}

export function extractSessionPreviewPaths(messages: Message[]): string[] {
  const candidates: string[] = [];
  const seen = new Set<string>();

  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const paths = extractPathsFromMessage(messages[i]);
    for (const path of paths) {
      if (seen.has(path)) continue;
      seen.add(path);
      candidates.push(path);
      if (candidates.length >= MAX_SESSION_PREVIEW_CANDIDATES) {
        return candidates;
      }
    }
  }

  return candidates;
}

function formatPreviewLabel(target: string, workspacePath?: string): string {
  const base = workspacePath?.replace(/\/+$/, "");
  if (base && target.startsWith(base + "/")) {
    return target.slice(base.length + 1);
  }
  return target.split(/[\\/]/).pop() || target;
}

export function isHtmlArtifact(artifact: Artifact): boolean {
  const title = artifact.title.trim().toLowerCase();
  if (
    title === "html" ||
    title === "htm" ||
    title === "svg" ||
    title.endsWith(".html") ||
    title.endsWith(".htm") ||
    title.endsWith(".svg")
  ) {
    return true;
  }
  const head = artifact.content.trim().slice(0, 160).toLowerCase();
  return (
    head.startsWith("<!doctype html") ||
    head.startsWith("<html") ||
    head.startsWith("<svg")
  );
}

export type PreviewViewport = "full" | "tablet" | "mobile";

export const HtmlSandboxFrame = memo(function HtmlSandboxFrame({
  html,
  viewport = "full",
  reloadKey = 0,
}: {
  html: string;
  viewport?: PreviewViewport;
  reloadKey?: number;
}) {
  const [blobUrl, setBlobUrl] = useState<string>("");

  useEffect(() => {
    const trimmed = html.trim();
    const isDark =
      typeof document !== "undefined" &&
      document.documentElement.dataset.theme === "dark";
    const doc =
      trimmed.startsWith("<svg") && !trimmed.toLowerCase().includes("<html")
        ? `<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0;height:100%;display:grid;place-items:center;background:#fff;}</style></head><body>${html}</body></html>`
        : buildVisualizationDocument(html, isDark);
    const url = URL.createObjectURL(
      new Blob([doc], { type: "text/html;charset=utf-8" }),
    );
    setBlobUrl(url);
    return () => {
      URL.revokeObjectURL(url);
    };
  }, [html, reloadKey]);

  const widthClass =
    viewport === "mobile"
      ? " viewport-mobile"
      : viewport === "tablet"
        ? " viewport-tablet"
        : "";

  return (
    <div className={"preview-stage" + widthClass}>
      {blobUrl && (
        <iframe
          key={`${blobUrl}:${reloadKey}`}
          className="preview-iframe"
          src={blobUrl}
          sandbox="allow-scripts allow-forms allow-modals allow-popups"
          title="HTML Preview"
        />
      )}
    </div>
  );
});

const MemoPreviewMarkdown = memo(function MemoPreviewMarkdown({
  content,
}: {
  content: string;
}) {
  return (
    <div className="preview-markdown-body">
      <Markdown content={content} />
    </div>
  );
});

type PreviewSource =
  | { kind: "file"; id: string; label: string; target: string; badge: "HTML" | "MD" }
  | { kind: "artifact"; id: string; label: string; artifact: Artifact; badge: "HTML" | "MD" };

export function LivePreviewPane({
  active = true,
  workspacePath,
  messages,
  artifacts,
  requestedPath,
  refreshKey,
}: {
  active?: boolean;
  workspacePath?: string;
  messages: Message[];
  artifacts: Artifact[];
  requestedPath: string | null;
  refreshKey?: string;
}) {
  const t = useTranslations();
  const [sessionFiles, setSessionFiles] = useState<string[]>([]);
  const [selectedId, setSelectedId] = useState<string>("");
  const [fileData, setFileData] = useState<PreviewFileData | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showSource, setShowSource] = useState(false);
  const [viewport, setViewport] = useState<PreviewViewport>("full");
  const [reloadKey, setReloadKey] = useState(0);
  const lastModifiedRef = useRef<number>(-1);
  const lastPathRef = useRef<string>("");
  const inFlightRef = useRef<boolean>(false);

  const candidatePaths = useMemo(
    () => (active ? extractSessionPreviewPaths(messages) : []),
    // Only recompute when tab is active so background message updates stay free.
    [active, messages],
  );
  const candidatesKey = useMemo(
    () => candidatePaths.join("\n"),
    [candidatePaths],
  );

  useEffect(() => {
    if (!active) return;
    if (!candidatePaths.length) {
      setSessionFiles([]);
      return;
    }
    let cancelled = false;
    void api
      .filterExistingPreviewFiles(candidatePaths, workspacePath)
      .then((files) => {
        if (!cancelled) setSessionFiles(files);
      })
      .catch(() => {
        if (!cancelled) setSessionFiles([]);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, candidatesKey, workspacePath, refreshKey]);

  const sources = useMemo<PreviewSource[]>(() => {
    const list: PreviewSource[] = [];
    const seen = new Set<string>();

    const pushFile = (target: string, label: string) => {
      const id = `file:${target}`;
      if (seen.has(id)) return;
      seen.add(id);
      const isHtml = /\.(?:html?|svg)$/i.test(target);
      list.push({
        kind: "file",
        id,
        label,
        target,
        badge: isHtml ? "HTML" : "MD",
      });
    };

    if (requestedPath && isPreviewablePath(requestedPath)) {
      const base = workspacePath?.replace(/\/+$/, "");
      const normalized =
        !requestedPath.startsWith("/") && base
          ? `${base}/${requestedPath.replace(/^\.\//, "")}`
          : requestedPath;
      const canonicalMatch = sessionFiles.find(
        (f) => f === requestedPath || f === normalized,
      );
      const target = canonicalMatch ?? requestedPath;
      pushFile(target, formatPreviewLabel(target, workspacePath));
      if (canonicalMatch && canonicalMatch !== requestedPath) {
        seen.add(`file:${requestedPath}`);
      }
      if (normalized !== target) {
        seen.add(`file:${normalized}`);
      }
    }

    for (const abs of sessionFiles) {
      pushFile(abs, formatPreviewLabel(abs, workspacePath));
    }

    for (const item of [...artifacts].reverse()) {
      if (item.title.trim().toLowerCase() === "delegate") continue;
      if (isHtmlArtifact(item)) {
        list.push({
          kind: "artifact",
          id: `artifact:${item.id}`,
          label: `${item.title} (${t.artifacts})`,
          artifact: item,
          badge: "HTML",
        });
      } else if (
        item.title.trim().toLowerCase() === "markdown" ||
        item.title.trim().toLowerCase() === "md" ||
        /```mermaid/i.test(item.content)
      ) {
        list.push({
          kind: "artifact",
          id: `artifact:${item.id}`,
          label: `${item.title} (${t.artifacts})`,
          artifact: item,
          badge: "MD",
        });
      }
    }

    return list;
  }, [requestedPath, sessionFiles, artifacts, workspacePath, t.artifacts]);

  useEffect(() => {
    if (requestedPath && isPreviewablePath(requestedPath)) {
      setSelectedId(`file:${requestedPath}`);
      setShowSource(false);
    }
  }, [requestedPath]);

  const activeSource =
    sources.find((s) => s.id === selectedId) ?? sources[0] ?? null;

  async function fetchFile(target: string, force: boolean) {
    if (inFlightRef.current && !force) return;
    inFlightRef.current = true;

    const cacheKey = `${workspacePath ?? ""}\0${target}`;
    const cached = getCachedPreviewFile(cacheKey);
    if (force && cached && lastPathRef.current !== cached.path) {
      lastPathRef.current = cached.path;
      lastModifiedRef.current = cached.modified_ms;
      setFileData(cached);
      setError(null);
    } else if (force && !cached) {
      setLoading(true);
    }

    const knownMs =
      !force && lastModifiedRef.current > 0
        ? lastModifiedRef.current
        : force && cached && cached.modified_ms > 0
          ? cached.modified_ms
          : undefined;

    try {
      const data = await api.readPreviewFile(target, workspacePath, knownMs);
      if (data.unchanged) {
        setError(null);
        return;
      }
      if (
        force ||
        data.path !== lastPathRef.current ||
        data.modified_ms !== lastModifiedRef.current
      ) {
        lastPathRef.current = data.path;
        lastModifiedRef.current = data.modified_ms;
        setCachedPreviewFile(cacheKey, data);
        setFileData(data);
        setError(null);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      inFlightRef.current = false;
      if (force) setLoading(false);
    }
  }

  useEffect(() => {
    if (!active) return;
    if (!activeSource || activeSource.kind !== "file") {
      setFileData(null);
      setError(null);
      lastPathRef.current = "";
      lastModifiedRef.current = -1;
      return;
    }
    const target = activeSource.target;
    void fetchFile(target, true);
    const interval = window.setInterval(() => {
      if (document.hidden) return;
      void fetchFile(target, false);
    }, 1500);
    return () => window.clearInterval(interval);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, activeSource?.id, workspacePath]);

  if (!activeSource) {
    return (
      <div className="inspector-empty">
        <span className="inspector-empty-icon">
          <Eye size={20} strokeWidth={1.7} />
        </span>
        <strong>{t.previewEmpty}</strong>
        <p className="muted preview-empty-hint">{t.previewEmptyHint}</p>
      </div>
    );
  }

  const content =
    activeSource.kind === "artifact"
      ? activeSource.artifact.content
      : (fileData?.content ?? "");
  const isHtml =
    activeSource.kind === "artifact"
      ? activeSource.badge === "HTML"
      : fileData
        ? fileData.kind === "html"
        : activeSource.badge === "HTML";

  return (
    <div className="preview-pane">
      <div className="preview-toolbar">
        <select
          className="preview-select"
          value={activeSource.id}
          aria-label={t.previewSelectFile}
          onChange={(event) => {
            setSelectedId(event.target.value);
            setShowSource(false);
          }}
        >
          {sources.map((src) => (
            <option key={src.id} value={src.id}>
              [{src.badge}] {src.label}
            </option>
          ))}
        </select>
        <div className="preview-actions">
          {isHtml && !showSource && (
            <div className="preview-viewport-group" role="group">
              <button
                type="button"
                className="icon-button"
                aria-pressed={viewport === "full"}
                title={t.previewDesktop}
                aria-label={t.previewDesktop}
                onClick={() => setViewport("full")}
              >
                <Monitor size={13} />
              </button>
              <button
                type="button"
                className="icon-button"
                aria-pressed={viewport === "tablet"}
                title={t.previewTablet}
                aria-label={t.previewTablet}
                onClick={() => setViewport("tablet")}
              >
                <Tablet size={13} />
              </button>
              <button
                type="button"
                className="icon-button"
                aria-pressed={viewport === "mobile"}
                title={t.previewMobile}
                aria-label={t.previewMobile}
                onClick={() => setViewport("mobile")}
              >
                <Smartphone size={13} />
              </button>
            </div>
          )}
          <button
            type="button"
            className="icon-button"
            aria-pressed={showSource}
            title={showSource ? t.previewMode : t.sourceMode}
            aria-label={showSource ? t.previewMode : t.sourceMode}
            onClick={() => setShowSource((v) => !v)}
          >
            {showSource ? <Eye size={13} /> : <Code2 size={13} />}
          </button>
          {activeSource.kind === "file" && (
            <button
              type="button"
              className="icon-button"
              title={t.refresh}
              aria-label={t.refresh}
              disabled={loading}
              onClick={() => {
                lastModifiedRef.current = -1;
                setReloadKey((k) => k + 1);
                void fetchFile(activeSource.target, true);
              }}
            >
              <RefreshCw size={13} className={loading ? "spinning" : ""} />
            </button>
          )}
          {content && <CopyButton text={content} compact />}
          {activeSource.kind === "file" && fileData && (
            <button
              type="button"
              className="icon-button"
              title={t.openFile}
              aria-label={t.openFile}
              onClick={() =>
                void api.openExternalLink("file://" + encodeURI(fileData.path))
              }
            >
              <ExternalLink size={13} />
            </button>
          )}
        </div>
      </div>

      {error ? (
        <div className="inspector-empty">
          <span className="inspector-empty-icon">
            <FileCode2 size={20} strokeWidth={1.7} />
          </span>
          <strong>{error}</strong>
        </div>
      ) : loading && !content ? (
        <p className="muted diff-empty">{t.previewLoading}</p>
      ) : showSource ? (
        <div className="preview-source">
          <pre>
            <code>{content}</code>
          </pre>
        </div>
      ) : isHtml ? (
        <HtmlSandboxFrame
          html={content}
          viewport={viewport}
          reloadKey={reloadKey}
        />
      ) : (
        <MemoPreviewMarkdown content={content} />
      )}
    </div>
  );
}
