import { useEffect, useId, useState } from "react";
import { Code2, Eye, Maximize2, X } from "lucide-react";
import { CopyButton } from "./Markdown";
import { useTranslations } from "./i18n";

let mermaidQueue: Promise<unknown> = Promise.resolve();
let mermaidCounter = 0;
let lastInitializedTheme: "dark" | "light" | null = null;
const MERMAID_SVG_CACHE = new Map<string, string>();
const MAX_MERMAID_CACHE = 80;

function readResolvedTheme(): "dark" | "light" {
  return document.documentElement.dataset.theme === "light" ? "light" : "dark";
}

function cacheKey(code: string, theme: "dark" | "light"): string {
  return `${theme}\n${code}`;
}

function getCachedSvg(code: string, theme: "dark" | "light"): string | null {
  const key = cacheKey(code, theme);
  const hit = MERMAID_SVG_CACHE.get(key);
  if (!hit) return null;
  // Refresh LRU order.
  MERMAID_SVG_CACHE.delete(key);
  MERMAID_SVG_CACHE.set(key, hit);
  return hit;
}

function setCachedSvg(code: string, theme: "dark" | "light", svg: string) {
  const key = cacheKey(code, theme);
  if (MERMAID_SVG_CACHE.has(key)) {
    MERMAID_SVG_CACHE.delete(key);
  } else if (MERMAID_SVG_CACHE.size >= MAX_MERMAID_CACHE) {
    const oldest = MERMAID_SVG_CACHE.keys().next().value;
    if (oldest !== undefined) MERMAID_SVG_CACHE.delete(oldest);
  }
  MERMAID_SVG_CACHE.set(key, svg);
}

function renderMermaidSvg(
  code: string,
  theme: "dark" | "light",
): Promise<string> {
  const trimmed = code.trim();
  const cached = getCachedSvg(trimmed, theme);
  if (cached) return Promise.resolve(cached);

  const job = mermaidQueue.then(async () => {
    const cachedAgain = getCachedSvg(trimmed, theme);
    if (cachedAgain) return cachedAgain;
    const { default: mermaid } = await import("mermaid");
    if (lastInitializedTheme !== theme) {
      mermaid.initialize({
        startOnLoad: false,
        securityLevel: "strict",
        theme: theme === "dark" ? "dark" : "default",
        flowchart: { htmlLabels: true, curve: "basis" },
        suppressErrorRendering: true,
      });
      lastInitializedTheme = theme;
    }
    const id = `agy-mermaid-${++mermaidCounter}`;
    try {
      const { svg } = await mermaid.render(id, trimmed);
      setCachedSvg(trimmed, theme, svg);
      return svg;
    } finally {
      document.getElementById(`d${id}`)?.remove();
    }
  });
  mermaidQueue = job.catch(() => {});
  return job;
}

export function MermaidBlock({ code }: { code: string }) {
  const t = useTranslations();
  const blockId = useId();
  const [theme, setTheme] = useState<"dark" | "light">(readResolvedTheme);
  const [svg, setSvg] = useState<string>(
    () => getCachedSvg(code.trim(), readResolvedTheme()) ?? "",
  );
  const [failed, setFailed] = useState(false);
  const [showSource, setShowSource] = useState(false);
  const [zoomed, setZoomed] = useState(false);

  useEffect(() => {
    const observer = new MutationObserver(() => {
      setTheme(readResolvedTheme());
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const trimmed = code.trim();
    if (!trimmed) {
      setSvg("");
      setFailed(false);
      return;
    }
    const cached = getCachedSvg(trimmed, theme);
    if (cached) {
      setSvg(cached);
      setFailed(false);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void renderMermaidSvg(trimmed, theme)
        .then((rendered) => {
          if (!cancelled) {
            setSvg(rendered);
            setFailed(false);
          }
        })
        .catch(() => {
          if (!cancelled) {
            setFailed(true);
          }
        });
    }, 80);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [code, theme]);

  useEffect(() => {
    if (!zoomed) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setZoomed(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [zoomed]);

  const renderingDiagram = !showSource && !failed && Boolean(svg);

  return (
    <div className="mermaid-block" data-mermaid-id={blockId}>
      <div className="code-top">
        <span>mermaid</span>
        <div className="mermaid-actions">
          {!failed && svg && (
            <button
              type="button"
              className="icon-button"
              title={showSource ? t.previewMode : t.sourceMode}
              aria-label={showSource ? t.previewMode : t.sourceMode}
              onClick={() => setShowSource((v) => !v)}
            >
              {showSource ? <Eye size={13} /> : <Code2 size={13} />}
            </button>
          )}
          {renderingDiagram && (
            <button
              type="button"
              className="icon-button"
              title={t.previewZoom}
              aria-label={t.previewZoom}
              onClick={() => setZoomed(true)}
            >
              <Maximize2 size={12} />
            </button>
          )}
          <CopyButton text={code} />
        </div>
      </div>
      {renderingDiagram ? (
        <div
          className="mermaid-canvas"
          dangerouslySetInnerHTML={{ __html: svg }}
        />
      ) : (
        <pre>
          <code>{code}</code>
        </pre>
      )}
      {zoomed && svg && (
        <div
          className="modal-backdrop mermaid-modal-backdrop"
          onClick={() => setZoomed(false)}
        >
          <div
            className="mermaid-modal"
            role="dialog"
            aria-label="Mermaid"
            onClick={(event) => event.stopPropagation()}
          >
            <div className="mermaid-modal-head">
              <strong>mermaid</strong>
              <button
                type="button"
                className="icon-button"
                aria-label={t.closeDialog}
                onClick={() => setZoomed(false)}
              >
                <X size={15} />
              </button>
            </div>
            <div
              className="mermaid-modal-body"
              dangerouslySetInnerHTML={{ __html: svg }}
            />
          </div>
        </div>
      )}
    </div>
  );
}
