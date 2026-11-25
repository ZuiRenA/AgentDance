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
  Boxes,
  Check,
  ChevronDown,
  ChevronRight,
  Columns2,
  Copy,
  ExternalLink,
  FileCode2,
  FileDiff,
  FileText,
  GitBranch,
  Maximize2,
  MessageSquarePlus,
  Play,
  RefreshCw,
  Rows2,
  Search,
  Sparkles,
  Workflow,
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
import { names, ProviderMark } from "./ProviderMark";
import { defaultProvider } from "./providerDefaults";
import { providerKinds } from "./types";
import type {
  AppConfig,
  Artifact,
  ChangedFile,
  CliPreset,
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

const presetIcons = [Workflow, Boxes, GitBranch];

export function Pipelines({
  now,
  presets,
  preset,
  selectPreset,
  goal,
  setGoal,
  progress,
  disabled,
  run,
}: {
  now: number;
  presets: Preset[];
  preset: Preset | undefined;
  selectPreset: (id: string) => void;
  goal: string;
  setGoal: (goal: string) => void;
  progress: Progress | undefined;
  disabled: boolean;
  run: () => void;
}) {
  const t = useTranslations();
  const currentStage =
    preset?.stages.findIndex((stage) => stage.id === progress?.stageId) ?? -1;
  return (
    <div className="scroll-pane">
      <div className="content-width pipeline-page">
        <header className="page-heading">
          <h1>{t.pipelines}</h1>
          <p>{t.pipelineIntro}</p>
        </header>
        <div className="preset-grid" aria-label={t.pipelinePresets}>
          {presets.map((item, index) => {
            const labels = presetLabels(
              t,
              item.id,
              item.name,
              item.description,
            );
            const Icon = presetIcons[index % presetIcons.length];
            return (
              <button
                key={item.id}
                className={
                  "preset " + (preset?.id === item.id ? "selected" : "")
                }
                aria-pressed={preset?.id === item.id}
                onClick={() => selectPreset(item.id)}
              >
                <span className="preset-icon">
                  <Icon size={19} />
                </span>
                <strong>{labels.name}</strong>
                <span>{labels.description}</span>
              </button>
            );
          })}
        </div>
        <form
          className="pipeline-goal"
          onSubmit={(event) => {
            event.preventDefault();
            run();
          }}
        >
          <label htmlFor="pipeline-goal">{t.goal}</label>
          <textarea
            id="pipeline-goal"
            value={goal}
            onChange={(event) => setGoal(event.target.value)}
            placeholder={t.goalHint}
            rows={3}
          />
          <button
            className="primary"
            disabled={disabled || !preset || !goal.trim()}
          >
            <Play size={15} /> {t.runPipeline}
          </button>
        </form>
        <div className="section-heading">
          <h2>{t.stages}</h2>
          <span className={"progress " + (progress?.status ?? "idle")}>
            {t[progress?.status ?? "idle"]}
            {progress?.status === "running" && (
              <span className="duration">
                {" "}
                ·{" "}
                {formatDuration(Math.max(0, now - (progress.startedMs ?? now)))}
              </span>
            )}
          </span>
        </div>
        {progress?.error && (
          <p className="error" role="alert">
            {progress.error}
          </p>
        )}
        <ol className="pipeline-stages">
          {preset?.stages.map((stage, index) => {
            const stageDone = stage.steps.every((step) =>
              Boolean(progress?.output[step.id]),
            );
            const status = stageDone
              ? "completed"
              : index === currentStage
                ? (progress?.status ?? "idle")
                : "idle";
            return (
              <li key={stage.id}>
                <span className={"stage-node " + status} aria-hidden="true" />
                <div className="stage-title">
                  <strong>{pipelineLabel(t, stage.name)}</strong>
                  <span className={"progress " + status}>
                    {t[status]}
                    {status === "running" && (
                      <span className="duration">
                        {" "}
                        ·{" "}
                        {formatDuration(
                          Math.max(0, now - (progress?.stageStartedMs ?? now)),
                        )}
                      </span>
                    )}
                  </span>
                </div>
                <div className="parallel-steps">
                  {stage.steps.map((step) => {
                    const result = progress?.output[step.id];
                    const label = (
                      <>
                        <ProviderMark provider={step.provider} />
                        <strong>{pipelineLabel(t, step.role)}</strong>
                        <small
                          className={
                            "progress " + (result ? "completed" : status)
                          }
                        >
                          {t[result ? "completed" : status]}
                        </small>
                      </>
                    );
                    return result ? (
                      <details className="step" key={step.id}>
                        <summary>{label}</summary>
                        <div className="step-output">
                          <small className="duration">
                            {formatDuration(result.latency_ms)}
                          </small>
                          <Markdown content={result.output} />
                        </div>
                      </details>
                    ) : (
                      <div className="step step-placeholder" key={step.id}>
                        {label}
                      </div>
                    );
                  })}
                </div>
              </li>
            );
          })}
        </ol>
      </div>
    </div>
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
  artifacts,
  workspacePath,
  refreshKey,
  bootstrap,
  onInsertReference,
  onStartResize,
  onResetWidth,
  close,
}: {
  artifacts: Artifact[];
  workspacePath?: string;
  refreshKey?: string;
  bootstrap: Bootstrap | null;
  onInsertReference?: (text: string) => void;
  onStartResize?: (event: React.PointerEvent<HTMLDivElement>) => void;
  onResetWidth?: () => void;
  close: () => void;
}) {
  const t = useTranslations();
  const [tab, setTab] = useState<"changes" | "artifacts" | "mcp">("changes");
  const [selected, setSelected] = useState("");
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
      <div className="inspector-header">
        <h2>{t.inspector}</h2>
        <button
          className="icon-button"
          aria-label={t.closeInspector}
          onClick={close}
        >
          <X size={16} />
        </button>
      </div>
      <div className="inspector-tabs inspector-tabs-3">
        <button
          aria-pressed={tab === "changes"}
          onClick={() => {
            setTab("changes");
            void loadChanges();
          }}
        >
          {t.changes} <span>{changes?.files.length ?? 0}</span>
        </button>
        <button
          aria-pressed={tab === "artifacts"}
          onClick={() => setTab("artifacts")}
        >
          {t.artifacts} <span>{visibleArtifacts.length}</span>
        </button>
        <button aria-pressed={tab === "mcp"} onClick={() => setTab("mcp")}>
          {t.mcp}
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
                  <p>{t.changesHint}</p>
                </div>
              )}
            </>
          ) : (
            <div className="inspector-empty">
              <span className="inspector-empty-icon">
                <FileDiff size={20} strokeWidth={1.7} />
              </span>
              <strong>{t.notGitRepo}</strong>
              <p>{t.changesHint}</p>
            </div>
          )
        ) : tab === "artifacts" ? (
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
                      <Icon size={16} />
                      <strong>{item.title}</strong>
                      <small>
                        {t[item.kind as keyof typeof t] ?? item.kind}
                      </small>
                    </button>
                  );
                })}
              </div>
              <section className="artifact-preview">
                <div className="section-heading">
                  <h3>{artifact.title}</h3>
                  <CopyButton text={artifact.content} />
                </div>
                {artifact.kind === "code" &&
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
                <FileText size={20} strokeWidth={1.7} />
              </span>
              <strong>{t.noArtifacts}</strong>
              <p>{t.artifactHint}</p>
            </div>
          )
        ) : (
          <>
            <h3>{t.providerHealth}</h3>
            <table>
              <thead>
                <tr>
                  <th>{t.provider}</th>
                  <th>{t.status}</th>
                </tr>
              </thead>
              <tbody>
                {bootstrap?.providers.map((provider) => (
                  <tr key={provider.provider}>
                    <td title={provider.resolved_path ?? provider.binary}>
                      {names[provider.provider]}
                    </td>
                    <td>
                      <Health health={provider} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            <h3>{t.mcpConfig}</h3>
            <p className="muted">{t.mcpHint}</p>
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
      message_threshold: 20,
      char_threshold: 30000,
    },
    prevent_sleep_while_running: config.prevent_sleep_while_running ?? true,
  }));
  const autoCompact = draft.auto_compact ?? {
    enabled: true,
    message_threshold: 20,
    char_threshold: 30000,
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
          <h2 id="settings-title">{t.settings}</h2>
          <button
            type="button"
            className="icon-button"
            aria-label={t.closeSettings}
            disabled={saving || picking || syncingProjects}
            onClick={close}
          >
            <X size={18} />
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
                {(["system", "light", "dark"] as const).map((theme) => (
                  <button
                    key={theme}
                    type="button"
                    aria-pressed={draft.theme === theme}
                    onClick={() => setDraft({ ...draft, theme })}
                  >
                    {t[theme]}
                  </button>
                ))}
              </div>
              <div className="segmented" role="group" aria-label={t.language}>
                {(["system", "zh", "en"] as const).map((language) => (
                  <button
                    key={language}
                    type="button"
                    aria-pressed={draft.language === language}
                    onClick={() => setDraft({ ...draft, language })}
                  >
                    {t[language]}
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
                  max={500}
                  disabled={!autoCompact.enabled}
                  value={autoCompact.message_threshold}
                  onChange={(event) =>
                    setDraft({
                      ...draft,
                      auto_compact: {
                        ...autoCompact,
                        message_threshold: Math.max(
                          6,
                          Number(event.target.value) || 20,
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
                  max={1000000}
                  step={2000}
                  disabled={!autoCompact.enabled}
                  value={autoCompact.char_threshold}
                  onChange={(event) =>
                    setDraft({
                      ...draft,
                      auto_compact: {
                        ...autoCompact,
                        char_threshold: Math.max(
                          4000,
                          Number(event.target.value) || 30000,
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
              <button
                className="secondary"
                type="button"
                disabled={saving || picking || syncingProjects}
                onClick={() => void syncProjects()}
              >
                {syncingProjects ? t.syncingProjects : t.syncProjects}
              </button>
              <button
                className="secondary"
                type="button"
                onClick={() => void browse()}
              >
                {t.addProject}
              </button>
            </div>
            {draft.workspaces.map((project) => (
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
                  <span className="project-link-pill" title={t.agyLinked}>
                    AGY
                  </span>
                )}
                {project.codex_project_id && (
                  <span className="project-link-pill" title={t.codexLinked}>
                    Codex
                  </span>
                )}
                <button
                  className="secondary"
                  type="button"
                  disabled={draft.default_workspace === project.path}
                  onClick={() =>
                    setDraft({ ...draft, default_workspace: project.path })
                  }
                >
                  {draft.default_workspace === project.path
                    ? t.defaultProject
                    : t.setDefault}
                </button>
                <button
                  className="secondary"
                  type="button"
                  disabled={draft.workspaces.length === 1}
                  onClick={() => setDraft(removeProject(draft, project.id))}
                >
                  {t.removeProject}
                </button>
              </div>
            ))}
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
            className="secondary"
            type="button"
            disabled={saving || picking || syncingProjects}
            onClick={close}
          >
            {t.cancel}
          </button>
          <button
            className="primary"
            disabled={saving || picking || syncingProjects}
          >
            {saving ? t.saving : t.save}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
