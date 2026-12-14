import { useEffect, useMemo, useRef, useState } from "react";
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
import { CopyButton, Markdown } from "./Markdown";
import { useTranslations } from "./i18n";
import type { Artifact, ChangedFile, PreviewFileData } from "./types";

const PREVIEW_FILE_RE = /\.(?:html?|md|markdown|mdx|svg)$/i;

export function isPreviewablePath(path: string | null | undefined): boolean {
  if (!path) return false;
  const clean = path.split("#")[0].replace(/:\d+(?:-\d+)?$/, "");
  return PREVIEW_FILE_RE.test(clean);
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

export function HtmlSandboxFrame({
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
    const doc =
      trimmed.startsWith("<svg") && !trimmed.toLowerCase().includes("<html")
        ? `<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0;height:100%;display:grid;place-items:center;background:#fff;}</style></head><body>${html}</body></html>`
        : html;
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
}

type PreviewSource =
  | { kind: "file"; id: string; label: string; target: string; badge: "HTML" | "MD" }
  | { kind: "artifact"; id: string; label: string; artifact: Artifact; badge: "HTML" | "MD" };

export function LivePreviewPane({
  workspacePath,
  changedFiles,
  artifacts,
  requestedPath,
  refreshKey,
}: {
  workspacePath?: string;
  changedFiles: ChangedFile[];
  artifacts: Artifact[];
  requestedPath: string | null;
  refreshKey?: string;
}) {
  const t = useTranslations();
  const [workspaceFiles, setWorkspaceFiles] = useState<string[]>([]);
  const [selectedId, setSelectedId] = useState<string>("");
  const [fileData, setFileData] = useState<PreviewFileData | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showSource, setShowSource] = useState(false);
  const [viewport, setViewport] = useState<PreviewViewport>("full");
  const [reloadKey, setReloadKey] = useState(0);
  const lastModifiedRef = useRef<number>(-1);
  const lastPathRef = useRef<string>("");

  useEffect(() => {
    if (!workspacePath) {
      setWorkspaceFiles([]);
      return;
    }
    let cancelled = false;
    void api
      .listWorkspaceFiles(workspacePath)
      .then((files) => {
        if (cancelled) return;
        setWorkspaceFiles(files.filter((f) => isPreviewablePath(f)));
      })
      .catch(() => {
        if (!cancelled) setWorkspaceFiles([]);
      });
    return () => {
      cancelled = true;
    };
  }, [workspacePath, refreshKey]);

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
      const short =
        workspacePath && requestedPath.startsWith(workspacePath + "/")
          ? requestedPath.slice(workspacePath.length + 1)
          : requestedPath.split(/[\\/]/).pop() || requestedPath;
      pushFile(requestedPath, short);
    }

    for (const file of changedFiles) {
      if (isPreviewablePath(file.path)) {
        pushFile(file.abs_path || file.path, file.path);
      }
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

    for (const rel of workspaceFiles) {
      const abs = workspacePath ? `${workspacePath}/${rel}` : rel;
      if (!seen.has(`file:${abs}`) && !seen.has(`file:${rel}`)) {
        pushFile(abs, rel);
      }
    }

    return list;
  }, [requestedPath, changedFiles, artifacts, workspaceFiles, workspacePath, t.artifacts]);

  useEffect(() => {
    if (requestedPath && isPreviewablePath(requestedPath)) {
      setSelectedId(`file:${requestedPath}`);
      setShowSource(false);
    }
  }, [requestedPath]);

  const activeSource =
    sources.find((s) => s.id === selectedId) ?? sources[0] ?? null;

  async function fetchFile(target: string, force: boolean) {
    if (force) setLoading(true);
    try {
      const data = await api.readPreviewFile(target, workspacePath);
      if (
        force ||
        data.path !== lastPathRef.current ||
        data.modified_ms !== lastModifiedRef.current
      ) {
        lastPathRef.current = data.path;
        lastModifiedRef.current = data.modified_ms;
        setFileData(data);
        setError(null);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      if (force) setLoading(false);
    }
  }

  useEffect(() => {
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
      void fetchFile(target, false);
    }, 1200);
    return () => window.clearInterval(interval);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeSource?.id, workspacePath]);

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
        <div className="preview-markdown-body">
          <Markdown content={content} />
        </div>
      )}
    </div>
  );
}
