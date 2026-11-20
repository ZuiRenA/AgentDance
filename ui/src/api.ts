import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AppConfig,
  Provider,
  ProviderModelCatalog,
  Attachment,
  PendingAttachment,
  Bootstrap,
  PipelineRun,
  ProviderHealth,
  Session,
  WorkspaceChanges,
  WorkflowEvent,
} from "./types";

export const desktop = isTauri();

export const api = {
  openExternalLink: (target: string): Promise<void> =>
    invoke<void>("open_external_link", { target }),
  pickWorkspaceDirectory: (initialDir?: string, title?: string) =>
    invoke<string | null>("pick_workspace_directory", { initialDir, title }),
  syncExternalProjects: (importNew: boolean): Promise<AppConfig> =>
    invoke<AppConfig>("sync_external_projects", { importNew }),
  refreshProviderModels: () =>
    invoke<Record<Provider, ProviderModelCatalog>>("refresh_provider_models"),
  bootstrap: () => invoke<Bootstrap>("get_bootstrap_state"),
  checkProviders: () => invoke<ProviderHealth[]>("check_providers"),
  createSession: (title: string, workspacePath: string) =>
    invoke<Session>("create_session", { title, workspacePath }),
  getSession: (sessionId: string) =>
    invoke<Session>("get_session", { sessionId }),
  renameSession: (sessionId: string, title: string) =>
    invoke<Session>("rename_session", { sessionId, title }),
  deleteSession: (sessionId: string) =>
    invoke<void>("delete_session", { sessionId }),
  updateWorkspace: (sessionId: string, workspacePath: string) =>
    invoke<Session>("update_session_workspace", { sessionId, workspacePath }),
  cancelSessionRun: (sessionId: string): Promise<boolean> =>
    invoke("cancel_session_run", { sessionId }),
  compactSession: (sessionId: string): Promise<Session> =>
    invoke<Session>("compact_session", { sessionId }),
  getWorkspaceChanges: (workspacePath: string): Promise<WorkspaceChanges> =>
    invoke<WorkspaceChanges>("get_workspace_changes", { workspacePath }),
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
  updateConfig: (config: AppConfig) =>
    invoke<AppConfig>("update_config", { config }),
  onEvent: (onEvent: (event: WorkflowEvent) => void) =>
    listen<WorkflowEvent>("agentdance://event", ({ payload }) =>
      onEvent(payload),
    ),
};
