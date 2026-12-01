import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  Columns2,
  Copy,
  Check,
  ExternalLink,
  MessageSquarePlus,
  Rows2,
  WrapText,
  X,
} from "lucide-react";
import { api } from "./api";
import { CopyButton, copyTextToClipboard } from "./Markdown";
import { useTranslations } from "./i18n";
import type { ChangedFile } from "./types";

export type DiffViewMode = "unified" | "split";

interface DiffRow {
  type: "ctx" | "add" | "del" | "note";
  oldNum: number | null;
  newNum: number | null;
  text: string;
}

interface DiffHunk {
  header: string;
  range: string;
  context: string;
  rows: DiffRow[];
}

interface ParsedDiff {
  isBinary: boolean;
  isNew: boolean;
  isDeleted: boolean;
  truncated: boolean;
  notice: string | null;
  hunks: DiffHunk[];
}

interface InlineSegment {
  text: string;
  changed: boolean;
}

interface SplitRow {
  left: DiffRow | null;
  right: DiffRow | null;
  leftSegments?: InlineSegment[];
  rightSegments?: InlineSegment[];
}

const HUNK_RE = /^@@\s+-(\d+)(?:,\d+)?\s+\+(\d+)(?:,\d+)?\s+@@(.*)$/;

function parseUnifiedDiff(raw: string): ParsedDiff {
  const result: ParsedDiff = {
    isBinary: false,
    isNew: false,
    isDeleted: false,
    truncated: false,
    notice: null,
    hunks: [],
  };
  if (!raw.trim()) return result;

  const lines = raw.split(/\r?\n/);
  let current: DiffHunk | null = null;
  let oldLine = 0;
  let newLine = 0;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.startsWith("Binary files ") || line.startsWith("Binary file ")) {
      result.isBinary = true;
      result.notice = line;
      continue;
    }
    if (line === "... (diff truncated)") {
      result.truncated = true;
      continue;
    }
    if (line === "--- /dev/null") {
      result.isNew = true;
      continue;
    }
    if (line === "+++ /dev/null") {
      result.isDeleted = true;
      continue;
    }
    if (
      line.startsWith("diff --git ") ||
      line.startsWith("index ") ||
      line.startsWith("--- ") ||
      line.startsWith("+++ ") ||
      line.startsWith("new file mode") ||
      line.startsWith("deleted file mode") ||
      line.startsWith("old mode") ||
      line.startsWith("new mode") ||
      line.startsWith("similarity index") ||
      line.startsWith("rename from ") ||
      line.startsWith("rename to ")
    ) {
      continue;
    }

    const hunkMatch = line.match(HUNK_RE);
    if (hunkMatch) {
      oldLine = parseInt(hunkMatch[1], 10);
      newLine = parseInt(hunkMatch[2], 10);
      const context = hunkMatch[3].trim();
      const rangeEnd = line.indexOf("@@", 2);
      const range = rangeEnd > 0 ? line.slice(0, rangeEnd + 2) : line;
      current = {
        header: line,
        range,
        context,
        rows: [],
      };
      result.hunks.push(current);
      continue;
    }

    if (!current) {
      if (i === lines.length - 1 && line === "") continue;
      continue;
    }

    if (line === "\\ No newline at end of file") {
      current.rows.push({
        type: "note",
        oldNum: null,
        newNum: null,
        text: line,
      });
    } else if (line.startsWith("+")) {
      current.rows.push({
        type: "add",
        oldNum: null,
        newNum: newLine++,
        text: line.slice(1),
      });
    } else if (line.startsWith("-")) {
      current.rows.push({
        type: "del",
        oldNum: oldLine++,
        newNum: null,
        text: line.slice(1),
      });
    } else if (line.startsWith(" ")) {
      current.rows.push({
        type: "ctx",
        oldNum: oldLine++,
        newNum: newLine++,
        text: line.slice(1),
      });
    } else if (line === "" && i === lines.length - 1) {
      // Trailing newline after split
    } else {
      current.rows.push({
        type: "ctx",
        oldNum: oldLine++,
        newNum: newLine++,
        text: line,
      });
    }
  }

  return result;
}

/**
 * Lightweight intraline diff: finds common prefix & suffix tokens so changed
 * substrings inside a modified line stand out cleanly without O(N^2) blowups.
 */
function computeInlinePair(
  oldText: string,
  newText: string,
): [InlineSegment[], InlineSegment[]] {
  if (oldText === newText) {
    return [
      [{ text: oldText, changed: false }],
      [{ text: newText, changed: false }],
    ];
  }
  const tokenize = (s: string) => s.match(/(\s+|[A-Za-z0-9_]+|.)/g) ?? [];
  const a = tokenize(oldText);
  const b = tokenize(newText);

  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) {
    start++;
  }
  let endA = a.length - 1;
  let endB = b.length - 1;
  while (endA >= start && endB >= start && a[endA] === b[endB]) {
    endA--;
    endB--;
  }

  const build = (tokens: string[], midEnd: number): InlineSegment[] => {
    const out: InlineSegment[] = [];
    const prefix = tokens.slice(0, start).join("");
    const middle = tokens.slice(start, midEnd + 1).join("");
    const suffix = tokens.slice(midEnd + 1).join("");
    if (prefix) out.push({ text: prefix, changed: false });
    if (middle) out.push({ text: middle, changed: true });
    if (suffix) out.push({ text: suffix, changed: false });
    return out.length ? out : [{ text: "", changed: false }];
  };

  return [build(a, endA), build(b, endB)];
}

function buildInlineHighlightMap(
  rows: DiffRow[],
): Map<number, InlineSegment[]> {
  const map = new Map<number, InlineSegment[]>();
  let i = 0;
  while (i < rows.length) {
    if (rows[i].type !== "del") {
      i++;
      continue;
    }
    const delStart = i;
    while (i < rows.length && rows[i].type === "del") i++;
    const delEnd = i;
    const addStart = i;
    while (i < rows.length && rows[i].type === "add") i++;
    const addEnd = i;
    const pairCount = Math.min(delEnd - delStart, addEnd - addStart);
    for (let k = 0; k < pairCount; k++) {
      const [delSegs, addSegs] = computeInlinePair(
        rows[delStart + k].text,
        rows[addStart + k].text,
      );
      map.set(delStart + k, delSegs);
      map.set(addStart + k, addSegs);
    }
  }
  return map;
}

function buildSplitRows(rows: DiffRow[]): SplitRow[] {
  const result: SplitRow[] = [];
  let i = 0;
  while (i < rows.length) {
    const row = rows[i];
    if (row.type === "ctx" || row.type === "note") {
      result.push({ left: row, right: row });
      i++;
      continue;
    }
    const dels: DiffRow[] = [];
    const adds: DiffRow[] = [];
    while (i < rows.length && rows[i].type === "del") dels.push(rows[i++]);
    while (i < rows.length && rows[i].type === "add") adds.push(rows[i++]);
    const count = Math.max(dels.length, adds.length);
    for (let k = 0; k < count; k++) {
      const left = dels[k] ?? null;
      const right = adds[k] ?? null;
      if (left && right) {
        const [leftSegments, rightSegments] = computeInlinePair(
          left.text,
          right.text,
        );
        result.push({ left, right, leftSegments, rightSegments });
      } else {
        result.push({ left, right });
      }
    }
  }
  return result;
}

function Segments({
  segments,
  fallback,
  kind,
}: {
  segments?: InlineSegment[];
  fallback: string;
  kind: "add" | "del";
}) {
  if (!segments) return <>{fallback || " "}</>;
  const cls = kind === "add" ? "diff-word-add" : "diff-word-del";
  return (
    <>
      {segments.map((seg, idx) =>
        seg.changed ? (
          <mark key={idx} className={cls}>
            {seg.text}
          </mark>
        ) : (
          <span key={idx}>{seg.text}</span>
        ),
      )}
    </>
  );
}

export function DiffViewer({
  diff,
  mode = "unified",
  wrap = false,
  expanded = false,
}: {
  diff: string;
  mode?: DiffViewMode;
  wrap?: boolean;
  expanded?: boolean;
}) {
  const t = useTranslations();
  const parsed = useMemo(() => parseUnifiedDiff(diff), [diff]);

  if (!diff.trim()) {
    return <p className="muted diff-empty">{t.noDiff}</p>;
  }

  if (parsed.isBinary && parsed.hunks.length === 0) {
    return (
      <div className="diff-banner">
        <strong>{t.diffBinaryFile}</strong>
        {parsed.notice && <span>{parsed.notice}</span>}
      </div>
    );
  }

  if (parsed.hunks.length === 0) {
    return (
      <pre className={"diff-viewer" + (wrap ? " diff-wrap" : "")}>
        <code>{diff}</code>
      </pre>
    );
  }

  return (
    <div
      className={
        "diff-surface" +
        (wrap ? " diff-wrap" : "") +
        (expanded ? " diff-expanded" : "")
      }
    >
      {(parsed.isNew || parsed.isDeleted) && (
        <div className="diff-file-tag-row">
          {parsed.isNew && (
            <span className="diff-file-tag tag-add">{t.diffNewFile}</span>
          )}
          {parsed.isDeleted && (
            <span className="diff-file-tag tag-del">{t.diffDeletedFile}</span>
          )}
        </div>
      )}
      {parsed.hunks.map((hunk, hunkIdx) => {
        if (mode === "split") {
          const splitRows = buildSplitRows(hunk.rows);
          return (
            <div key={hunkIdx} className="diff-hunk-block">
              <div className="diff-hunk-bar">
                <span className="diff-hunk-range">{hunk.range}</span>
                {hunk.context && (
                  <span className="diff-hunk-ctx">{hunk.context}</span>
                )}
              </div>
              <table className="diff-table diff-table-split">
                <colgroup>
                  <col className="diff-col-num" />
                  <col className="diff-col-sign" />
                  <col className="diff-col-code" />
                  <col className="diff-col-num" />
                  <col className="diff-col-sign" />
                  <col className="diff-col-code" />
                </colgroup>
                <tbody>
                  {splitRows.map((row, rowIdx) => (
                    <tr key={rowIdx}>
                      <td
                        className={
                          "diff-num " +
                          (row.left ? "diff-" + row.left.type : "diff-empty-cell")
                        }
                      >
                        {row.left?.oldNum ?? ""}
                      </td>
                      <td
                        className={
                          "diff-sign " +
                          (row.left ? "diff-" + row.left.type : "diff-empty-cell")
                        }
                      >
                        {row.left?.type === "del" ? "−" : ""}
                      </td>
                      <td
                        className={
                          "diff-code " +
                          (row.left ? "diff-" + row.left.type : "diff-empty-cell")
                        }
                      >
                        {row.left ? (
                          row.left.type === "del" ? (
                            <Segments
                              segments={row.leftSegments}
                              fallback={row.left.text}
                              kind="del"
                            />
                          ) : (
                            row.left.text || " "
                          )
                        ) : (
                          " "
                        )}
                      </td>
                      <td
                        className={
                          "diff-num diff-split-divider " +
                          (row.right
                            ? "diff-" + row.right.type
                            : "diff-empty-cell")
                        }
                      >
                        {row.right?.newNum ?? ""}
                      </td>
                      <td
                        className={
                          "diff-sign " +
                          (row.right
                            ? "diff-" + row.right.type
                            : "diff-empty-cell")
                        }
                      >
                        {row.right?.type === "add" ? "+" : ""}
                      </td>
                      <td
                        className={
                          "diff-code " +
                          (row.right
                            ? "diff-" + row.right.type
                            : "diff-empty-cell")
                        }
                      >
                        {row.right ? (
                          row.right.type === "add" ? (
                            <Segments
                              segments={row.rightSegments}
                              fallback={row.right.text}
                              kind="add"
                            />
                          ) : (
                            row.right.text || " "
                          )
                        ) : (
                          " "
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          );
        }

        const inlineMap = buildInlineHighlightMap(hunk.rows);
        return (
          <div key={hunkIdx} className="diff-hunk-block">
            <div className="diff-hunk-bar">
              <span className="diff-hunk-range">{hunk.range}</span>
              {hunk.context && (
                <span className="diff-hunk-ctx">{hunk.context}</span>
              )}
            </div>
            <table className="diff-table diff-table-unified">
              <colgroup>
                <col className="diff-col-num" />
                <col className="diff-col-num" />
                <col className="diff-col-sign" />
                <col className="diff-col-code" />
              </colgroup>
              <tbody>
                {hunk.rows.map((row, rowIdx) => (
                  <tr key={rowIdx} className={"diff-row-" + row.type}>
                    <td className="diff-num">{row.oldNum ?? ""}</td>
                    <td className="diff-num">{row.newNum ?? ""}</td>
                    <td className="diff-sign">
                      {row.type === "add"
                        ? "+"
                        : row.type === "del"
                          ? "−"
                          : ""}
                    </td>
                    <td className="diff-code">
                      {row.type === "add" || row.type === "del" ? (
                        <Segments
                          segments={inlineMap.get(rowIdx)}
                          fallback={row.text}
                          kind={row.type}
                        />
                      ) : (
                        row.text || " "
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      })}
      {parsed.truncated && (
        <div className="diff-truncated-note">… (diff truncated)</div>
      )}
    </div>
  );
}

export function DiffModal({
  files,
  selectedFile,
  onSelectFile,
  diffText,
  loadingDiff,
  branch,
  onInsertReference,
  close,
}: {
  files: ChangedFile[];
  selectedFile: ChangedFile;
  onSelectFile: (file: ChangedFile) => void;
  diffText: string;
  loadingDiff: boolean;
  branch: string | null;
  onInsertReference?: (text: string) => void;
  close: () => void;
}) {
  const t = useTranslations();
  const dialog = useRef<HTMLDialogElement>(null);
  const [mode, setMode] = useState<DiffViewMode>("split");
  const [wrap, setWrap] = useState(false);
  const [copiedPath, setCopiedPath] = useState(false);

  useEffect(() => {
    const el = dialog.current;
    if (el && !el.open) el.showModal();
  }, []);

  const currentIndex = files.findIndex((f) => f.path === selectedFile.path);
  const hasPrev = currentIndex > 0;
  const hasNext = currentIndex >= 0 && currentIndex < files.length - 1;

  function stepFile(delta: number) {
    const next = files[currentIndex + delta];
    if (next) onSelectFile(next);
  }

  async function copyPath() {
    if (await copyTextToClipboard(selectedFile.path)) {
      setCopiedPath(true);
      window.setTimeout(() => setCopiedPath(false), 1600);
    }
  }

  return (
    <dialog
      ref={dialog}
      className="diff-modal"
      aria-label={selectedFile.path}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      onClick={(event) => {
        if (event.target === dialog.current) close();
      }}
    >
      <div className="diff-modal-shell">
        <header className="diff-modal-header">
          <div className="diff-modal-title">
            <span
              className={
                "change-status status-" +
                (selectedFile.status === "?"
                  ? "untracked"
                  : selectedFile.status.toLowerCase())
              }
            >
              {selectedFile.status}
            </span>
            <strong title={selectedFile.path}>{selectedFile.path}</strong>
            {branch && <span className="diff-modal-branch">{branch}</span>}
            <span className="change-stats">
              {selectedFile.additions > 0 && (
                <em className="stat-add">+{selectedFile.additions}</em>
              )}
              {selectedFile.deletions > 0 && (
                <em className="stat-del">-{selectedFile.deletions}</em>
              )}
            </span>
          </div>
          <div className="diff-modal-controls">
            {files.length > 1 && (
              <div className="diff-nav-group">
                <button
                  type="button"
                  className="icon-button"
                  disabled={!hasPrev}
                  title={t.diffPrevFile}
                  aria-label={t.diffPrevFile}
                  onClick={() => stepFile(-1)}
                >
                  <ChevronLeft size={15} />
                </button>
                <span className="diff-nav-counter">
                  {currentIndex + 1} / {files.length}
                </span>
                <button
                  type="button"
                  className="icon-button"
                  disabled={!hasNext}
                  title={t.diffNextFile}
                  aria-label={t.diffNextFile}
                  onClick={() => stepFile(1)}
                >
                  <ChevronRight size={15} />
                </button>
              </div>
            )}
            <div className="diff-mode-toggle" role="group">
              <button
                type="button"
                aria-pressed={mode === "unified"}
                onClick={() => setMode("unified")}
                title={t.diffUnified}
                aria-label={t.diffUnified}
              >
                <Rows2 size={14} />
              </button>
              <button
                type="button"
                aria-pressed={mode === "split"}
                onClick={() => setMode("split")}
                title={t.diffSplit}
                aria-label={t.diffSplit}
              >
                <Columns2 size={14} />
              </button>
            </div>
            <button
              type="button"
              className="icon-button"
              aria-pressed={wrap}
              title={t.diffWrap}
              aria-label={t.diffWrap}
              onClick={() => setWrap(!wrap)}
            >
              <WrapText size={14} />
            </button>
            <button
              type="button"
              className="icon-button"
              title={t.diffCopyPath}
              aria-label={t.diffCopyPath}
              onClick={() => void copyPath()}
            >
              {copiedPath ? <Check size={14} /> : <Copy size={14} />}
            </button>
            {onInsertReference && (
              <button
                type="button"
                className="icon-button"
                title={t.diffReferenceFile}
                aria-label={t.diffReferenceFile}
                onClick={() => {
                  onInsertReference(`\`${selectedFile.path}\` `);
                  close();
                }}
              >
                <MessageSquarePlus size={14} />
              </button>
            )}
            <button
              type="button"
              className="icon-button"
              title={t.openFile}
              aria-label={t.openFile}
              onClick={() =>
                void api.openExternalLink(
                  "file://" + encodeURI(selectedFile.abs_path),
                )
              }
            >
              <ExternalLink size={14} />
            </button>
            <CopyButton text={diffText} />
            <button
              type="button"
              className="icon-button"
              title={t.diffCloseModal}
              aria-label={t.diffCloseModal}
              onClick={close}
            >
              <X size={16} />
            </button>
          </div>
        </header>
        <div className="diff-modal-body">
          {files.length > 1 && (
            <aside className="diff-modal-files">
              {files.map((file) => {
                const parts = file.path.split("/");
                const name = parts.pop() ?? file.path;
                const dir = parts.join("/");
                const active = file.path === selectedFile.path;
                return (
                  <button
                    key={file.path}
                    type="button"
                    className={"diff-modal-file" + (active ? " active" : "")}
                    aria-pressed={active}
                    title={file.path}
                    onClick={() => onSelectFile(file)}
                  >
                    <span
                      className={
                        "change-status status-" +
                        (file.status === "?"
                          ? "untracked"
                          : file.status.toLowerCase())
                      }
                    >
                      {file.status}
                    </span>
                    <span className="change-name">
                      <strong>{name}</strong>
                      {dir && <small>{dir}</small>}
                    </span>
                    <span className="change-stats">
                      {file.additions > 0 && (
                        <em className="stat-add">+{file.additions}</em>
                      )}
                      {file.deletions > 0 && (
                        <em className="stat-del">-{file.deletions}</em>
                      )}
                    </span>
                  </button>
                );
              })}
            </aside>
          )}
          <div className="diff-modal-content">
            {loadingDiff ? (
              <p className="muted diff-empty">{t.loadingDiff}</p>
            ) : (
              <DiffViewer diff={diffText} mode={mode} wrap={wrap} expanded />
            )}
          </div>
        </div>
      </div>
    </dialog>
  );
}
