export const providerKinds = ["gemini", "codex", "claude"] as const;
export type Provider = (typeof providerKinds)[number];
export type Author = "user" | "system" | { agent: Provider };

export interface Attachment {
  id: string;
  name: string;
  path: string;
  mime_type: string;
  is_image: boolean;
}

export interface PendingAttachment extends Attachment {
  preview_url?: string | null;
}

export interface QuestionOption {
  label: string;
  detail?: string | null;
  recommended?: boolean;
}

export interface ChoiceQuestion {
  question: string;
  multi_select?: boolean;
  options: QuestionOption[];
}

export interface Message {
  attachments?: Attachment[];
  role?: string | null;
  delegated_by?: Provider | null;
  id: string;
  author: Author;
  content: string;
  thinking: string | null;
  questions?: ChoiceQuestion[];
  mentions: Provider[];
  latency_ms: number | null;
  created_at: string;
}

export interface Artifact {
  id: string;
  title: string;
  kind: string;
  content: string;
  created_by: Author;
  created_at: string;
}

export type TitleSource = "default" | "heuristic" | "ai" | "manual";

export interface Session {
  id: string;
  title: string;
  title_source?: TitleSource;
  workspace_path: string;
  messages: Message[];
  artifacts: Artifact[];
  provider_threads?: Partial<Record<Provider, string>>;
  summary?: string | null;
  compacted_message_count?: number;
  sidechat_messages?: Message[];
  sidechat_threads?: Partial<Record<Provider, string>>;
  created_at: string;
  updated_at: string;
}

export interface ChangedFile {
  path: string;
  abs_path: string;
  status: string;
  staged: boolean;
  additions: number;
  deletions: number;
}

export interface WorkspaceChanges {
  is_git_repo: boolean;
  branch: string | null;
  files: ChangedFile[];
  total_additions: number;
  total_deletions: number;
}

export interface ProviderConfig {
  binary: string;
  args: string[];
  model: string | null;
  reasoning_effort: string | null;
  service_tier?: string | null;
  timeout_secs: number;
  enabled: boolean;
  auto_approve: boolean;
}

export type ThemeMode = "system" | "dark" | "light";
export type LanguageMode = "system" | "zh" | "en";
export type PermissionMode = "sandbox" | "auto_review" | "full_access";

export interface ProjectWorkspace {
  id: string;
  name: string;
  path: string;
  agy_project_id?: string | null;
  codex_project_id?: string | null;
  extra_dirs?: string[];
}

export interface AutoCompactConfig {
  enabled: boolean;
  message_threshold: number;
  char_threshold: number;
}

export interface AppConfig {
  config_version?: number;
  proxy_url?: string | null;
  lead_provider?: Provider | null;
  theme: ThemeMode;
  language: LanguageMode;
  workspaces: ProjectWorkspace[];
  active_workspace_id: string | null;
  providers: Partial<Record<Provider, ProviderConfig>>;
  default_workspace: string;
  auto_compact?: AutoCompactConfig;
  prevent_sleep_while_running?: boolean;
  permission_mode?: PermissionMode | null;
  file_open_apps?: Record<string, string>;
}

export interface ProviderHealth {
  provider: Provider;
  binary: string;
  resolved_path: string | null;
  version: string | null;
  status: "ready" | "unavailable";
  note: string | null;
}

export interface UsageBucket {
  label: string;
  remaining_percent: number;
  reset_at?: string | null;
}

export interface UsageGroup {
  name?: string | null;
  buckets: UsageBucket[];
}

export interface UsageCredits {
  unlimited: boolean;
  balance?: number | null;
  label?: string | null;
}

export type ProviderUsageStatus = "ok" | "not_logged_in" | "unavailable" | "error";

export interface ProviderUsage {
  provider: Provider;
  status: ProviderUsageStatus;
  plan?: string | null;
  groups: UsageGroup[];
  credits?: UsageCredits | null;
  note?: string | null;
  checked_at: string;
}

export interface VoiceEvent {
  kind: "started" | "partial" | "final" | "level" | "stopped" | "error";
  text?: string;
  level: number;
}

export interface DiscoveredSkill {
  name: string;
  description: string;
  path: string;
  providers: Provider[];
  scope: "workspace" | "global" | "builtin" | string;
}

export interface OpenWithApp {
  name: string;
  path: string;
  is_default: boolean;
  is_system_default: boolean;
}

export interface FileOpenWithInfo {
  resolved_path: string;
  extension?: string | null;
  configured_app?: string | null;
  apps: OpenWithApp[];
  all_apps: OpenWithApp[];
}

export interface PreviewFileData {
  path: string;
  name: string;
  kind: "html" | "markdown";
  content: string;
  modified_ms: number;
  unchanged?: boolean;
}

export interface ImageDataUrl {
  path: string;
  name: string;
  data_url: string;
}

export interface CliPreset {
  binary: string;
  args: string[];
}

export interface Bootstrap {
  sessions: Session[];
  presets: Preset[];
  config: AppConfig;
  providers: ProviderHealth[];
  provider_models: Record<Provider, ProviderModelCatalog>;
  mcp_snippets: Record<"claude_code" | "codex_cli" | "gemini_cli", string>;
  gemini_cli_presets: CliPreset[];
}

export interface Step {
  id: string;
  provider: Provider;
  role: string;
}

export interface Stage {
  id: string;
  name: string;
  steps: Step[];
}

export interface Preset {
  id: string;
  name: string;
  description: string;
  stages: Stage[];
}

export interface StepResult {
  stage_id: string;
  step_id: string;
  provider: Provider;
  role: string;
  output: string;
  latency_ms: number;
}

export interface PipelineRun {
  id: string;
  preset_id: string;
  goal: string;
  steps: StepResult[];
  summary: string;
}

export interface LiveStreamSnapshot {
  provider: Provider;
  role?: string | null;
  thinking: string;
  text: string;
}

export interface PendingSteer {
  id: string;
  content: string;
  attachments?: Attachment[];
  created_at: string;
}

export type SteerResult =
  | { status: "queued"; id: string }
  | { status: "not_running" };

export type WorkflowEvent =
  | { type: "session_updated"; session_id: string; title: string }
  | { type: "message_added"; session_id: string; message: Message }
  | {
      type: "steer_queue_updated";
      session_id: string;
      pending: PendingSteer[];
    }
  | { type: "artifact_added"; session_id: string; artifact: Artifact }
  | {
      type: "agent_started";
      session_id: string;
      provider: Provider;
      role: string | null;
    }
  | {
      type: "agent_chunk";
      session_id: string;
      provider: Provider;
      chunk: string;
    }
  | {
      type: "agent_thinking";
      session_id: string;
      provider: Provider;
      chunk: string;
    }
  | {
      type: "agent_stream_reset";
      session_id: string;
      provider: Provider;
    }
  | {
      type: "agent_finished";
      session_id: string;
      provider: Provider;
      latency_ms: number;
    }
  | {
      type: "pipeline_started";
      run_id: string;
      preset_id: string;
      goal: string;
    }
  | {
      type: "stage_started";
      run_id: string;
      stage_id: string;
      stage_name: string;
    }
  | ({ type: "step_completed"; run_id: string } & StepResult)
  | { type: "pipeline_completed"; run_id: string; summary: string }
  | { type: "pipeline_failed"; run_id: string; error: string };

export type ModelOption = { id: string; label?: string | null; efforts: string[] };
export type ProviderModelCatalog = {
  models: ModelOption[];
  default_efforts: string[];
};

export interface RagSessionMatch {
  session_id: string;
  relevance: "high" | "medium" | "low" | string;
  reason: string;
  matched_excerpt?: string | null;
  message_id?: string | null;
}

export interface SessionRagSearchResult {
  answer: string;
  matches: RagSessionMatch[];
  provider: Provider;
  scanned_sessions: number;
  latency_ms: number;
}
