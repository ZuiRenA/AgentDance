import { formatDuration } from "./duration";
import { api } from "./api";
import { addProject, removeProject } from "./projects";
import {
  pipelineLabel,
  presetLabels,
  providerNote,
  useTranslations,
} from "./i18n";
import { useEffect, useRef, useState } from "react";
import {
  AlertCircle,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Code2,
  Columns2,
  Copy,
  ExternalLink,
  Eye,
  FileCode2,
  FileDiff,
  FileText,
  FolderPlus,
  GitBranch,
  Globe,
  Layers,
  Loader2,
  Maximize2,
  MessageSquarePlus,
  MessagesSquare,
  Monitor,
  Moon,
  Plug,
  RefreshCw,
  Rows2,
  Search,
  Settings2,
  Sparkles,
  Star,
  Sun,
  Trash2,
  WrapText,
  X,
} from "lucide-react";
import {
  CodeBlock,
  CopyButton,
  copyTextToClipboard,
  Markdown,
} from "./Markdown";
import { DiffModal, DiffViewer } from "./DiffViewer";
import type { DiffViewMode } from "./DiffViewer";
import {
  HtmlSandboxFrame,
  isHtmlArtifact,
  isPreviewablePath,
  LivePreviewPane,
} from "./LivePreview";
import { SidechatPanel, type SidechatStream } from "./SidechatPanel";
import {
  defaultInspectorTab,
  hasSidechatActivity,
  type InspectorTab,
} from "./sidebarUtils";
import { names, PresetIcon, ProviderIcon, ProviderMark } from "./ProviderMark";
import { defaultProvider } from "./providerDefaults";
import { providerKinds } from "./types";
import type {
  AppConfig,
  Artifact,
  ChangedFile,
  CliPreset,
  Message,
  Preset,
  Provider,
  ProviderConfig,
  ProviderHealth,
  StepResult,
  Bootstrap,
  WorkspaceChanges,
} from "./types";

export function Health({ health }: { health: ProviderHealth }) {
  const t = useTranslations();
  return (
    <span
      className={"health " + health.status}
      title={
        health.note
          ? providerNote(t, health.note)
          : (health.version ?? health.binary)
      }
    >
      <i />
      <span className="sr-only">{t[health.status]}</span>
    </span>
  );
}

type ProgressStatus = "idle" | "running" | "completed" | "failed";
export interface Progress {
  presetId: string;
  runId?: string;
  startedMs?: number;
  stageStartedMs?: number;
  stageId?: string;
  status: ProgressStatus;
  output: Record<string, StepResult>;
  error?: string;
}

export function WorkflowProgressCard({
  now,
  preset,
  progress,
}: {
  now: number;
  preset: Preset;
  progress: Progress;
}) {
  const t = useTranslations();
  const labels = presetLabels(t, preset.id, preset.name, preset.description);
  const currentStage = preset.stages.findIndex(
    (stage) => stage.id === progress.stageId,
  );
  return (
    <section
      className="workflow-live-card"
      aria-label={labels.name}
    >
      <header className="workflow-live-header">
        <span className="workflow-live-title">
          <PresetIcon presetId={preset.id} size={14} />
          <strong>{labels.name}</strong>
        </span>
        <span
          className={"progress " + progress.status}
          title={t[progress.status]}
          aria-label={t[progress.status]}
        >
          {progress.status === "running" ? (
            <Loader2 size={12} className="spinning" />
          ) : progress.status === "completed" ? (
            <CheckCircle2 size={12} />
          ) : progress.status === "failed" ? (
            <AlertCircle size={12} />
          ) : null}
          {progress.status === "running" && (
            <span className="duration">
              {formatDuration(Math.max(0, now - (progress.startedMs ?? now)))}
            </span>
          )}
        </span>
      </header>
      <div className="workflow-live-stages">
        {preset.stages.map((stage, index) => {
          const stageDone = stage.steps.every((step) =>
            Boolean(progress.output[step.id]),
          );
          const status = stageDone
            ? "completed"
            : index === currentStage
              ? progress.status
              : "idle";
          return (
            <div key={stage.id} className={"workflow-stage-chip " + status}>
              <span className="workflow-stage-dot">
                {stageDone ? <Check size={10} /> : index + 1}
              </span>
              <span>{pipelineLabel(t, stage.name)}</span>
              {status === "running" && (
                <small className="duration">
                  {formatDuration(
                    Math.max(0, now - (progress.stageStartedMs ?? now)),
                  )}
                </small>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}

const mcpClients = [
  ["claude_code", "Claude Code", "JSON"],
  ["codex_cli", "Codex CLI", "TOML"],
  ["gemini_cli", "Gemini CLI", "JSON"],
] as const;

function DiffStatBar({
  additions,
  deletions,
}: {
  additions: number;
  deletions: number;
}) {
  const total = additions + deletions;
  if (total === 0) return null;
  const blocks = 5;
  const addBlocks =
    additions === 0
      ? 0
      : deletions === 0
        ? blocks
        : Math.max(1, Math.min(blocks - 1, Math.round((additions / total) * blocks)));
  const delBlocks = blocks - addBlocks;
  return (
    <span className="diff-stat-bar" aria-hidden="true">
      {Array.from({ length: addBlocks }, (_, i) => (
        <i key={`a${i}`} className="bar-add" />
      ))}
      {Array.from({ length: delBlocks }, (_, i) => (
        <i key={`d${i}`} className="bar-del" />
      ))}
    </span>
  );
}

export function Inspector({
  sessionId,
  artifacts,
  messages,
  sidechatMessages = [],
  sidechatStream = null,
  sidechatRunning = false,
  sidechatWatchEnabled = false,
  sidechatWatching = false,
  sidechatProvider = null,
  sidechatError = "",
  sidechatRequest,
  workspacePath,
  refreshKey,
  bootstrap,
  previewRequest,
  onSelectSidechatProvider,
  onToggleSidechatWatch,
  onSendSidechat,
  onCancelSidechat,
  onClearSidechat,
  onInsertReference,
  onStartResize,
  onResetWidth,
  close,
}: {
  sessionId?: string;
  artifacts: Artifact[];
  messages: Message[];
  sidechatMessages?: Message[];
  sidechatStream?: SidechatStream | null;
  sidechatRunning?: boolean;
  sidechatWatchEnabled?: boolean;
  sidechatWatching?: boolean;
  sidechatProvider?: Provider | null;
  sidechatError?: string;
  sidechatRequest?: { text: string; seq: number } | null;
  workspacePath?: string;
  refreshKey?: string;
  bootstrap: Bootstrap | null;
  previewRequest?: { path: string; seq: number } | null;
  onSelectSidechatProvider?: (provider: Provider | null) => void;
  onToggleSidechatWatch?: () => void;
  onSendSidechat?: (
    content: string,
    provider: Provider | null,
    includeMainContext: boolean,
  ) => void;
  onCancelSidechat?: () => void;
  onClearSidechat?: () => void;
  onInsertReference?: (text: string) => void;
  onStartResize?: (event: React.PointerEvent<HTMLDivElement>) => void;
  onResetWidth?: () => void;
  close: () => void;
}) {
  const t = useTranslations();
  const hasSidechat = hasSidechatActivity({
    sidechatCount: sidechatMessages.length,
    sidechatRunning,
    sidechatWatching,
    sidechatWatchEnabled,
    hasSidechatStream: Boolean(sidechatStream),
  });
  const userPickedTabRef = useRef(false);
  const [tab, setTab] = useState<InspectorTab>(() =>
    defaultInspectorTab({
      sidechatCount: sidechatMessages.length,
      sidechatRunning,
      sidechatWatching,
      sidechatWatchEnabled,
      hasSidechatStream: Boolean(sidechatStream),
      hasSidechatRequest: Boolean(sidechatRequest),
      hasPreviewRequest: Boolean(previewRequest?.path),
    }),
  );
  function selectTab(next: InspectorTab) {
    userPickedTabRef.current = true;
    setTab(next);
  }
  const [previewMounted, setPreviewMounted] = useState(false);
  const [selected, setSelected] = useState("");
  const [previewTargetPath, setPreviewTargetPath] = useState<string | null>(
    null,
  );
  const [artifactHtmlMode, setArtifactHtmlMode] = useState<boolean>(true);
  const [changes, setChanges] = useState<WorkspaceChanges | null>(null);
  const [loadingChanges, setLoadingChanges] = useState(false);
  const [selectedFile, setSelectedFile] = useState<ChangedFile | null>(null);
  const [diffText, setDiffText] = useState("");
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [fileQuery, setFileQuery] = useState("");
  const [filesCollapsed, setFilesCollapsed] = useState(false);
  const [diffMode, setDiffMode] = useState<DiffViewMode>("unified");
  const [diffWrap, setDiffWrap] = useState(true);
  const [diffExpanded, setDiffExpanded] = useState(false);
  const [copiedPath, setCopiedPath] = useState(false);

  const visibleArtifacts = artifacts.filter(
    (item) => item.title.trim().toLowerCase() !== "delegate",
  );
  const artifact =
    visibleArtifacts.find((item) => item.id === selected) ??
    visibleArtifacts.at(-1);

  async function loadChanges() {
    if (!workspacePath) {
      setChanges(null);
      setSelectedFile(null);
      setDiffText("");
      return;
    }
    setLoadingChanges(true);
    try {
      const result = await api.getWorkspaceChanges(workspacePath);
      setChanges(result);
      setSelectedFile((current) => {
        if (current) {
          const updated = result.files.find((f) => f.path === current.path);
          if (updated) return updated;
        }
        return result.files[0] ?? null;
      });
    } catch {
      setChanges(null);
      setSelectedFile(null);
    } finally {
      setLoadingChanges(false);
    }
  }

  useEffect(() => {
    if (tab === "preview" && !previewMounted) {
      setPreviewMounted(true);
    }
  }, [tab, previewMounted]);

  useEffect(() => {
    if (!previewRequest?.path) return;
    userPickedTabRef.current = true;
    setPreviewTargetPath(previewRequest.path);
    setPreviewMounted(true);
    setTab("preview");
  }, [previewRequest?.path, previewRequest?.seq]);

  useEffect(() => {
    if (!sidechatRequest?.seq) return;
    userPickedTabRef.current = true;
    setTab("sidechat");
  }, [sidechatRequest?.seq]);

  useEffect(() => {
    if (!userPickedTabRef.current && hasSidechat && tab !== "sidechat") {
      setTab("sidechat");
    }
  }, [hasSidechat, tab]);

  useEffect(() => {
    void loadChanges();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workspacePath, refreshKey]);

  useEffect(() => {
    if (tab !== "changes") return;
    const onFocus = () => void loadChanges();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab, workspacePath]);

  useEffect(() => {
    let cancelled = false;
    if (!workspacePath || !selectedFile) {
      setDiffText("");
      return;
    }
    setLoadingDiff(true);
    void api
      .getFileDiff(workspacePath, selectedFile.path)
      .then((text) => {
        if (!cancelled) setDiffText(text);
      })
      .catch(() => {
        if (!cancelled) setDiffText("");
      })
      .finally(() => {
        if (!cancelled) setLoadingDiff(false);
      });
    return () => {
      cancelled = true;
    };
  }, [workspacePath, selectedFile, refreshKey]);

  const filteredFiles = (changes?.files ?? []).filter((file) =>
    fileQuery.trim()
      ? file.path.toLowerCase().includes(fileQuery.trim().toLowerCase())
      : true,
  );

  async function copySelectedPath() {
    if (!selectedFile) return;
    if (await copyTextToClipboard(selectedFile.path)) {
      setCopiedPath(true);
      window.setTimeout(() => setCopiedPath(false), 1600);
    }
  }

  return (
    <aside className="inspector" aria-label={t.inspector}>
      {onStartResize && (
        <div
          className="inspector-resizer"
          role="separator"
          aria-orientation="vertical"
          aria-label={t.resizeInspector}
          title={t.resizeInspector}
          onPointerDown={onStartResize}
          onDoubleClick={onResetWidth}
        />
      )}
      <div className="inspector-topbar">
        <div
          className="inspector-tabs inspector-tabs-5"
          role="tablist"
          aria-label={t.inspector}
        >
          <button
            type="button"
            role="tab"
            aria-selected={tab === "sidechat"}
            aria-pressed={tab === "sidechat"}
            title={
              t.sidechatTab +
              (sidechatMessages.length ? ` (${sidechatMessages.length})` : "")
            }
            aria-label={t.sidechatTab}
            onClick={() => selectTab("sidechat")}
          >
            <MessagesSquare size={15} />
            {sidechatRunning || sidechatWatching ? (
              <i className="sidechat-tab-dot" aria-hidden="true" />
            ) : (
              sidechatMessages.length > 0 && (
                <span>{sidechatMessages.length}</span>
              )
            )}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "changes"}
            aria-pressed={tab === "changes"}
            title={
              t.changes +
              (changes?.files.length ? ` (${changes.files.length})` : "")
            }
            aria-label={t.changes}
            onClick={() => {
              selectTab("changes");
              void loadChanges();
            }}
          >
            <FileDiff size={15} />
            {(changes?.files.length ?? 0) > 0 && (
              <span>{changes?.files.length}</span>
            )}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "preview"}
            aria-pressed={tab === "preview"}
            title={t.previewTab}
            aria-label={t.previewTab}
            onClick={() => selectTab("preview")}
          >
            <Eye size={15} />
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "artifacts"}
            aria-pressed={tab === "artifacts"}
            title={
              t.artifacts +
              (visibleArtifacts.length ? ` (${visibleArtifacts.length})` : "")
            }
            aria-label={t.artifacts}
            onClick={() => selectTab("artifacts")}
          >
            <Layers size={15} />
            {visibleArtifacts.length > 0 && (
              <span>{visibleArtifacts.length}</span>
            )}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "mcp"}
            aria-pressed={tab === "mcp"}
            title={t.mcp}
            aria-label={t.mcp}
            onClick={() => selectTab("mcp")}
          >
            <Plug size={15} />
          </button>
        </div>
        <button
          type="button"
          className="icon-button"
          title={t.closeInspector}
          aria-label={t.closeInspector}
          onClick={close}
        >
          <X size={15} />
        </button>
      </div>
      <div className="inspector-body">
        {tab === "changes" ? (
          changes && changes.is_git_repo ? (
            <>
              <div className="changes-bar">
                {changes.branch && (
                  <span className="branch-pill">
                    <GitBranch size={12} /> {changes.branch}
                  </span>
                )}
                {(changes.total_additions > 0 ||
                  changes.total_deletions > 0) && (
                  <span className="diff-totals">
                    <em className="stat-add">+{changes.total_additions}</em>
                    <em className="stat-del">-{changes.total_deletions}</em>
                  </span>
                )}
                <button
                  type="button"
                  className="icon-button"
                  title={t.diffCollapseFiles}
                  aria-label={t.diffCollapseFiles}
                  aria-expanded={!filesCollapsed}
                  onClick={() => setFilesCollapsed(!filesCollapsed)}
                >
                  {filesCollapsed ? (
                    <ChevronRight size={14} />
                  ) : (
                    <ChevronDown size={14} />
                  )}
                </button>
                <button
                  type="button"
                  className="icon-button"
                  title={t.refresh}
                  aria-label={t.refresh}
                  disabled={loadingChanges}
                  onClick={() => void loadChanges()}
                >
                  <RefreshCw
                    size={13}
                    className={loadingChanges ? "spinning" : ""}
                  />
                </button>
              </div>
              {changes.files.length > 0 ? (
                <>
                  {!filesCollapsed && (
                    <>
                      {changes.files.length > 4 && (
                        <div className="change-filter">
                          <Search size={12} />
                          <input
                            type="search"
                            value={fileQuery}
                            onChange={(event) =>
                              setFileQuery(event.target.value)
                            }
                            placeholder={t.diffFilterFiles}
                            aria-label={t.diffFilterFiles}
                          />
                        </div>
                      )}
                      <div className="change-list">
                        {filteredFiles.map((file) => {
                          const parts = file.path.split("/");
                          const name = parts.pop() ?? file.path;
                          const dir = parts.join("/");
                          const active = selectedFile?.path === file.path;
                          return (
                            <div
                              key={file.path}
                              data-file-path={file.abs_path}
                              className={
                                "change-row" + (active ? " active" : "")
                              }
                            >
                              <button
                                type="button"
                                className="change-select"
                                aria-pressed={active}
                                title={file.path}
                                onClick={() => setSelectedFile(file)}
                                onDoubleClick={() => {
                                  setSelectedFile(file);
                                  setDiffExpanded(true);
                                }}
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
                                    <em className="stat-add">
                                      +{file.additions}
                                    </em>
                                  )}
                                  {file.deletions > 0 && (
                                    <em className="stat-del">
                                      -{file.deletions}
                                    </em>
                                  )}
                                  <DiffStatBar
                                    additions={file.additions}
                                    deletions={file.deletions}
                                  />
                                </span>
                              </button>
                              {isPreviewablePath(file.path) && (
                                <button
                                  type="button"
                                  className="icon-button change-open"
                                  title={t.previewTab}
                                  aria-label={t.previewTab + " · " + file.path}
                                  onClick={() => {
                                    setPreviewTargetPath(
                                      file.abs_path || file.path,
                                    );
                                    setTab("preview");
                                  }}
                                >
                                  <Eye size={12} />
                                </button>
                              )}
                              <button
                                type="button"
                                className="icon-button change-open"
                                title={t.openFile}
                                aria-label={t.openFile + " · " + file.path}
                                onClick={() =>
                                  void api.openExternalLink(
                                    "file://" + encodeURI(file.abs_path),
                                  )
                                }
                              >
                                <ExternalLink size={12} />
                              </button>
                            </div>
                          );
                        })}
                      </div>
                    </>
                  )}
                  {selectedFile && (
                    <section className="artifact-preview diff-card">
                      <div className="diff-card-header">
                        <div className="diff-card-title" title={selectedFile.path}>
                          <strong>{selectedFile.path.split("/").pop()}</strong>
                          {selectedFile.path.includes("/") && (
                            <small>
                              {selectedFile.path.slice(
                                0,
                                selectedFile.path.lastIndexOf("/"),
                              )}
                            </small>
                          )}
                        </div>
                        <div className="diff-card-actions">
                          <button
                            type="button"
                            className="icon-button"
                            aria-pressed={diffMode === "split"}
                            title={
                              diffMode === "split" ? t.diffUnified : t.diffSplit
                            }
                            aria-label={
                              diffMode === "split" ? t.diffUnified : t.diffSplit
                            }
                            onClick={() =>
                              setDiffMode((m) =>
                                m === "unified" ? "split" : "unified",
                              )
                            }
                          >
                            {diffMode === "split" ? (
                              <Rows2 size={13} />
                            ) : (
                              <Columns2 size={13} />
                            )}
                          </button>
                          <button
                            type="button"
                            className="icon-button"
                            aria-pressed={diffWrap}
                            title={t.diffWrap}
                            aria-label={t.diffWrap}
                            onClick={() => setDiffWrap(!diffWrap)}
                          >
                            <WrapText size={13} />
                          </button>
                          <button
                            type="button"
                            className="icon-button"
                            title={t.diffCopyPath}
                            aria-label={t.diffCopyPath}
                            onClick={() => void copySelectedPath()}
                          >
                            {copiedPath ? (
                              <Check size={13} />
                            ) : (
                              <Copy size={13} />
                            )}
                          </button>
                          {onInsertReference && (
                            <button
                              type="button"
                              className="icon-button"
                              title={t.diffReferenceFile}
                              aria-label={t.diffReferenceFile}
                              onClick={() =>
                                onInsertReference(`\`${selectedFile.path}\` `)
                              }
                            >
                              <MessageSquarePlus size={13} />
                            </button>
                          )}
                          <button
                            type="button"
                            className="icon-button"
                            title={t.diffExpand}
                            aria-label={t.diffExpand}
                            onClick={() => setDiffExpanded(true)}
                          >
                            <Maximize2 size={13} />
                          </button>
                          <CopyButton text={diffText} compact />
                        </div>
                      </div>
                      {loadingDiff ? (
                        <p className="muted diff-empty">{t.loadingDiff}</p>
                      ) : (
                        <DiffViewer
                          diff={diffText}
                          mode={diffMode}
                          wrap={diffWrap}
                        />
                      )}
                    </section>
                  )}
                  {diffExpanded && selectedFile && (
                    <DiffModal
                      files={changes.files}
                      selectedFile={selectedFile}
                      onSelectFile={setSelectedFile}
                      diffText={diffText}
                      loadingDiff={loadingDiff}
                      branch={changes.branch}
                      onInsertReference={onInsertReference}
                      close={() => setDiffExpanded(false)}
                    />
                  )}
                </>
              ) : (
                <div className="inspector-empty">
                  <span className="inspector-empty-icon">
                    <FileDiff size={20} strokeWidth={1.7} />
                  </span>
                  <strong>{t.noChanges}</strong>
                </div>
              )}
            </>
          ) : (
            <div className="inspector-empty">
              <span className="inspector-empty-icon">
                <FileDiff size={20} strokeWidth={1.7} />
              </span>
              <strong>{t.notGitRepo}</strong>
            </div>
          )
        ) : tab === "preview" || tab === "sidechat" ? null : tab === "artifacts" ? (
          artifact ? (
            <>
              <div className="artifact-list">
                {visibleArtifacts.map((item) => {
                  const Icon = item.kind === "code" ? FileCode2 : FileText;
                  return (
                    <button
                      key={item.id}
                      aria-pressed={artifact.id === item.id}
                      onClick={() => setSelected(item.id)}
                    >
                      <Icon size={15} />
                      <strong>{item.title}</strong>
                    </button>
                  );
                })}
              </div>
              <section className="artifact-preview">
                <div className="section-heading">
                  <h3>{artifact.title}</h3>
                  <div className="artifact-heading-actions">
                    {isHtmlArtifact(artifact) && (
                      <button
                        type="button"
                        className="icon-button"
                        aria-pressed={artifactHtmlMode}
                        title={artifactHtmlMode ? t.sourceMode : t.previewMode}
                        aria-label={
                          artifactHtmlMode ? t.sourceMode : t.previewMode
                        }
                        onClick={() => setArtifactHtmlMode((v) => !v)}
                      >
                        {artifactHtmlMode ? (
                          <Code2 size={13} />
                        ) : (
                          <Eye size={13} />
                        )}
                      </button>
                    )}
                    <CopyButton text={artifact.content} compact />
                  </div>
                </div>
                {isHtmlArtifact(artifact) && artifactHtmlMode ? (
                  <HtmlSandboxFrame html={artifact.content} />
                ) : artifact.kind === "code" &&
                  !/^(?:#{1,6}\s|\s*```)/m.test(artifact.content) ? (
                  <pre>
                    <code>{artifact.content}</code>
                  </pre>
                ) : (
                  <Markdown content={artifact.content} />
                )}
              </section>
            </>
          ) : (
            <div className="inspector-empty">
              <span className="inspector-empty-icon">
                <Layers size={20} strokeWidth={1.7} />
              </span>
              <strong>{t.noArtifacts}</strong>
            </div>
          )
        ) : (
          <>
            <div className="mcp-health-strip" aria-label={t.providerHealth}>
              {bootstrap?.providers.map((provider) => (
                <div
                  key={provider.provider}
                  className="mcp-health-chip"
                  title={`${names[provider.provider]} · ${provider.resolved_path ?? provider.binary}`}
                >
                  <ProviderMark provider={provider.provider} />
                  <Health health={provider} />
                </div>
              ))}
            </div>
            {bootstrap &&
              mcpClients.map(([key, name, format]) => (
                <section key={key}>
                  <h4>{name}</h4>
                  <CodeBlock
                    text={bootstrap.mcp_snippets[key]}
                    label={format}
                  />
                </section>
              ))}
          </>
        )}
        {previewMounted && (
          <div
            className="preview-keepalive"
            style={{ display: tab === "preview" ? "flex" : "none" }}
          >
            <LivePreviewPane
              active={tab === "preview"}
              workspacePath={workspacePath}
              messages={messages}
              artifacts={visibleArtifacts}
              requestedPath={previewTargetPath}
              refreshKey={refreshKey}
            />
          </div>
        )}
        <div
          className="sidechat-keepalive"
          style={{ display: tab === "sidechat" ? "flex" : "none" }}
        >
          <SidechatPanel
            sessionId={sessionId}
            messages={sidechatMessages}
            stream={sidechatStream}
            running={sidechatRunning}
            watchEnabled={sidechatWatchEnabled}
            watching={sidechatWatching}
            error={sidechatError}
            bootstrap={bootstrap}
            workspacePath={workspacePath}
            draftRequest={sidechatRequest}
            selectedProvider={sidechatProvider}
            onSelectProvider={(provider) => onSelectSidechatProvider?.(provider)}
            onToggleWatch={() => onToggleSidechatWatch?.()}
            onSend={(content, provider, includeMainContext) =>
              onSendSidechat?.(content, provider, includeMainContext)
            }
            onCancel={() => onCancelSidechat?.()}
            onClear={() => onClearSidechat?.()}
            onInsertToMain={onInsertReference}
          />
        </div>
      </div>
    </aside>
  );
}

function formatArgs(args: string[]) {
  return args
    .map((arg) => {
      if (arg && !/[\s,"\\']/.test(arg)) return arg;
      return '"' + arg.replace(/["\\]/g, (char) => "\\" + char) + '"';
    })
    .join(", ");
}

function parseArgs(input: string, closeQuote: string): string[] {
  const args: string[] = [];
  let token: string | undefined;
  let quote = "";
  for (let i = 0; i < input.length; i++) {
    const char = input[i];
    if (
      char === "\\" &&
      quote !== "'" &&
      /[\s,"'\\]/.test(input[i + 1] ?? "")
    ) {
      token = (token ?? "") + input[++i];
    } else if (char === quote) {
      quote = "";
    } else if (!quote && (char === '"' || char === "'")) {
      quote = char;
      token ??= "";
    } else if (!quote && /[\s,]/.test(char)) {
      if (token !== undefined) args.push(token);
      token = undefined;
    } else {
      token = (token ?? "") + char;
    }
  }
  if (quote) throw new Error(closeQuote);
  if (token !== undefined) args.push(token);
  return args;
}

export function Settings({
  config,
  presets,
  close,
  save,
}: {
  config: AppConfig;
  presets: CliPreset[];
  close: () => void;
  save: (config: AppConfig) => Promise<void>;
}) {
  const t = useTranslations();
  const dialog = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState<AppConfig>(() => ({
    ...config,
    auto_compact: config.auto_compact ?? {
      enabled: true,
      message_threshold: 120,
      char_threshold: 500_000,
    },
    prevent_sleep_while_running: config.prevent_sleep_while_running ?? true,
  }));
  const autoCompact = draft.auto_compact ?? {
    enabled: true,
    message_threshold: 120,
    char_threshold: 500_000,
  };
  const preventSleep = draft.prevent_sleep_while_running ?? true;
  const [args, setArgs] = useState(() =>
    Object.fromEntries(
      providerKinds.map((provider) => [
        provider,
        formatArgs(
          (config.providers[provider] ?? defaultProvider(provider)).args,
        ),
      ]),
    ),
  );
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [picking, setPicking] = useState(false);
  const [syncingProjects, setSyncingProjects] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  function patch(provider: Provider, fields: Partial<ProviderConfig>) {
    setDraft((current) => ({
      ...current,
      providers: {
        ...current.providers,
        [provider]: {
          ...(current.providers[provider] ?? {
            ...defaultProvider(provider),
            enabled: false,
          }),
          ...fields,
        },
      },
    }));
  }

  async function browse() {
    setPicking(true);
    setError("");
    try {
      const path = await api.pickWorkspaceDirectory(
        draft.default_workspace,
        t.pickFolder,
      );
      if (path) setDraft((current) => addProject(current, path));
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally {
      setPicking(false);
    }
  }

  async function syncProjects() {
    setSyncingProjects(true);
    setError("");
    try {
      const updated = await api.syncExternalProjects(true);
      setDraft((current) => ({
        ...current,
        workspaces: [
          ...current.workspaces.map((project) => {
            const linked = updated.workspaces.find(
              (item) => item.id === project.id || item.path === project.path,
            );
            return linked
              ? {
                  ...project,
                  agy_project_id: linked.agy_project_id,
                  codex_project_id: linked.codex_project_id,
                  extra_dirs: linked.extra_dirs,
                }
              : project;
          }),
          ...updated.workspaces.filter(
            (item) =>
              !config.workspaces.some((original) => original.id === item.id) &&
              !current.workspaces.some(
                (project) =>
                  project.id === item.id || project.path === item.path,
              ),
          ),
        ],
      }));
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally {
      setSyncingProjects(false);
    }
  }

  async function submit() {
    if (saving || picking || syncingProjects) return;
    setError("");
    setSaving(true);
    try {
      const providers = { ...draft.providers };
      for (const provider of providerKinds) {
        const fields = providers[provider];
        if (
          !fields &&
          args[provider] === formatArgs(defaultProvider(provider).args)
        )
          continue;
        const entry = fields ?? {
          ...defaultProvider(provider),
          enabled: false,
        };
        const binary = entry.binary.trim();
        if (entry.enabled && !binary)
          throw new Error(names[provider] + t.requiresBinary);
        providers[provider] = {
          ...entry,
          binary,
          args: parseArgs(args[provider], t.closeQuote),
        };
      }
      await save({ ...draft, providers });
    } catch (error) {
      setError(String(error));
    } finally {
      setSaving(false);
    }
  }

  return (
    <dialog
      ref={dialog}
      className="settings"
      aria-labelledby="settings-title"
      onCancel={(event) => {
        event.preventDefault();
        if (!saving && !picking) close();
      }}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <header className="settings-header">
          <h2 id="settings-title" className="settings-title-row">
            <Settings2 size={16} /> {t.settings}
          </h2>
          <button
            type="button"
            className="icon-button"
            title={t.closeSettings}
            aria-label={t.closeSettings}
            disabled={saving || picking || syncingProjects}
            onClick={close}
          >
            <X size={16} />
          </button>
        </header>
        <fieldset
          disabled={saving || picking || syncingProjects}
          className="settings-body"
        >
          <section className="settings-section">
            <h3>{t.appearance}</h3>
            <label>
              {t.networkProxy}
              <input
                value={draft.proxy_url ?? ""}
                placeholder={t.proxyPlaceholder}
                onChange={(event) =>
                  setDraft({ ...draft, proxy_url: event.target.value })
                }
              />
            </label>
            <div className="appearance-fields">
              <div className="segmented" role="group" aria-label={t.theme}>
                {(
                  [
                    ["system", Monitor],
                    ["light", Sun],
                    ["dark", Moon],
                  ] as const
                ).map(([theme, Icon]) => (
                  <button
                    key={theme}
                    type="button"
                    title={t[theme]}
                    aria-label={t[theme]}
                    aria-pressed={draft.theme === theme}
                    onClick={() => setDraft({ ...draft, theme })}
                  >
                    <Icon size={14} />
                  </button>
                ))}
              </div>
              <div className="segmented" role="group" aria-label={t.language}>
                {(["system", "zh", "en"] as const).map((language) => (
                  <button
                    key={language}
                    type="button"
                    title={t[language]}
                    aria-label={t[language]}
                    aria-pressed={draft.language === language}
                    onClick={() => setDraft({ ...draft, language })}
                  >
                    {language === "system" ? (
                      <Globe size={14} />
                    ) : language === "zh" ? (
                      "中"
                    ) : (
                      "EN"
                    )}
                  </button>
                ))}
              </div>
            </div>
          </section>
          <section className="settings-section">
            <div className="section-heading">
              <h3>{t.contextManagement}</h3>
              <label className="switch">
                <input
                  type="checkbox"
                  checked={autoCompact.enabled}
                  onChange={(event) =>
                    setDraft({
                      ...draft,
                      auto_compact: {
                        ...autoCompact,
                        enabled: event.target.checked,
                      },
                    })
                  }
                />{" "}
                {t.autoCompact}
              </label>
            </div>
            <p className="muted settings-hint">{t.autoCompactHint}</p>
            <div className="provider-fields">
              <label>
                {t.autoCompactMessages}
                <input
                  type="number"
                  min={6}
                  max={2000}
                  disabled={!autoCompact.enabled}
                  value={autoCompact.message_threshold}
                  onChange={(event) =>
                    setDraft({
                      ...draft,
                      auto_compact: {
                        ...autoCompact,
                        message_threshold: Math.max(
                          6,
                          Number(event.target.value) || 120,
                        ),
                      },
                    })
                  }
                />
              </label>
              <label>
                {t.autoCompactChars}
                <input
                  type="number"
                  min={4000}
                  max={2000000}
                  step={10000}
                  disabled={!autoCompact.enabled}
                  value={autoCompact.char_threshold}
                  onChange={(event) =>
                    setDraft({
                      ...draft,
                      auto_compact: {
                        ...autoCompact,
                        char_threshold: Math.max(
                          4000,
                          Number(event.target.value) || 500000,
                        ),
                      },
                    })
                  }
                />
              </label>
            </div>
            <label className="switch provider-auto-approve">
              <input
                type="checkbox"
                checked={preventSleep}
                onChange={(event) =>
                  setDraft({
                    ...draft,
                    prevent_sleep_while_running: event.target.checked,
                  })
                }
              />{" "}
              {t.preventSleep}
            </label>
            <p className="muted settings-hint">{t.preventSleepHint}</p>
          </section>
          <section className="settings-section">
            <div className="section-heading">
              <h3>{t.projectWorkspaces}</h3>
              <div className="section-icon-actions">
                <button
                  className="icon-button"
                  type="button"
                  title={syncingProjects ? t.syncingProjects : t.syncProjects}
                  aria-label={t.syncProjects}
                  disabled={saving || picking || syncingProjects}
                  onClick={() => void syncProjects()}
                >
                  <RefreshCw
                    size={14}
                    className={syncingProjects ? "spinning" : ""}
                  />
                </button>
                <button
                  className="icon-button"
                  type="button"
                  title={t.addProject}
                  aria-label={t.addProject}
                  onClick={() => void browse()}
                >
                  <FolderPlus size={14} />
                </button>
              </div>
            </div>
            {draft.workspaces.map((project) => {
              const isDefault = draft.default_workspace === project.path;
              return (
                <div className="project-settings-row" key={project.id}>
                  <label>
                    <input
                      aria-label={t.projectName}
                      required
                      value={project.name}
                      onChange={(event) => {
                        const name = event.target.value;
                        setDraft({
                          ...draft,
                          workspaces: draft.workspaces.map((item) =>
                            item.id === project.id ? { ...item, name } : item,
                          ),
                        });
                      }}
                    />
                    <small title={project.path}>{project.path}</small>
                  </label>
                  {project.agy_project_id && (
                    <span
                      className="project-link-icon gemini"
                      title={t.agyLinked}
                      aria-label={t.agyLinked}
                    >
                      <ProviderIcon provider="gemini" size={12} />
                    </span>
                  )}
                  {project.codex_project_id && (
                    <span
                      className="project-link-icon codex"
                      title={t.codexLinked}
                      aria-label={t.codexLinked}
                    >
                      <ProviderIcon provider="codex" size={12} />
                    </span>
                  )}
                  <button
                    className={
                      "icon-button" + (isDefault ? " star-active" : "")
                    }
                    type="button"
                    title={isDefault ? t.defaultProject : t.setDefault}
                    aria-label={isDefault ? t.defaultProject : t.setDefault}
                    disabled={isDefault}
                    onClick={() =>
                      setDraft({ ...draft, default_workspace: project.path })
                    }
                  >
                    <Star
                      size={14}
                      fill={isDefault ? "currentColor" : "none"}
                    />
                  </button>
                  <button
                    className="icon-button delete"
                    type="button"
                    title={t.removeProject}
                    aria-label={t.removeProject}
                    disabled={draft.workspaces.length === 1}
                    onClick={() => setDraft(removeProject(draft, project.id))}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              );
            })}
          </section>
          <h3>{t.cliProviders}</h3>
          {providerKinds.map((provider) => {
            const fields = draft.providers[provider] ?? {
              ...defaultProvider(provider),
              enabled: false,
            };
            return (
              <section className="provider-settings" key={provider}>
                <div className="section-heading">
                  <h3>
                    <ProviderMark provider={provider} />
                    {names[provider]}
                  </h3>
                  <label className="switch">
                    <input
                      type="checkbox"
                      checked={fields.enabled}
                      onChange={(event) =>
                        patch(provider, { enabled: event.target.checked })
                      }
                    />{" "}
                    {t.enabled}
                  </label>
                </div>
                <div className="provider-fields">
                  <label>
                    {t.model}
                    <input
                      value={fields.model ?? ""}
                      placeholder={t.defaultModel}
                      onChange={(event) =>
                        patch(provider, {
                          model: event.target.value.trim() || null,
                        })
                      }
                    />
                  </label>
                  <label>
                    {t.reasoningEffort}
                    <select
                      value={fields.reasoning_effort ?? ""}
                      onChange={(event) =>
                        patch(provider, {
                          reasoning_effort: event.target.value || null,
                        })
                      }
                    >
                      {[
                        "",
                        "low",
                        "medium",
                        "high",
                        "xhigh",
                        "max",
                        "ultra",
                        ...(![
                          "low",
                          "medium",
                          "high",
                          "xhigh",
                          "max",
                          "ultra",
                        ].includes(fields.reasoning_effort ?? "") &&
                        fields.reasoning_effort
                          ? [fields.reasoning_effort]
                          : []),
                      ].map((level) => (
                        <option key={level} value={level}>
                          {level || t.defaultEffort}
                        </option>
                      ))}
                    </select>
                  </label>
                  {provider === "codex" && (
                    <label>
                      {t.speedTier}
                      <select
                        value={fields.service_tier ?? ""}
                        onChange={(event) =>
                          patch(provider, {
                            service_tier: event.target.value || null,
                          })
                        }
                      >
                        <option value="">{t.speedStandard}</option>
                        <option value="fast">{t.speedFast}</option>
                        <option value="ultrafast">{t.speedUltrafast}</option>
                      </select>
                    </label>
                  )}
                  <label>
                    {t.binary}
                    <input
                      value={fields.binary}
                      required={fields.enabled}
                      onChange={(event) =>
                        patch(provider, { binary: event.target.value })
                      }
                    />
                  </label>
                  <label>
                    {t.timeoutLabel}
                    <input
                      type="number"
                      min={0}
                      max={Number.MAX_SAFE_INTEGER}
                      required
                      value={fields.timeout_secs}
                      onChange={(event) =>
                        patch(provider, {
                          timeout_secs: Number(event.target.value),
                        })
                      }
                    />
                  </label>
                  <label className="args-field">
                    {t.arguments}
                    <input
                      value={args[provider]}
                      onChange={(event) =>
                        setArgs({ ...args, [provider]: event.target.value })
                      }
                    />
                  </label>
                </div>
                <label className="switch provider-auto-approve">
                  <input
                    type="checkbox"
                    checked={fields.auto_approve}
                    onChange={(event) =>
                      patch(provider, { auto_approve: event.target.checked })
                    }
                  />
                  {t.autoApprove}
                </label>
                {provider === "gemini" &&
                  presets.map((preset) => (
                    <button
                      key={preset.binary}
                      className="secondary"
                      type="button"
                      aria-pressed={fields.binary === preset.binary}
                      onClick={() => {
                        patch(provider, {
                          binary: preset.binary,
                          args: preset.args,
                        });
                        setArgs({ ...args, gemini: formatArgs(preset.args) });
                      }}
                    >
                      <Sparkles size={14} />{" "}
                      {preset.binary === "agy" ? t.useAgy : t.useGemini} (
                      <code>{preset.binary}</code>)
                    </button>
                  ))}
              </section>
            );
          })}
          {error && (
            <p className="error" role="alert">
              {error}
            </p>
          )}
        </fieldset>
        <footer className="settings-footer">
          <button
            className="icon-button settings-footer-btn"
            type="button"
            title={t.cancel}
            aria-label={t.cancel}
            disabled={saving || picking || syncingProjects}
            onClick={close}
          >
            <X size={15} />
          </button>
          <button
            className="primary settings-footer-btn"
            title={saving ? t.saving : t.save}
            aria-label={saving ? t.saving : t.save}
            disabled={saving || picking || syncingProjects}
          >
            {saving ? (
              <Loader2 size={15} className="spinning" />
            ) : (
              <Check size={15} />
            )}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
