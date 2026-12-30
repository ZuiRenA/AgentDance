use agentdance_core::{
    config::{AppConfig, CliPreset, McpSnippets},
    models::{
        Attachment, LiveStreamSnapshot, ProviderHealth, ProviderKind, ProviderUsage, Session,
        SessionRagSearchResult, SteerResult,
    },
    pipeline::{PipelineDefinition, PipelineRun},
    presets::built_in_presets,
    AgentEngine,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tauri::State;

type Engine<'a> = State<'a, Arc<AgentEngine>>;
type CommandResult<T> = Result<T, String>;

#[derive(Serialize)]
pub(crate) struct BootstrapState {
    sessions: Vec<Session>,
    presets: Vec<PipelineDefinition>,
    config: AppConfig,
    providers: Vec<ProviderHealth>,
    provider_models: HashMap<ProviderKind, agentdance_core::discovery::ProviderModelCatalog>,
    mcp_snippets: McpSnippets,
    gemini_cli_presets: [CliPreset; 2],
}

fn error_text(error: impl std::fmt::Display) -> String {
    format!("{error:#}")
}

#[tauri::command]
pub(crate) async fn get_bootstrap_state(engine: Engine<'_>) -> CommandResult<BootstrapState> {
    let _ = engine.sync_external_projects(false);
    let config = engine.config();
    let provider_models = agentdance_core::discovery::discover_provider_models(&config);
    Ok(BootstrapState {
        sessions: engine.list_sessions().map_err(error_text)?,
        presets: built_in_presets(),
        provider_models,
        config: engine.config(),
        providers: engine.registry().check_health().await,
        mcp_snippets: AppConfig::mcp_snippets("agentdance"),
        gemini_cli_presets: AppConfig::gemini_cli_presets(),
    })
}

#[tauri::command]
pub(crate) async fn check_providers(engine: Engine<'_>) -> CommandResult<Vec<ProviderHealth>> {
    Ok(engine.registry().check_health().await)
}

#[tauri::command]
pub(crate) async fn check_usage(
    engine: Engine<'_>,
    provider: Option<ProviderKind>,
) -> CommandResult<Vec<ProviderUsage>> {
    if let Some(provider) = provider {
        return Ok(vec![engine.registry().check_provider_usage(provider).await]);
    }
    Ok(engine.registry().check_usage().await)
}

#[tauri::command]
pub(crate) fn start_voice_input(
    app: tauri::AppHandle,
    locale: Option<String>,
) -> CommandResult<()> {
    crate::voice::start_voice_input(app, locale)
}

#[tauri::command]
pub(crate) fn stop_voice_input() -> CommandResult<()> {
    crate::voice::stop_voice_input();
    Ok(())
}

#[tauri::command]
pub(crate) fn cancel_voice_input() -> CommandResult<()> {
    crate::voice::cancel_voice_input();
    Ok(())
}

#[tauri::command]
pub(crate) fn create_session(
    engine: Engine<'_>,
    title: String,
    workspace_path: Option<PathBuf>,
) -> CommandResult<Session> {
    let workspace_path = workspace_path
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_default();
    engine
        .create_session(title, workspace_path)
        .map_err(error_text)
}

#[tauri::command]
pub(crate) fn get_session(engine: Engine<'_>, session_id: String) -> CommandResult<Session> {
    engine.get_session(&session_id).map_err(error_text)
}

#[tauri::command]
pub(crate) fn delete_session(engine: Engine<'_>, session_id: String) -> CommandResult<()> {
    engine.delete_session(&session_id).map_err(error_text)
}

#[tauri::command]
pub(crate) fn update_session_workspace(
    engine: Engine<'_>,
    session_id: String,
    workspace_path: PathBuf,
) -> CommandResult<Session> {
    engine
        .update_session_workspace(&session_id, workspace_path)
        .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn post_board_message(
    engine: Engine<'_>,
    session_id: String,
    content: String,
    attachments: Option<Vec<Attachment>>,
) -> CommandResult<Session> {
    engine
        .post_message_with_attachments(&session_id, content, attachments.unwrap_or_default())
        .await
        .map_err(error_text)?;
    let session = engine.get_session(&session_id).map_err(error_text)?;
    engine.inner().maybe_spawn_auto_compact(session_id.clone());
    engine.inner().maybe_spawn_auto_title(session_id);
    Ok(session)
}

#[tauri::command]
pub(crate) async fn save_attachment(
    engine: Engine<'_>,
    session_id: String,
    name: String,
    data_base64: String,
    mime_type: String,
) -> CommandResult<Attachment> {
    let engine = Arc::clone(engine.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = STANDARD.decode(data_base64).map_err(error_text)?;
        engine
            .save_attachment(&session_id, &name, &bytes, &mime_type)
            .map_err(error_text)
    })
    .await
    .map_err(error_text)?
}

#[derive(Serialize)]
pub(crate) struct PickedAttachment {
    #[serde(flatten)]
    file: Attachment,
    preview_url: Option<String>,
}

#[tauri::command]
pub(crate) async fn pick_attachment_files(
    title: Option<String>,
) -> CommandResult<Vec<PickedAttachment>> {
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(title) = title {
        dialog = dialog.set_title(title);
    }
    let files = dialog.pick_files().await.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Read;
        files
            .into_iter()
            .map(|handle| {
                let path = handle.path().canonicalize().map_err(error_text)?;
                let file = Attachment::from_path(
                    uuid::Uuid::new_v4().to_string(),
                    handle.file_name(),
                    path,
                    "",
                );
                let preview_url = if file.is_image {
                    const PREVIEW_LIMIT: u64 = 2 * 1024 * 1024;
                    std::fs::File::open(&file.path).ok().and_then(|source| {
                        let mut bytes = Vec::new();
                        source
                            .take(PREVIEW_LIMIT + 1)
                            .read_to_end(&mut bytes)
                            .ok()?;
                        (bytes.len() as u64 <= PREVIEW_LIMIT).then(|| {
                            format!("data:{};base64,{}", file.mime_type, STANDARD.encode(bytes))
                        })
                    })
                } else {
                    None
                };
                Ok(PickedAttachment { file, preview_url })
            })
            .collect()
    })
    .await
    .map_err(error_text)?
}

#[tauri::command]
pub(crate) async fn run_pipeline(
    engine: Engine<'_>,
    preset_id: String,
    goal: String,
    session_id: String,
    cwd: PathBuf,
) -> CommandResult<PipelineRun> {
    let run = engine
        .run_pipeline(&preset_id, &goal, cwd, Some(&session_id))
        .await
        .map_err(error_text)?;
    engine.inner().maybe_spawn_auto_title(session_id);
    Ok(run)
}

#[tauri::command]
pub(crate) async fn regenerate_session_title(
    engine: Engine<'_>,
    session_id: String,
) -> CommandResult<Session> {
    engine
        .regenerate_session_title(&session_id)
        .await
        .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn run_board_workflow(
    engine: Engine<'_>,
    session_id: String,
    preset_id: String,
    content: String,
    attachments: Option<Vec<Attachment>>,
) -> CommandResult<Session> {
    engine
        .run_board_workflow(
            &session_id,
            &preset_id,
            content,
            attachments.unwrap_or_default(),
        )
        .await
        .map_err(error_text)?;
    let session = engine.get_session(&session_id).map_err(error_text)?;
    engine.inner().maybe_spawn_auto_compact(session_id.clone());
    engine.inner().maybe_spawn_auto_title(session_id);
    Ok(session)
}

#[tauri::command]
pub(crate) fn update_config(engine: Engine<'_>, config: AppConfig) -> CommandResult<AppConfig> {
    engine.update_config(config).map_err(error_text)
}

#[tauri::command]
pub(crate) async fn pick_workspace_directory(
    initial_dir: Option<PathBuf>,
    title: Option<String>,
) -> CommandResult<Option<PathBuf>> {
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(directory) = initial_dir.filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    if let Some(title) = title {
        dialog = dialog.set_title(title);
    }
    Ok(dialog
        .pick_folder()
        .await
        .map(|handle| handle.path().to_path_buf()))
}

#[tauri::command]
pub(crate) fn sync_external_projects(
    engine: Engine<'_>,
    import_new: bool,
) -> CommandResult<AppConfig> {
    engine
        .sync_external_projects(import_new)
        .map_err(error_text)
}

fn decode_percent_utf8(raw: &str) -> Result<String, String> {
    let mut decoded = Vec::new();
    let bytes = raw.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes
                .get(index + 1..index + 3)
                .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .ok_or("Invalid percent encoding in file link")?;
            decoded.push(hex);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    let path = String::from_utf8(decoded).map_err(|_| "File path is not valid UTF-8")?;
    if path.contains('\0') {
        return Err("Invalid file path".into());
    }
    Ok(path)
}

fn strip_line_suffix(raw: &str) -> &str {
    let without_hash = raw.split('#').next().unwrap_or(raw);
    if let Some((base, tail)) = without_hash.rsplit_once(':') {
        let valid_line_spec = !tail.is_empty()
            && tail.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
        if valid_line_spec && !base.is_empty() {
            return base;
        }
    }
    without_hash
}

fn resolve_local_path(target: &str, workspace_path: Option<&PathBuf>) -> Result<PathBuf, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Empty file path".into());
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix("file://") {
        let raw = strip_line_suffix(rest);
        let raw = raw.strip_prefix("localhost").unwrap_or(raw);
        if !raw.starts_with('/') {
            return Err("File link must contain a local absolute path".into());
        }
        PathBuf::from(decode_percent_utf8(raw)?)
    } else {
        let cleaned = strip_line_suffix(trimmed);
        if cleaned.contains('\0') {
            return Err("Invalid file path".into());
        }
        if let Some(rel) = cleaned.strip_prefix("~/") {
            let home = std::env::var_os("HOME").ok_or("HOME directory is unavailable")?;
            PathBuf::from(home).join(rel)
        } else if cleaned.starts_with('/') {
            PathBuf::from(cleaned)
        } else if let Some(ws) = workspace_path {
            ws.join(cleaned)
        } else {
            return Err("Relative path requires an active workspace".into());
        }
    };
    if candidate.exists() {
        return Ok(candidate);
    }
    if let Some(ws) = workspace_path {
        if !trimmed.starts_with("file://") && !trimmed.starts_with('/') && !trimmed.starts_with("~/")
        {
            let needle = strip_line_suffix(trimmed).trim_start_matches("./");
            if !needle.is_empty() {
                if let Ok(output) = std::process::Command::new("git")
                    .arg("-C")
                    .arg(ws)
                    .args(["ls-files"])
                    .output()
                {
                    if output.status.success() {
                        let suffix = format!("/{needle}");
                        for rel in String::from_utf8_lossy(&output.stdout).lines() {
                            if rel == needle || rel.ends_with(&suffix) {
                                let matched = ws.join(rel);
                                if matched.exists() {
                                    return Ok(matched);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Err(format!(
        "File or directory not found: {}",
        candidate.display()
    ))
}

#[tauri::command]
pub(crate) async fn reveal_in_folder(
    target: String,
    workspace_path: Option<PathBuf>,
) -> CommandResult<()> {
    let path = resolve_local_path(&target, workspace_path.as_ref())?;
    let output = tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        if path.is_dir() {
            cmd.arg(&path);
        } else {
            cmd.arg("-R").arg(&path);
        }
        cmd.output()
    })
    .await
    .map_err(error_text)?
    .map_err(error_text)?;
    if !output.status.success() {
        return Err(format!(
            "Unable to reveal path in folder: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn list_open_with_apps(
    engine: Engine<'_>,
    target: String,
    workspace_path: Option<PathBuf>,
) -> CommandResult<crate::open_with::FileOpenWithInfo> {
    let path = resolve_local_path(&target, workspace_path.as_ref())?;
    let file_open_apps = engine.config().file_open_apps;
    tauri::async_runtime::spawn_blocking(move || {
        crate::open_with::list_apps_for_file(&path, &file_open_apps)
    })
    .await
    .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn open_file_with_app(
    engine: Engine<'_>,
    target: String,
    workspace_path: Option<PathBuf>,
    app_path: Option<String>,
    set_as_default: bool,
) -> CommandResult<AppConfig> {
    let path = resolve_local_path(&target, workspace_path.as_ref())?;
    let mut config = engine.config();
    if set_as_default {
        let key = crate::open_with::file_extension_key(&path);
        match app_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(app) => {
                config.file_open_apps.insert(key, app.to_owned());
            }
            None => {
                config.file_open_apps.remove(&key);
            }
        }
        config = engine.update_config(config).map_err(error_text)?;
    }
    let effective_app = app_path.or_else(|| {
        crate::open_with::configured_app_for_path(&config.file_open_apps, &path).map(str::to_owned)
    });
    tauri::async_runtime::spawn_blocking(move || {
        crate::open_with::open_path_with_app(&path, effective_app.as_deref())
    })
    .await
    .map_err(error_text)??;
    Ok(config)
}

#[tauri::command]
pub(crate) async fn pick_open_with_app(title: Option<String>) -> CommandResult<Option<PathBuf>> {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            crate::open_with::pick_app_dialog(title.as_deref())
        })
        .await
        .map_err(error_text)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut dialog = rfd::AsyncFileDialog::new();
        if let Some(title) = title {
            dialog = dialog.set_title(title);
        }
        Ok(dialog
            .pick_file()
            .await
            .map(|handle| handle.path().to_path_buf()))
    }
}

#[tauri::command]
pub(crate) async fn open_external_link(
    engine: Engine<'_>,
    target: String,
) -> CommandResult<()> {
    let (destination, preferred_app) = if let Some(path) = target.strip_prefix("file://") {
        let raw = strip_line_suffix(path);
        let raw = raw.strip_prefix("localhost").unwrap_or(raw);
        if !raw.starts_with('/') {
            return Err("File link must contain a local absolute path".into());
        }
        let path = decode_percent_utf8(raw)?;
        let local = std::path::Path::new(&path);
        if !local.exists() {
            return Err(format!("File or directory not found: {path}"));
        }
        let app = crate::open_with::configured_app_for_path(&engine.config().file_open_apps, local)
            .map(str::to_owned);
        (path, app)
    } else if let Some(thread_id) = target.strip_prefix("codex://threads/") {
        let id = uuid::Uuid::parse_str(thread_id).map_err(|_| "Invalid Codex thread ID")?;
        (format!("codex://threads/{id}"), None)
    } else if target.starts_with("https://") || target.starts_with("http://") {
        (target, None)
    } else {
        return Err("Unsupported link scheme".into());
    };
    let output = tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        if let Some(app) = preferred_app {
            cmd.arg("-a").arg(app);
        }
        cmd.arg(destination).output()
    })
    .await
    .map_err(error_text)?
    .map_err(error_text)?;
    if !output.status.success() {
        return Err(format!(
            "Unable to open link: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn refresh_provider_models(
    engine: Engine<'_>,
) -> CommandResult<HashMap<ProviderKind, agentdance_core::discovery::ProviderModelCatalog>> {
    let config = engine.config();
    Ok(agentdance_core::discovery::refresh_provider_models(&config).await)
}

#[tauri::command]
pub(crate) fn rename_session(
    engine: Engine<'_>,
    session_id: String,
    title: String,
) -> CommandResult<Session> {
    engine
        .rename_session(&session_id, title)
        .map_err(error_text)
}

#[tauri::command]
pub(crate) fn cancel_session_run(engine: Engine<'_>, session_id: String) -> CommandResult<bool> {
    Ok(engine.cancel_session(&session_id))
}

#[tauri::command]
pub(crate) async fn post_sidechat_message(
    engine: Engine<'_>,
    session_id: String,
    content: String,
    provider: Option<ProviderKind>,
    include_main_context: Option<bool>,
) -> CommandResult<Session> {
    engine
        .post_sidechat_message(
            &session_id,
            &content,
            provider,
            include_main_context.unwrap_or(true),
        )
        .await
        .map_err(error_text)
}

#[tauri::command]
pub(crate) fn cancel_sidechat_run(engine: Engine<'_>, session_id: String) -> CommandResult<bool> {
    Ok(engine.cancel_sidechat(&session_id))
}

#[tauri::command]
pub(crate) fn clear_sidechat(engine: Engine<'_>, session_id: String) -> CommandResult<Session> {
    engine.clear_sidechat(&session_id).map_err(error_text)
}

#[tauri::command]
pub(crate) async fn summarize_sidechat_watch(
    engine: Engine<'_>,
    session_id: String,
    provider: Option<ProviderKind>,
    live_streams: Option<Vec<LiveStreamSnapshot>>,
) -> CommandResult<Option<Session>> {
    engine
        .summarize_main_activity(&session_id, provider, live_streams.unwrap_or_default())
        .await
        .map_err(error_text)
}

#[tauri::command]
pub(crate) fn cancel_sidechat_watch(engine: Engine<'_>, session_id: String) -> CommandResult<bool> {
    Ok(engine.cancel_sidechat_watch(&session_id))
}

#[tauri::command]
pub(crate) async fn search_sessions_rag(
    engine: Engine<'_>,
    query: String,
    workspace_path: Option<String>,
    provider: Option<ProviderKind>,
) -> CommandResult<SessionRagSearchResult> {
    engine
        .search_sessions_rag(&query, workspace_path.map(PathBuf::from), provider)
        .await
        .map_err(error_text)
}

#[tauri::command]
pub(crate) fn cancel_session_rag_search(engine: Engine<'_>) -> CommandResult<bool> {
    Ok(engine.cancel_session_rag_search())
}

#[tauri::command]
pub(crate) fn steer_session_message(
    engine: Engine<'_>,
    session_id: String,
    content: String,
    attachments: Option<Vec<Attachment>>,
    interrupt_now: bool,
) -> CommandResult<SteerResult> {
    engine
        .steer_session(
            &session_id,
            content,
            attachments.unwrap_or_default(),
            interrupt_now,
        )
        .map_err(error_text)
}

#[tauri::command]
pub(crate) fn promote_pending_steers(
    engine: Engine<'_>,
    session_id: String,
    steer_id: Option<String>,
) -> CommandResult<bool> {
    Ok(engine.promote_pending_steers(&session_id, steer_id.as_deref()))
}

#[tauri::command]
pub(crate) fn remove_pending_steer(
    engine: Engine<'_>,
    session_id: String,
    steer_id: String,
) -> CommandResult<bool> {
    Ok(engine.remove_pending_steer(&session_id, &steer_id))
}

#[tauri::command]
pub(crate) async fn write_clipboard_text(text: String) -> CommandResult<()> {
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<()> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new("/usr/bin/pbcopy")
            .env("LANG", "en_US.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(error_text)?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes()).map_err(error_text)?;
        }
        let output = child.wait_with_output().map_err(error_text)?;
        if !output.status.success() {
            return Err(format!(
                "pbcopy failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    })
    .await
    .map_err(error_text)?
}

#[tauri::command]
pub(crate) async fn read_clipboard_text() -> CommandResult<String> {
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<String> {
        let output = std::process::Command::new("/usr/bin/pbpaste")
            .env("LANG", "en_US.UTF-8")
            .output()
            .map_err(error_text)?;
        if !output.status.success() {
            return Err(format!(
                "pbpaste failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })
    .await
    .map_err(error_text)?
}

#[tauri::command]
pub(crate) async fn compact_session(
    engine: Engine<'_>,
    session_id: String,
) -> CommandResult<Session> {
    engine
        .compact_session(&session_id)
        .await
        .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn get_workspace_changes(
    workspace_path: PathBuf,
) -> CommandResult<agentdance_core::git::WorkspaceChanges> {
    tauri::async_runtime::spawn_blocking(move || {
        agentdance_core::git::inspect_workspace_changes(&workspace_path)
    })
    .await
    .map_err(error_text)?
    .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn list_workspace_files(workspace_path: PathBuf) -> CommandResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        agentdance_core::git::list_workspace_files(&workspace_path)
    })
    .await
    .map_err(error_text)?
    .map_err(error_text)
}

#[derive(Serialize)]
pub(crate) struct PreviewFileData {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub content: String,
    pub modified_ms: u64,
    pub unchanged: bool,
}

#[tauri::command]
pub(crate) async fn read_preview_file(
    target: String,
    workspace_path: Option<PathBuf>,
    known_modified_ms: Option<u64>,
) -> CommandResult<PreviewFileData> {
    let path = resolve_local_path(&target, workspace_path.as_ref())?;
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<PreviewFileData> {
        if !path.is_file() {
            return Err(format!("Not a file: {}", path.display()));
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let kind = match ext.as_str() {
            "html" | "htm" | "svg" => "html",
            "md" | "markdown" | "mdx" => "markdown",
            _ => {
                return Err(format!(
                    "Preview supports HTML and Markdown files (.html, .htm, .md), got .{ext}"
                ))
            }
        };
        let meta = std::fs::metadata(&path).map_err(error_text)?;
        const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024;
        if meta.len() > MAX_PREVIEW_BYTES {
            return Err(format!(
                "File too large to preview ({} bytes)",
                meta.len()
            ));
        }
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("preview")
            .to_owned();
        if known_modified_ms.is_some_and(|known| known == modified_ms && modified_ms > 0) {
            return Ok(PreviewFileData {
                path: path.to_string_lossy().into_owned(),
                name,
                kind: kind.to_owned(),
                content: String::new(),
                modified_ms,
                unchanged: true,
            });
        }
        let content = std::fs::read_to_string(&path).map_err(error_text)?;
        Ok(PreviewFileData {
            path: path.to_string_lossy().into_owned(),
            name,
            kind: kind.to_owned(),
            content,
            modified_ms,
            unchanged: false,
        })
    })
    .await
    .map_err(error_text)?
}

#[derive(Serialize)]
pub(crate) struct ImageDataUrl {
    pub path: String,
    pub name: String,
    pub data_url: String,
}

#[tauri::command]
pub(crate) async fn read_image_data_url(
    target: String,
    workspace_path: Option<PathBuf>,
) -> CommandResult<ImageDataUrl> {
    let path = resolve_local_path(&target, workspace_path.as_ref())?;
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<ImageDataUrl> {
        if !path.is_file() {
            return Err(format!("Image not found: {}", path.display()));
        }
        let meta = std::fs::metadata(&path).map_err(error_text)?;
        const MAX_IMAGE_BYTES: u64 = 12 * 1024 * 1024;
        if meta.len() == 0 || meta.len() > MAX_IMAGE_BYTES {
            return Err(format!(
                "Image size out of supported range ({} bytes)",
                meta.len()
            ));
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let bytes = std::fs::read(&path).map_err(error_text)?;
        let mime = match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            "avif" => "image/avif",
            "svg" => "image/svg+xml",
            "ico" => "image/x-icon",
            _ => {
                if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
                    "image/png"
                } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
                    "image/jpeg"
                } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
                    "image/gif"
                } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
                    "image/webp"
                } else {
                    return Err(format!("Unsupported image format: .{ext}"));
                }
            }
        };
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        let name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
            .to_owned();
        let data_url = format!("data:{mime};base64,{}", STANDARD.encode(&bytes));
        Ok(ImageDataUrl {
            path: canonical.to_string_lossy().into_owned(),
            name,
            data_url,
        })
    })
    .await
    .map_err(error_text)?
}

#[tauri::command]
pub(crate) async fn filter_existing_preview_files(
    targets: Vec<String>,
    workspace_path: Option<PathBuf>,
) -> CommandResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut seen = std::collections::HashSet::new();
        let mut existing = Vec::new();
        for target in targets {
            if let Ok(path) = resolve_local_path(&target, workspace_path.as_ref()) {
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                if !matches!(ext.as_str(), "html" | "htm" | "svg" | "md" | "markdown" | "mdx") {
                    continue;
                }
                let canonical = std::fs::canonicalize(&path).unwrap_or(path);
                let text = canonical.to_string_lossy().into_owned();
                if seen.insert(text.clone()) {
                    existing.push(text);
                }
            }
        }
        existing
    })
    .await
    .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn list_skills(
    workspace_path: PathBuf,
) -> CommandResult<Vec<agentdance_core::discovery::DiscoveredSkill>> {
    tauri::async_runtime::spawn_blocking(move || {
        agentdance_core::discovery::discover_skills(&workspace_path)
    })
    .await
    .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn get_file_diff(
    workspace_path: PathBuf,
    relative_path: String,
) -> CommandResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        agentdance_core::git::get_file_diff(&workspace_path, &relative_path)
    })
    .await
    .map_err(error_text)?
    .map_err(error_text)
}

#[tauri::command]
pub(crate) async fn open_provider_cli(
    engine: Engine<'_>,
    session_id: String,
    provider: ProviderKind,
) -> CommandResult<()> {
    let settings = engine.config();
    let session = engine.get_session(&session_id).map_err(error_text)?;
    let cwd = session.workspace_path;
    let persisted_thread = session.provider_threads.get(&provider).cloned();
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<()> {
        let script_path = agentdance_core::providers::live_cli::create_terminal_launch_script(
            &settings,
            &session_id,
            provider,
            &cwd,
            persisted_thread.as_deref(),
        )
        .map_err(error_text)?;
        #[cfg(target_os = "macos")]
        {
            let status = std::process::Command::new("open")
                .arg(&script_path)
                .status()
                .map_err(error_text)?;
            if !status.success() {
                return Err(format!("Failed to launch terminal (exit {status})"));
            }
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = script_path;
            Err("Opening live CLI in Terminal is currently supported on macOS.".into())
        }
    })
    .await
    .map_err(error_text)?
}

#[cfg(target_os = "macos")]
extern "C" {
    fn agentdance_macos_toggle_smart_maximize(ns_window_ptr: *mut std::ffi::c_void) -> bool;
}

#[tauri::command]
pub(crate) async fn toggle_smart_maximize(window: tauri::WebviewWindow) -> CommandResult<bool> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let win = window.clone();
        window
            .run_on_main_thread(move || {
                let result = win.ns_window().map_err(error_text).map(|ptr| unsafe {
                    agentdance_macos_toggle_smart_maximize(ptr)
                });
                let _ = tx.send(result);
            })
            .map_err(error_text)?;
        rx.await.map_err(error_text)?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let maximized = window.is_maximized().map_err(error_text)?;
        if maximized {
            window.unmaximize().map_err(error_text)?;
            Ok(false)
        } else {
            window.maximize().map_err(error_text)?;
            Ok(true)
        }
    }
}
