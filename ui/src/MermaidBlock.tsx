import { useEffect, useId, useState } from "react";
import { Code2, Eye, Maximize2, X } from "lucide-react";
import { CopyButton } from "./Markdown";
import { useTranslations } from "./i18n";

let mermaidQueue: Promise<unknown> = Promise.resolve();
let mermaidCounter = 0;

function readResolvedTheme(): "dark" | "light" {
  return document.documentElement.dataset.theme === "light" ? "light" : "dark";
}

function renderMermaidSvg(
  code: string,
  theme: "dark" | "light",
): Promise<string> {
  const job = mermaidQueue.then(async () => {
    const { default: mermaid } = await import("mermaid");
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      theme: theme === "dark" ? "dark" : "default",
      flowchart: { htmlLabels: true, curve: "basis" },
      suppressErrorRendering: true,
    });
    const id = `agy-mermaid-${++mermaidCounter}`;
    try {
      const { svg } = await mermaid.render(id, code.trim());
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
  const [svg, setSvg] = useState<string>("");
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
