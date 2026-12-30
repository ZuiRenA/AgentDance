import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AppConfig,
  Provider,
  ProviderModelCatalog,
  Attachment,
  PendingAttachment,
  Bootstrap,
  DiscoveredSkill,
  FileOpenWithInfo,
  ImageDataUrl,
  LiveStreamSnapshot,
  PipelineRun,
  PreviewFileData,
  ProviderHealth,
  ProviderUsage,
  Session,
  SessionRagSearchResult,
  SteerResult,
  VoiceEvent,
  WorkspaceChanges,
  WorkflowEvent,
} from "./types";

export const desktop = isTauri();

export const api = {
  openExternalLink: (target: string): Promise<void> =>
    invoke<void>("open_external_link", { target }),
  revealInFolder: (target: string, workspacePath?: string): Promise<void> =>
    invoke<void>("reveal_in_folder", { target, workspacePath }),
  listOpenWithApps: (
    target: string,
    workspacePath?: string,
  ): Promise<FileOpenWithInfo> =>
    invoke<FileOpenWithInfo>("list_open_with_apps", { target, workspacePath }),
  openFileWithApp: (
    target: string,
    workspacePath: string | undefined,
    appPath: string | null,
    setAsDefault: boolean,
  ): Promise<AppConfig> =>
    invoke<AppConfig>("open_file_with_app", {
      target,
      workspacePath,
      appPath,
      setAsDefault,
    }),
  pickOpenWithApp: (title?: string): Promise<string | null> =>
    invoke<string | null>("pick_open_with_app", { title }),
  openProviderCli: (sessionId: string, provider: Provider): Promise<void> =>
    invoke<void>("open_provider_cli", { sessionId, provider }),
  pickWorkspaceDirectory: (initialDir?: string, title?: string) =>
    invoke<string | null>("pick_workspace_directory", { initialDir, title }),
  syncExternalProjects: (importNew: boolean): Promise<AppConfig> =>
    invoke<AppConfig>("sync_external_projects", { importNew }),
  refreshProviderModels: () =>
    invoke<Record<Provider, ProviderModelCatalog>>("refresh_provider_models"),
  bootstrap: () => invoke<Bootstrap>("get_bootstrap_state"),
  checkProviders: () => invoke<ProviderHealth[]>("check_providers"),
  checkUsage: (provider?: Provider) =>
    invoke<ProviderUsage[]>("check_usage", provider ? { provider } : {}),
  createSession: (title: string, workspacePath: string | null) =>
    invoke<Session>("create_session", { title, workspacePath }),
  getSession: (sessionId: string) =>
    invoke<Session>("get_session", { sessionId }),
  renameSession: (sessionId: string, title: string) =>
    invoke<Session>("rename_session", { sessionId, title }),
  regenerateSessionTitle: (sessionId: string) =>
    invoke<Session>("regenerate_session_title", { sessionId }),
  deleteSession: (sessionId: string) =>
    invoke<void>("delete_session", { sessionId }),
  updateWorkspace: (sessionId: string, workspacePath: string) =>
    invoke<Session>("update_session_workspace", { sessionId, workspacePath }),
  cancelSessionRun: (sessionId: string): Promise<boolean> =>
    invoke("cancel_session_run", { sessionId }),
  postSidechatMessage: (
    sessionId: string,
    content: string,
    provider?: Provider | null,
    includeMainContext = true,
  ) =>
    invoke<Session>("post_sidechat_message", {
      sessionId,
      content,
      provider: provider ?? null,
      includeMainContext,
    }),
  cancelSidechatRun: (sessionId: string): Promise<boolean> =>
    invoke("cancel_sidechat_run", { sessionId }),
  clearSidechat: (sessionId: string) =>
    invoke<Session>("clear_sidechat", { sessionId }),
  summarizeSidechatWatch: (
    sessionId: string,
    provider?: Provider | null,
    liveStreams: LiveStreamSnapshot[] = [],
  ) =>
    invoke<Session | null>("summarize_sidechat_watch", {
      sessionId,
      provider: provider ?? null,
      liveStreams,
    }),
  cancelSidechatWatch: (sessionId: string): Promise<boolean> =>
    invoke("cancel_sidechat_watch", { sessionId }),
  steerSessionMessage: (
    sessionId: string,
    content: string,
    attachments: Attachment[],
    interruptNow: boolean,
  ): Promise<SteerResult> =>
    invoke<SteerResult>("steer_session_message", {
      sessionId,
      content,
      attachments,
      interruptNow,
    }),
  promotePendingSteers: (sessionId: string, steerId?: string): Promise<boolean> =>
    invoke<boolean>("promote_pending_steers", { sessionId, steerId }),
  removePendingSteer: (sessionId: string, steerId: string): Promise<boolean> =>
    invoke<boolean>("remove_pending_steer", { sessionId, steerId }),
  writeClipboardText: (text: string): Promise<void> =>
    invoke<void>("write_clipboard_text", { text }),
  readClipboardText: (): Promise<string> =>
    invoke<string>("read_clipboard_text"),
  compactSession: (sessionId: string): Promise<Session> =>
    invoke<Session>("compact_session", { sessionId }),
  searchSessionsRag: (
    query: string,
    workspacePath: string | null,
    provider: Provider | null,
  ): Promise<SessionRagSearchResult> =>
    invoke<SessionRagSearchResult>("search_sessions_rag", {
      query,
      workspacePath,
      provider,
    }),
  cancelSessionRagSearch: (): Promise<boolean> =>
    invoke<boolean>("cancel_session_rag_search"),
  getWorkspaceChanges: (workspacePath: string): Promise<WorkspaceChanges> =>
    invoke<WorkspaceChanges>("get_workspace_changes", { workspacePath }),
  listWorkspaceFiles: (workspacePath: string): Promise<string[]> =>
    invoke<string[]>("list_workspace_files", { workspacePath }),
  readPreviewFile: (
    target: string,
    workspacePath?: string,
    knownModifiedMs?: number,
  ): Promise<PreviewFileData> =>
    invoke<PreviewFileData>("read_preview_file", {
      target,
      workspacePath,
      knownModifiedMs,
    }),
  readImageDataUrl: (
    target: string,
    workspacePath?: string,
  ): Promise<ImageDataUrl> =>
    invoke<ImageDataUrl>("read_image_data_url", { target, workspacePath }),
  filterExistingPreviewFiles: (
    targets: string[],
    workspacePath?: string,
  ): Promise<string[]> =>
    invoke<string[]>("filter_existing_preview_files", {
      targets,
      workspacePath,
    }),
  listSkills: (workspacePath: string): Promise<DiscoveredSkill[]> =>
    invoke<DiscoveredSkill[]>("list_skills", { workspacePath }),
  getFileDiff: (workspacePath: string, relativePath: string): Promise<string> =>
    invoke<string>("get_file_diff", { workspacePath, relativePath }),
  postBoardMessage: (
    sessionId: string,
    content: string,
    attachments: Attachment[],
  ) =>
    invoke<Session>("post_board_message", { sessionId, content, attachments }),
  saveAttachment: (
    sessionId: string,
    name: string,
    dataBase64: string,
    mimeType: string,
  ) =>
    invoke<Attachment>("save_attachment", {
      sessionId,
      name,
      dataBase64,
      mimeType,
    }),
  pickAttachmentFiles: (title?: string) =>
    invoke<PendingAttachment[]>("pick_attachment_files", { title }),
  runPipeline: (
    presetId: string,
    goal: string,
    sessionId: string,
    cwd: string,
  ) =>
    invoke<PipelineRun>("run_pipeline", {
      presetId,
      goal,
      sessionId,
      cwd,
    }),
  runBoardWorkflow: (
    sessionId: string,
    presetId: string,
    content: string,
    attachments: Attachment[],
  ) =>
    invoke<Session>("run_board_workflow", {
      sessionId,
      presetId,
      content,
      attachments,
    }),
  updateConfig: (config: AppConfig) =>
    invoke<AppConfig>("update_config", { config }),
  startVoiceInput: (locale?: string): Promise<void> =>
    invoke<void>("start_voice_input", { locale }),
  stopVoiceInput: (): Promise<void> => invoke<void>("stop_voice_input"),
  cancelVoiceInput: (): Promise<void> => invoke<void>("cancel_voice_input"),
  toggleSmartMaximize: (): Promise<boolean> =>
    invoke<boolean>("toggle_smart_maximize"),
  onVoiceEvent: (onEvent: (event: VoiceEvent) => void) =>
    listen<VoiceEvent>("agentdance://voice", ({ payload }) => onEvent(payload)),
  onEvent: (onEvent: (event: WorkflowEvent) => void) =>
    listen<WorkflowEvent>("agentdance://event", ({ payload }) =>
      onEvent(payload),
    ),
};
