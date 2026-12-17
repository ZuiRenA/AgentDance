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
  ChevronDown,
  ChevronUp,
  Copy,
  CornerDownRight,
  Eye,
  FileCode2,
  FileSpreadsheet,
  FileText,
  FolderOpen,
  ExternalLink,
  Globe,
  Image as ImageIcon,
  MessageSquare,
  Presentation,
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

function unwrapMarkdownLinkUrl(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  if (trimmed.startsWith("<") && trimmed.endsWith(">") && trimmed.length > 2) {
    return trimmed.slice(1, -1).trim();
  }
  return trimmed;
}

function isLocalFileLinkUrl(url: string): boolean {
  const cleanUrl = unwrapMarkdownLinkUrl(url);
  if (
    cleanUrl.startsWith("file://") ||
    cleanUrl.startsWith("./") ||
    cleanUrl.startsWith("../")
  ) {
    return true;
  }
  if (cleanUrl.startsWith("/")) {
    return (
      /^\/(?:Users|Volumes|Applications|Library|System|private|tmp|var|opt|etc|usr|bin|sbin|home|root|mnt|srv)\//.test(
        cleanUrl,
      ) || /\.[a-z0-9]{1,8}(?:#[^\s]*)?(?::\d+(?:-\d+)?)?$/i.test(cleanUrl)
    );
  }
  if (/^[a-z][a-z0-9+.-]*:/i.test(cleanUrl) || cleanUrl.startsWith("#")) {
    return false;
  }
  // Relative workspace file path like `docs/spec.md#L10` or `src/App.tsx:42`
  return (
    cleanUrl.includes("/") ||
    /\.[a-z0-9]{1,8}(?:#[^\s]*)?(?::\d+(?:-\d+)?)?$/i.test(cleanUrl)
  );
}

const IMAGE_EXT_RE = /\.(?:png|jpe?g|webp|gif|bmp|avif|svg|ico)$/i;
const HTML_VIS_EXT_RE = /\.(?:html?|svg)$/i;
const IMAGE_DATA_CACHE = new Map<string, ImageDataUrl>();
const MAX_IMAGE_CACHE = 64;
const VIS_HTML_CACHE = new Map<string, { path: string; name: string; content: string }>();
const MAX_VIS_HTML_CACHE = 24;

function getCachedVisHtml(key: string) {
  const hit = VIS_HTML_CACHE.get(key);
  if (!hit) return undefined;
  VIS_HTML_CACHE.delete(key);
  VIS_HTML_CACHE.set(key, hit);
  return hit;
}

function setCachedVisHtml(
  key: string,
  value: { path: string; name: string; content: string },
) {
  if (VIS_HTML_CACHE.has(key)) VIS_HTML_CACHE.delete(key);
  else if (VIS_HTML_CACHE.size >= MAX_VIS_HTML_CACHE) {
    const oldest = VIS_HTML_CACHE.keys().next().value;
    if (oldest !== undefined) VIS_HTML_CACHE.delete(oldest);
  }
  VIS_HTML_CACHE.set(key, value);
}

export function buildVisualizationDocument(
  rawHtml: string,
  isDark: boolean,
  frameId?: string,
): string {
  const tokenCss = isDark
    ? `:root{color-scheme:dark;--background:#151922;--foreground:#e7eaf3;--card:#1b202c;--card-foreground:#e7eaf3;--popover:#1b202c;--popover-foreground:#e7eaf3;--muted:#232938;--muted-foreground:#9aa4b8;--border:rgba(255,255,255,0.12);--input:rgba(255,255,255,0.14);--ring:#818cf8;--primary:#818cf8;--primary-foreground:#111419;--secondary:#232938;--secondary-foreground:#e7eaf3;--accent:#242a39;--accent-foreground:#e7eaf3;--blue:#60a5fa;--orange:#fb923c;--green:#34d399;--red:#f87171;--purple:#c084fc;--violet:#a78bfa;--teal:#2dd4bf;--yellow:#facc15;--pink:#f472b6;--viz-series-1:#60a5fa;--viz-series-2:#fb923c;--viz-series-3:#34d399;--viz-series-4:#f87171;--viz-series-5:#a78bfa;--viz-series-6:#2dd4bf;--viz-series-7:#facc15;--viz-series-8:#f472b6;--font-size-base:14px;--font-sans:-apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",Inter,"Segoe UI",sans-serif;--font-mono:"SFMono-Regular","SF Mono","JetBrains Mono",Consolas,monospace;--radius:10px;}`
    : `:root{color-scheme:light;--background:#ffffff;--foreground:#111827;--card:#ffffff;--card-foreground:#111827;--popover:#ffffff;--popover-foreground:#111827;--muted:#f3f4f6;--muted-foreground:#4b5563;--border:rgba(15,23,42,0.12);--input:rgba(15,23,42,0.14);--ring:#4338ca;--primary:#4338ca;--primary-foreground:#ffffff;--secondary:#f3f4f6;--secondary-foreground:#111827;--accent:#eef2ff;--accent-foreground:#1e1b4b;--blue:#2563eb;--orange:#ea580c;--green:#059669;--red:#dc2626;--purple:#9333ea;--violet:#7c3aed;--teal:#0d9488;--yellow:#ca8a04;--pink:#db2777;--viz-series-1:#2563eb;--viz-series-2:#ea580c;--viz-series-3:#059669;--viz-series-4:#dc2626;--viz-series-5:#7c3aed;--viz-series-6:#0d9488;--viz-series-7:#ca8a04;--viz-series-8:#db2777;--font-size-base:14px;--font-sans:-apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",Inter,"Segoe UI",sans-serif;--font-mono:"SFMono-Regular","SF Mono","JetBrains Mono",Consolas,monospace;--radius:10px;}`;

  const heightScript = frameId
    ? `<script>(()=>{const id=${JSON.stringify(frameId)};let last=0;const send=()=>{const b=document.body;if(!b)return;const h=Math.ceil(Math.max(b.getBoundingClientRect().height,b.scrollHeight,b.offsetHeight));if(h>0&&Math.abs(h-last)>2){last=h;window.parent.postMessage({type:"agentdance:vis-height",id,height:h},"*");}};if(typeof ResizeObserver!=="undefined"){const ro=new ResizeObserver(send);if(document.body)ro.observe(document.body);for(const child of document.body?Array.from(document.body.children):[])ro.observe(child);}window.addEventListener("load",send);setTimeout(send,50);setTimeout(send,220);setTimeout(send,600);send();})();</script>`
    : "";

  const fragmentBaseCss = `html{margin:0;padding:0;height:auto;background:var(--background);}body{margin:0;padding:14px 16px;height:auto;display:flow-root;background:var(--background);color:var(--foreground);font-family:var(--font-sans);font-size:var(--font-size-base);line-height:1.5;box-sizing:border-box;overflow-x:auto;overflow-y:hidden;}*,*::before,*::after{box-sizing:border-box;}h1,h2,h3,h4{margin:0;color:var(--foreground);font-weight:600;line-height:1.35;}h2{font-size:16px;}h3{font-size:14px;}.text-muted{color:var(--muted-foreground);}.text-small{font-size:12px;}.viz-controls{display:flex;flex-wrap:wrap;gap:10px 14px;align-items:flex-end;}.form-label{display:inline-flex;flex-direction:column;gap:4px;font-size:12px;font-weight:500;color:var(--muted-foreground);}.form-select,.form-input{appearance:auto;padding:5px 10px;border-radius:8px;border:1px solid var(--border);background:var(--card);color:var(--foreground);font:inherit;font-size:13px;min-height:32px;cursor:pointer;}.form-select:focus,.form-input:focus{outline:2px solid var(--ring);outline-offset:1px;}.viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin-top:12px;padding:8px 11px;border-radius:8px;background:var(--muted);font-size:13px;}.viz-badge{display:inline-flex;align-items:center;padding:2px 8px;border-radius:999px;background:var(--primary);color:var(--primary-foreground);font-size:11.5px;font-weight:600;flex-shrink:0;}`;

  const trimmed = rawHtml.trim();
  const isFullDoc = /^<!doctype\s+html/i.test(trimmed) || /<html[\s>]/i.test(trimmed);
  if (isFullDoc) {
    const styleTag = `<style data-agentdance-vis-tokens>${tokenCss}</style>`;
    let out = rawHtml;
    if (/<head[\s>]/i.test(out)) {
      out = out.replace(/<head([^>]*)>/i, `<head$1>${styleTag}`);
    } else if (/<html[\s>]/i.test(out)) {
      out = out.replace(/<html([^>]*)>/i, `<html$1><head>${styleTag}</head>`);
    } else {
      out = `${styleTag}${out}`;
    }
    if (heightScript) {
      out = /<\/body>/i.test(out)
        ? out.replace(/<\/body>/i, `${heightScript}</body>`)
        : `${out}${heightScript}`;
    }
    return out;
  }

  return `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>${tokenCss}${fragmentBaseCss}</style></head><body>${rawHtml}${heightScript}</body></html>`;
}

function extractHtmlTitle(rawHtml: string): string {
  const m = rawHtml.match(/<title[^>]*>([^<]{1,120})<\/title>/i);
  return m ? m[1].trim() : "";
}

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
    const trimmed = unwrapMarkdownLinkUrl(rawUrl);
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
    const rawUrl = unwrapMarkdownLinkUrl(m[2]);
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
  const trimmedSrc = unwrapMarkdownLinkUrl(src);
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
      /(!\[[^\]]*\]\([^)\n]+?\)|\[[^\]]+\]\([^)\n]+?\)|`[^`]+`|\ue200[^\ue201\n]+\ue201|(?<![\w:]):(?:codex-[a-z][a-z0-9_-]*|file-citation|artifact-citation|web-citation)(?:\[[^\]\n]*\]\{[^}\n]*\}|\[[^\]\n]*\]|\{[^}\n]*\})|(?<!\w)::(?:codex-[a-z][a-z0-9_-]*|browser-[a-z][a-z0-9_-]*)(?:\[[^\]\n]*\])?\{[^}\n]*\}|\*\*(?:(?!\*\*).)+\*\*|~~(?:(?!~~).)+~~|\*(?!\s)(?:(?!\*).)+(?<!\s)\*)/g,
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
            src={unwrapMarkdownLinkUrl(rawUrl)}
            workspacePath={workspacePath}
          />
        );
      }
      const link = part.match(/^\[([^\]]+)\]\((.+)\)$/);
      if (link) {
        const [, rawLabel, rawUrl] = link;
        const url = unwrapMarkdownLinkUrl(rawUrl);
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
      if (part.startsWith("\ue200") && part.endsWith("\ue201")) {
        return (
          <OpenAiPuaToken
            key={key}
            raw={part}
            workspacePath={workspacePath}
          />
        );
      }
      if (part.startsWith(":")) {
        const inlineDir = part.match(inlineDirectiveRe);
        if (inlineDir) {
          return (
            <InlineDirective
              key={key}
              name={inlineDir[2]}
              bracketLabel={inlineDir[3]}
              rawAttrs={inlineDir[4] ?? ""}
              workspacePath={workspacePath}
            />
          );
        }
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
const directiveLine = /^\s*::([a-z][a-z0-9_-]*)(?:\[([^\]\n]*)\])?\{([^}\n]*)\}\s*$/i;
const standaloneCodexDirectiveLine =
  /^\s*:((?:codex-[a-z][a-z0-9_-]*|file-citation|artifact-citation|web-citation))(?:\[([^\]\n]*)\])?\{([^}\n]*)\}\s*$/i;
const puaBlockLine =
  /^\s*\ue200([a-z][a-z0-9_-]*)(?:\ue202([^\ue201\n]*))?\ue201\s*$/i;
const bareVisBlockLine =
  /^\s*(visualize|codex-inline-vis|inline-vis)\s*(\{[^\n]*\})\s*$/i;
const inlineDirectiveRe =
  /^(:{1,2})([a-z][a-z0-9_-]*)(?:\[([^\]\n]*)\])?(?:\{([^}\n]*)\})?$/i;
const CSS_PSEUDO_ELEMENTS = new Set([
  "after",
  "before",
  "backdrop",
  "cue",
  "first-letter",
  "first-line",
  "marker",
  "placeholder",
  "selection",
]);
const ATTACHMENT_UUID_PREFIX_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}-/i;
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

function cleanDisplayFileName(filePath: string): string {
  const base = filePath.split(/[\\/]/).pop() || filePath;
  const stripped = base.replace(ATTACHMENT_UUID_PREFIX_RE, "");
  return stripped || base;
}

function formatDirectiveLocation(attrs: Record<string, string>): string {
  const sheet = attrs.sheet?.trim();
  const range = attrs.range?.trim();
  if (sheet && range) return `${sheet}!${range}`;
  if (sheet) return sheet;
  if (range) return range;
  const line = attrs.line?.trim() || attrs.lines?.trim();
  if (line) return /^L/i.test(line) ? line : `L${line}`;
  const startLine = attrs.start_line?.trim() || attrs.startline?.trim();
  const endLine = attrs.end_line?.trim() || attrs.endline?.trim();
  if (startLine) {
    return endLine && endLine !== startLine
      ? `L${startLine}-${endLine}`
      : `L${startLine}`;
  }
  if (attrs.page?.trim()) return `p.${attrs.page.trim()}`;
  if (attrs.slide?.trim()) return `Slide ${attrs.slide.trim()}`;
  if (attrs.section?.trim()) return attrs.section.trim();
  return "";
}

function pickDirectiveFileIcon(artifactKind: string, filePath: string) {
  const lowerKind = artifactKind.toLowerCase();
  const lowerPath = filePath.toLowerCase();
  if (
    lowerKind === "workbook" ||
    lowerKind === "spreadsheet" ||
    /\.(?:xlsx?|csv|tsv|numbers)$/.test(lowerPath)
  ) {
    return FileSpreadsheet;
  }
  if (
    lowerKind === "presentation" ||
    lowerKind === "slides" ||
    /\.(?:pptx?|key)$/.test(lowerPath)
  ) {
    return Presentation;
  }
  if (lowerKind === "image" || IMAGE_EXT_RE.test(lowerPath)) {
    return ImageIcon;
  }
  if (
    lowerKind === "document" ||
    lowerKind === "doc" ||
    lowerKind === "pdf" ||
    /\.(?:docx?|pdf|rtf|txt|md|markdown)$/.test(lowerPath)
  ) {
    return FileText;
  }
  return FileCode2;
}

function buildDirectiveFileUrl(
  resolvedPath: string,
  attrs: Record<string, string>,
): string {
  const line = attrs.line?.trim() || attrs.start_line?.trim();
  const endLine = attrs.end_line?.trim();
  const lineSuffix =
    line && /^\d+$/.test(line)
      ? `#L${line}${endLine && /^\d+$/.test(endLine) ? `-L${endLine}` : ""}`
      : "";
  return resolvedPath.startsWith("/")
    ? `file://${encodeURI(resolvedPath).replace(/#/g, "%23")}${lineSuffix}`
    : resolvedPath;
}

function InlineDirective({
  name,
  bracketLabel,
  rawAttrs,
  workspacePath,
  standalone = false,
}: {
  name: string;
  bracketLabel?: string;
  rawAttrs: string;
  workspacePath?: string;
  standalone?: boolean;
}) {
  const t = useTranslations();
  const attrs = parseDirectiveAttrs(rawAttrs);
  const lower = name.toLowerCase();
  const rawPath =
    attrs.path ||
    attrs.file ||
    attrs.filepath ||
    (attrs.src && !/^https?:/i.test(attrs.src) ? attrs.src : "");
  const rawUrl =
    attrs.url ||
    attrs.href ||
    (attrs.src && /^https?:/i.test(attrs.src) ? attrs.src : "");

  if (rawPath) {
    const cleaned = rawPath.trim().replace(/^file:\/\//i, "").split("#")[0];
    let decoded = cleaned;
    try {
      decoded = decodeURIComponent(cleaned);
    } catch {
      /* keep raw */
    }
    const resolvedPath = resolveRelativeFilePath(decoded, workspacePath);
    const displayLabel =
      bracketLabel?.trim() ||
      attrs.label?.trim() ||
      attrs.title?.trim() ||
      attrs.name?.trim() ||
      cleanDisplayFileName(resolvedPath);
    const location = formatDirectiveLocation(attrs);
    const purpose = (attrs.purpose || "").trim().toLowerCase();
    const artifactKind = (attrs.artifact_kind || attrs.kind || "").trim();
    const fileUrl = buildDirectiveFileUrl(resolvedPath, attrs);

    if (standalone && IMAGE_EXT_RE.test(resolvedPath)) {
      return (
        <MarkdownImage
          src={resolvedPath}
          alt={displayLabel}
          workspacePath={workspacePath}
          compact
        />
      );
    }

    const FileIcon = pickDirectiveFileIcon(artifactKind, resolvedPath);
    const purposeText =
      purpose === "output"
        ? t.directiveOutput
        : purpose === "source"
          ? t.directiveSource
          : "";

    if (standalone) {
      return (
        <div
          className={
            "md-directive-card md-citation-card" +
            (purpose === "output" ? " tone-done" : "")
          }
          data-directive={name}
          data-file-path={resolvedPath}
        >
          <div className="md-directive-row">
            <button
              type="button"
              className="md-citation-main"
              data-file-path={resolvedPath}
              title={resolvedPath}
              onClick={(event) => {
                if (event.metaKey || event.ctrlKey) {
                  event.preventDefault();
                  event.stopPropagation();
                  void api.revealInFolder(resolvedPath, workspacePath);
                  return;
                }
                void api.openExternalLink(fileUrl);
              }}
            >
              <FileIcon size={14} className="md-citation-icon" />
              <span className="md-citation-name">{displayLabel}</span>
              {location && <small className="md-citation-loc">{location}</small>}
              {purposeText && (
                <span className={`md-citation-purpose ${purpose}`}>
                  {purposeText}
                </span>
              )}
            </button>
            <span className="md-directive-tail">
              <button
                type="button"
                className="icon-button"
                title={t.revealInFolder}
                aria-label={t.revealInFolder}
                onClick={(event) => {
                  event.stopPropagation();
                  void api.revealInFolder(resolvedPath, workspacePath);
                }}
              >
                <FolderOpen size={12} />
              </button>
              <button
                type="button"
                className="icon-button"
                title={t.openFile}
                aria-label={t.openFile}
                onClick={(event) => {
                  event.stopPropagation();
                  void api.openExternalLink(fileUrl);
                }}
              >
                <ExternalLink size={12} />
              </button>
            </span>
          </div>
        </div>
      );
    }

    return (
      <button
        type="button"
        className={
          "md-file-link md-codex-citation" +
          (purpose === "output" ? " is-output" : "")
        }
        data-directive={name}
        data-file-path={resolvedPath}
        title={resolvedPath}
        onClick={(event) => {
          if (event.metaKey || event.ctrlKey) {
            event.preventDefault();
            event.stopPropagation();
            void api.revealInFolder(resolvedPath, workspacePath);
            return;
          }
          void api.openExternalLink(fileUrl);
        }}
      >
        <FileIcon size={13} />
        <span>{displayLabel}</span>
        {location && <small>{location}</small>}
        {purposeText && (
          <em className={`md-citation-purpose ${purpose}`}>{purposeText}</em>
        )}
      </button>
    );
  }

  if (rawUrl) {
    const label =
      bracketLabel?.trim() ||
      attrs.title?.trim() ||
      attrs.label?.trim() ||
      rawUrl.replace(/^https?:\/\//i, "");
    return (
      <a
        className="md-file-link md-codex-web"
        data-directive={name}
        href={rawUrl}
        title={rawUrl}
        onClick={(event) => {
          event.preventDefault();
          void api.openExternalLink(rawUrl);
        }}
      >
        <Globe size={12} />
        <span>{label}</span>
        <ExternalLink size={11} />
      </a>
    );
  }

  if (lower === "codex-followup" || lower.endsWith("-followup")) {
    const label =
      bracketLabel?.trim() ||
      attrs.label?.trim() ||
      attrs.title?.trim() ||
      attrs.text?.trim() ||
      attrs.prompt?.trim();
    const promptText =
      attrs.prompt?.trim() || attrs.message?.trim() || label || "";
    if (!label) return null;
    return (
      <button
        type="button"
        className="md-codex-followup"
        data-directive={name}
        title={promptText}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          window.dispatchEvent(
            new CustomEvent("agentdance:insert-prompt", {
              detail: { text: promptText },
            }),
          );
        }}
      >
        <CornerDownRight size={12} />
        <span>{label}</span>
      </button>
    );
  }

  const fallbackText =
    bracketLabel?.trim() ||
    attrs.title?.trim() ||
    attrs.label?.trim() ||
    attrs.summary?.trim() ||
    attrs.message?.trim() ||
    attrs.text?.trim() ||
    Object.values(attrs).find((v) => v.trim()) ||
    name.replace(/^codex-/i, "").replace(/[-_]+/g, " ");
  const badge = name
    .replace(/^codex-/i, "")
    .replace(/[-_]+/g, " ")
    .trim();

  return (
    <span className="md-codex-chip" data-directive={name}>
      <Wrench size={11} />
      {badge && badge.toLowerCase() !== fallbackText.toLowerCase() && (
        <small>{badge}</small>
      )}
      <span>{fallbackText}</span>
    </span>
  );
}

let visFrameSeq = 0;

function useDocumentDarkTheme(): boolean {
  const [dark, setDark] = useState(
    () =>
      typeof document !== "undefined" &&
      document.documentElement.dataset.theme === "dark",
  );
  useEffect(() => {
    if (typeof document === "undefined" || typeof MutationObserver === "undefined")
      return;
    const root = document.documentElement;
    const sync = () => setDark(root.dataset.theme === "dark");
    sync();
    const obs = new MutationObserver(sync);
    obs.observe(root, { attributes: true, attributeFilter: ["data-theme"] });
    return () => obs.disconnect();
  }, []);
  return dark;
}

function parseJsonObject(raw: string): Record<string, unknown> | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    /* not valid JSON object */
  }
  return null;
}

function VisualizationCard({
  rawPath,
  url,
  title: explicitTitle,
  workspacePath,
  name = "visualize",
}: {
  rawPath?: string;
  url?: string;
  title?: string;
  workspacePath?: string;
  name?: string;
}) {
  const t = useTranslations();
  const isDark = useDocumentDarkTheme();
  const frameIdRef = useRef<string>(`vis-${++visFrameSeq}`);
  const resolvedPath = useMemo(() => {
    if (!rawPath) return "";
    const cleaned = unwrapMarkdownLinkUrl(rawPath)
      .replace(/^file:\/\//i, "")
      .split("#")[0];
    let decoded = cleaned;
    try {
      decoded = decodeURIComponent(cleaned);
    } catch {
      /* keep raw */
    }
    return resolveRelativeFilePath(decoded, workspacePath);
  }, [rawPath, workspacePath]);

  const isHtml = Boolean(resolvedPath && HTML_VIS_EXT_RE.test(resolvedPath));
  const isImage = Boolean(
    resolvedPath && !isHtml && IMAGE_EXT_RE.test(resolvedPath),
  );
  const cacheKey = resolvedPath ? `${workspacePath ?? ""}\0${resolvedPath}` : "";
  const [loaded, setLoaded] = useState<{
    path: string;
    name: string;
    content: string;
  } | null>(() => (cacheKey ? (getCachedVisHtml(cacheKey) ?? null) : null));
  const [failed, setFailed] = useState(false);
  const [expanded, setExpanded] = useState(true);
  const [frameHeight, setFrameHeight] = useState(420);

  useEffect(() => {
    if (!isHtml || !resolvedPath) return;
    const cached = getCachedVisHtml(cacheKey);
    if (cached) {
      setLoaded(cached);
      setFailed(false);
      return;
    }
    if (!desktop) {
      setFailed(true);
      return;
    }
    let cancelled = false;
    void api
      .readPreviewFile(resolvedPath, workspacePath)
      .then((res) => {
        if (cancelled) return;
        const entry = {
          path: res.path,
          name: res.name,
          content: res.content,
        };
        setCachedVisHtml(cacheKey, entry);
        setLoaded(entry);
        setFailed(false);
      })
      .catch(() => {
        if (!cancelled) setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [isHtml, resolvedPath, cacheKey, workspacePath]);

  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      const data = event.data as
        | { type?: string; id?: string; height?: number }
        | null
        | undefined;
      if (
        data?.type === "agentdance:vis-height" &&
        data.id === frameIdRef.current &&
        typeof data.height === "number" &&
        Number.isFinite(data.height)
      ) {
        setFrameHeight(Math.max(140, Math.min(860, Math.ceil(data.height) + 4)));
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  const srcDoc = useMemo(() => {
    if (!loaded?.content) return "";
    return buildVisualizationDocument(
      loaded.content,
      isDark,
      frameIdRef.current,
    );
  }, [loaded?.content, isDark]);

  const htmlTitle = useMemo(
    () => (loaded?.content ? extractHtmlTitle(loaded.content) : ""),
    [loaded?.content],
  );
  const displayPath = loaded?.path || resolvedPath;
  const fileUrl = displayPath.startsWith("/")
    ? `file://${encodeURI(displayPath).replace(/#/g, "%23")}`
    : url || displayPath;
  const displayTitle =
    explicitTitle?.trim() ||
    htmlTitle ||
    (displayPath ? cleanDisplayFileName(displayPath) : "") ||
    url ||
    "Visualization";

  return (
    <div
      className="md-directive-card md-vis-card"
      data-directive={name}
      data-file-path={displayPath || undefined}
    >
      <div className="md-directive-row">
        <span className="md-directive-badge">
          <Eye size={12} />
          <span>Visualize</span>
        </span>
        {displayPath || url ? (
          <button
            type="button"
            className="md-directive-title-link"
            data-file-path={displayPath || undefined}
            title={displayPath || url}
            onClick={(event) => {
              if (displayPath && (event.metaKey || event.ctrlKey)) {
                event.preventDefault();
                event.stopPropagation();
                void api.revealInFolder(displayPath, workspacePath);
                return;
              }
              void api.openExternalLink(fileUrl);
            }}
          >
            {displayTitle}
          </button>
        ) : (
          <span className="md-directive-title">{displayTitle}</span>
        )}
        <span className="md-directive-tail">
          {isHtml && displayPath && (
            <button
              type="button"
              className="icon-button"
              title={t.previewInSidePane}
              aria-label={t.previewInSidePane}
              onClick={(event) => {
                event.stopPropagation();
                window.dispatchEvent(
                  new CustomEvent("agentdance:open-preview", {
                    detail: { path: displayPath },
                  }),
                );
              }}
            >
              <Eye size={12} />
            </button>
          )}
          {displayPath && (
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
          {(displayPath || url) && (
            <button
              type="button"
              className="icon-button"
              title={t.openFile}
              aria-label={t.openFile}
              onClick={(event) => {
                event.stopPropagation();
                void api.openExternalLink(fileUrl);
              }}
            >
              <ExternalLink size={12} />
            </button>
          )}
          {isHtml && !failed && (
            <button
              type="button"
              className="icon-button"
              title={expanded ? t.collapse : t.expand}
              aria-label={expanded ? t.collapse : t.expand}
              aria-expanded={expanded}
              onClick={() => setExpanded((v) => !v)}
            >
              {expanded ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
            </button>
          )}
        </span>
      </div>
      {isHtml && expanded && !failed && srcDoc && (
        <div className="md-vis-frame-wrap">
          <iframe
            className="md-vis-iframe"
            sandbox="allow-scripts allow-forms"
            srcDoc={srcDoc}
            title={displayTitle}
            style={{ height: `${frameHeight}px` }}
          />
        </div>
      )}
      {isImage && displayPath && (
        <div className="md-directive-media">
          <MarkdownImage
            src={displayPath}
            alt={displayTitle}
            workspacePath={workspacePath}
            compact
          />
        </div>
      )}
    </div>
  );
}

function OpenAiPuaToken({
  raw,
  workspacePath,
  standalone = false,
}: {
  raw: string;
  workspacePath?: string;
  standalone?: boolean;
}) {
  const inner = raw.replace(/^\ue200/, "").replace(/\ue201$/, "");
  const sep = inner.indexOf("\ue202");
  const tag = (sep === -1 ? inner : inner.slice(0, sep)).trim();
  const payload = sep === -1 ? "" : inner.slice(sep + 1).trim();
  const lower = tag.toLowerCase();

  const jsonObj = payload.startsWith("{") ? parseJsonObject(payload) : null;
  if (jsonObj) {
    const pathVal =
      (typeof jsonObj.path === "string" && jsonObj.path) ||
      (typeof jsonObj.file === "string" && jsonObj.file) ||
      (typeof jsonObj.filepath === "string" && jsonObj.filepath) ||
      (typeof jsonObj.src === "string" &&
      !/^https?:/i.test(jsonObj.src)
        ? jsonObj.src
        : "");
    const urlVal =
      (typeof jsonObj.url === "string" && jsonObj.url) ||
      (typeof jsonObj.href === "string" && jsonObj.href) ||
      (typeof jsonObj.src === "string" && /^https?:/i.test(jsonObj.src)
        ? jsonObj.src
        : "");
    const titleVal =
      (typeof jsonObj.title === "string" && jsonObj.title) ||
      (typeof jsonObj.label === "string" && jsonObj.label) ||
      (typeof jsonObj.name === "string" && jsonObj.name) ||
      "";

    if (
      lower === "visualize" ||
      lower === "codex-inline-vis" ||
      lower === "inline-vis" ||
      lower === "chart" ||
      lower === "diagram" ||
      (standalone && pathVal && HTML_VIS_EXT_RE.test(pathVal))
    ) {
      return (
        <VisualizationCard
          rawPath={pathVal || undefined}
          url={urlVal || undefined}
          title={titleVal || undefined}
          workspacePath={workspacePath}
          name={tag}
        />
      );
    }

    if (pathVal || urlVal) {
      const syntheticAttrs = [
        pathVal ? `path=${JSON.stringify(pathVal)}` : "",
        urlVal ? `url=${JSON.stringify(urlVal)}` : "",
        titleVal ? `title=${JSON.stringify(titleVal)}` : "",
      ]
        .filter(Boolean)
        .join(" ");
      return (
        <InlineDirective
          name={`codex-${tag}`}
          rawAttrs={syntheticAttrs}
          workspacePath={workspacePath}
          standalone={standalone}
        />
      );
    }
  }

  if (lower === "entity" && payload.startsWith("[")) {
    try {
      const arr: unknown = JSON.parse(payload);
      if (Array.isArray(arr) && typeof arr[1] === "string" && arr[1].trim()) {
        return <>{arr[1].trim()}</>;
      }
    } catch {
      /* ignore */
    }
  }

  if (lower === "cite") {
    const refs = payload
      .split("\ue202")
      .map((s) => s.trim())
      .filter(Boolean);
    if (refs.every((r) => /^turn\d+/i.test(r))) {
      return null;
    }
    if (refs.length > 0) {
      return (
        <span className="md-codex-chip" data-directive="cite">
          <span>{refs.join(", ")}</span>
        </span>
      );
    }
    return null;
  }

  const label = payload
    .split("\ue202")
    .map((s) => s.trim())
    .filter(Boolean)
    .join(" · ");
  if (!label) return null;
  return (
    <span className="md-codex-chip" data-directive={tag}>
      <Wrench size={11} />
      <small>{tag}</small>
      <span>{label}</span>
    </span>
  );
}

function DirectiveCard({
  name,
  bracketLabel,
  rawAttrs,
  workspacePath,
}: {
  name: string;
  bracketLabel?: string;
  rawAttrs: string;
  workspacePath?: string;
}) {
  const t = useTranslations();
  const attrs = parseDirectiveAttrs(rawAttrs);
  const lower = name.toLowerCase();
  const rawPath =
    attrs.path ||
    attrs.file ||
    attrs.filepath ||
    (attrs.src && !/^https?:/i.test(attrs.src) ? attrs.src : "");
  const resolvedPath = rawPath
    ? resolveRelativeFilePath(
        (() => {
          const cleaned = rawPath.trim().replace(/^file:\/\//i, "").split("#")[0];
          try {
            return decodeURIComponent(cleaned);
          } catch {
            return cleaned;
          }
        })(),
        workspacePath,
      )
    : "";
  const fileUrl = resolvedPath ? buildDirectiveFileUrl(resolvedPath, attrs) : "";

  const title =
    bracketLabel?.trim() ||
    attrs.title ||
    attrs.label ||
    attrs.summary ||
    attrs.message ||
    attrs.text ||
    (resolvedPath ? cleanDisplayFileName(resolvedPath) : "") ||
    name.replace(/^codex-/i, "").replace(/[-_]+/g, " ");
  const detail =
    attrs.detail ||
    attrs.subtitle ||
    attrs.description ||
    formatDirectiveLocation(attrs);
  const imageSrc =
    attrs.image ||
    attrs.screenshot ||
    (attrs.src && IMAGE_EXT_RE.test(attrs.src) ? attrs.src : undefined) ||
    (resolvedPath && IMAGE_EXT_RE.test(resolvedPath) ? resolvedPath : undefined);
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
          .replace(/^codex-/i, "")
          .replace(/[-_](?:complete|done|success|failed|error|start|started)$/i, "")
          .replace(/[-_]+/g, " ")
          .replace(/\b\w/g, (c) => c.toUpperCase());

  const LeadIcon = isBrowser ? Globe : isTerminal ? Terminal : Wrench;

  if (
    (lower === "codex-inline-vis" || lower === "inline-vis" || lower === "visualize") &&
    resolvedPath &&
    HTML_VIS_EXT_RE.test(resolvedPath)
  ) {
    return (
      <VisualizationCard
        rawPath={resolvedPath}
        url={linkUrl}
        title={bracketLabel?.trim() || attrs.title || attrs.label}
        workspacePath={workspacePath}
        name={name}
      />
    );
  }

  return (
    <div
      className={
        "md-directive-card" +
        (isFailed ? " tone-warn" : isComplete ? " tone-done" : "")
      }
      data-directive={name}
      data-file-path={resolvedPath || undefined}
    >
      <div className="md-directive-row">
        <span className="md-directive-badge">
          <LeadIcon size={12} />
          <span>{badge}</span>
        </span>
        {resolvedPath ? (
          <button
            type="button"
            className="md-directive-title-link"
            data-file-path={resolvedPath}
            title={resolvedPath}
            onClick={(event) => {
              if (event.metaKey || event.ctrlKey) {
                event.preventDefault();
                event.stopPropagation();
                void api.revealInFolder(resolvedPath, workspacePath);
                return;
              }
              void api.openExternalLink(fileUrl);
            }}
          >
            {title}
          </button>
        ) : (
          <span className="md-directive-title">{title}</span>
        )}
        {detail && <span className="md-directive-detail">{detail}</span>}
        <span className="md-directive-tail">
          {resolvedPath && (
            <button
              type="button"
              className="icon-button"
              title={t.revealInFolder}
              aria-label={t.revealInFolder}
              onClick={() => void api.revealInFolder(resolvedPath, workspacePath)}
            >
              <FolderOpen size={12} />
            </button>
          )}
          {(linkUrl || fileUrl) && (
            <button
              type="button"
              className="icon-button"
              title={linkUrl || resolvedPath}
              aria-label={linkUrl || t.openFile}
              onClick={() => void api.openExternalLink(linkUrl || fileUrl)}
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

      const puaBlock = line.match(puaBlockLine);
      if (puaBlock) {
        out.push(
          <OpenAiPuaToken
            key={key}
            raw={line.trim()}
            workspacePath={workspacePath}
            standalone
          />,
        );
        continue;
      }

      const bareVis = line.match(bareVisBlockLine);
      if (bareVis) {
        const obj = parseJsonObject(bareVis[2]);
        const pathVal =
          obj &&
          ((typeof obj.path === "string" && obj.path) ||
            (typeof obj.file === "string" && obj.file) ||
            (typeof obj.src === "string" && !/^https?:/i.test(obj.src)
              ? obj.src
              : ""));
        const urlVal =
          obj &&
          ((typeof obj.url === "string" && obj.url) ||
            (typeof obj.href === "string" && obj.href) ||
            (typeof obj.src === "string" && /^https?:/i.test(obj.src)
              ? obj.src
              : ""));
        const titleVal =
          obj &&
          ((typeof obj.title === "string" && obj.title) ||
            (typeof obj.label === "string" && obj.label) ||
            "");
        if (pathVal || urlVal) {
          out.push(
            <VisualizationCard
              key={key}
              rawPath={pathVal || undefined}
              url={urlVal || undefined}
              title={titleVal || undefined}
              workspacePath={workspacePath}
              name={bareVis[1]}
            />,
          );
          continue;
        }
      }

      const directive = line.match(directiveLine);
      if (
        directive &&
        (!CSS_PSEUDO_ELEMENTS.has(directive[1].toLowerCase()) ||
          Object.keys(parseDirectiveAttrs(directive[3])).length > 0)
      ) {
        out.push(
          <DirectiveCard
            key={key}
            name={directive[1]}
            bracketLabel={directive[2]}
            rawAttrs={directive[3]}
            workspacePath={workspacePath}
          />,
        );
        continue;
      }

      const standaloneCodex = line.match(standaloneCodexDirectiveLine);
      if (standaloneCodex) {
        out.push(
          <InlineDirective
            key={key}
            name={standaloneCodex[1]}
            bracketLabel={standaloneCodex[2]}
            rawAttrs={standaloneCodex[3]}
            workspacePath={workspacePath}
            standalone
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
        !standaloneCodexDirectiveLine.test(lines[index]) &&
        !puaBlockLine.test(lines[index]) &&
        !bareVisBlockLine.test(lines[index]) &&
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
