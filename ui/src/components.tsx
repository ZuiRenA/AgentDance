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
  FileCode2,
  FileText,
  GitBranch,
  Play,
  Sparkles,
  Workflow,
  X,
} from "lucide-react";
import { CodeBlock, CopyButton, Markdown } from "./Markdown";
import { names, ProviderMark } from "./ProviderMark";
import { defaultProvider } from "./providerDefaults";
import { providerKinds } from "./types";
import type {
  AppConfig,
  Artifact,
  CliPreset,
  Preset,
  Provider,
  ProviderConfig,
  ProviderHealth,
  StepResult,
  Bootstrap,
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

export function Inspector({
  artifacts,
  bootstrap,
  close,
}: {
  artifacts: Artifact[];
  bootstrap: Bootstrap | null;
  close: () => void;
}) {
  const t = useTranslations();
  const [tab, setTab] = useState<"artifacts" | "mcp">("artifacts");
  const [selected, setSelected] = useState("");
  const artifact =
    artifacts.find((item) => item.id === selected) ?? artifacts.at(-1);
  return (
    <aside className="inspector" aria-label={t.inspector}>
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
      <div className="inspector-tabs">
        <button
          aria-pressed={tab === "artifacts"}
          onClick={() => setTab("artifacts")}
        >
          {t.artifacts} <span>{artifacts.length}</span>
        </button>
        <button aria-pressed={tab === "mcp"} onClick={() => setTab("mcp")}>
          {t.mcp}
        </button>
      </div>
      <div className="inspector-body">
        {tab === "artifacts" ? (
          artifact ? (
            <>
              <div className="artifact-list">
                {artifacts.map((item) => {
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
  const [draft, setDraft] = useState(config);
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
