use super::AgentRequest;
use crate::{
    config::{PermissionMode, ProviderConfig},
    discovery::normalized_path,
    models::{ChoiceQuestion, ProviderKind, QuestionOption},
};
use anyhow::{ensure, Context, Result};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    path::PathBuf,
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::watch,
    time::{sleep_until, Instant},
};

#[derive(Debug, Default)]
pub(super) struct StreamOutput {
    pub content: String,
    pub thinking: Option<String>,
    pub thread_id: Option<String>,
    pub questions: Vec<ChoiceQuestion>,
    errors: String,
    failed: bool,
    fatal_failed: bool,
    result_succeeded: bool,
    recovered_after_error: bool,
    fallback: String,
    result_diagnostic: String,
}

#[derive(Debug)]
pub(crate) struct CliFailure {
    pub(super) cause: anyhow::Error,
    pub content: String,
    pub thinking: Option<String>,
    pub thread_id: Option<String>,
    pub questions: Vec<ChoiceQuestion>,
}

impl std::fmt::Display for CliFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.cause)
    }
}

impl std::error::Error for CliFailure {}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    provider: ProviderKind,
    settings: &crate::config::AppConfig,
    req: &AgentRequest,
    session_id: &str,
    binary: PathBuf,
    chunk: impl Fn(String),
    on_thinking: impl Fn(String),
    mut cancel: Option<watch::Receiver<bool>>,
) -> Result<StreamOutput> {
    let config = &settings.providers[&provider];
    let proxy_env = crate::proxy::proxy_env_for_config(settings);
    let mut prompt = match &req.system_role {
        Some(role) => format!("Role: {role}\n\n{}", req.prompt),
        None => req.prompt.clone(),
    };
    let cwd = std::path::absolute(&req.cwd)?;
    let attachment_paths: Vec<_> = req
        .attachments
        .iter()
        .map(|file| cwd.join(&file.path))
        .collect();
    if !attachment_paths.is_empty() {
        prompt.push_str("\n\nAttached files:\n");
        for (file, path) in req.attachments.iter().zip(&attachment_paths) {
            let mime = if file.mime_type.is_empty() {
                "application/octet-stream"
            } else {
                &file.mime_type
            };
            writeln!(prompt, "- {:?} ({mime}): {}", file.name, path.display())?;
        }
    }
    let resume = req
        .thread_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && provider == ProviderKind::Codex)
        .filter(|_| config.args.iter().any(|arg| arg == "exec"));
    let via_stdin = resume.is_none() && !config.args.iter().any(|arg| arg.contains("{prompt}"));
    let mode = if resume.is_some() {
        StreamMode::Codex
    } else {
        stream_mode(config, &binary)
    };
    let mut command = Command::new(&binary);
    command
        .env("PATH", execution_path())
        .envs(proxy_env.clone());
    command
        .current_dir(&req.cwd)
        .kill_on_drop(true)
        .stdin(if via_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.args(match resume {
        Some(id) => codex_resume_args(
            config,
            settings.permission_mode,
            req,
            &attachment_paths,
            id,
            &prompt,
        ),
        None => {
            invocation_args(
                config,
                settings.permission_mode,
                req,
                &binary,
                &prompt,
                &cwd,
                &attachment_paths,
                &proxy_env,
            )
            .await
        }
    });
    let mut output = StreamOutput::default();
    let mut stderr_output = String::new();
    let (activity, mut activity_rx) = watch::channel(Instant::now());
    let (tool_active, mut tool_active_rx) = watch::channel(false);
    let (multi_step, mut multi_step_rx) = watch::channel(false);
    let signals = WatchdogSignals {
        tool_active: tool_active.clone(),
        multi_step: multi_step.clone(),
        activity: activity.clone(),
    };
    let execution = async {
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {provider} executable {}", binary.display()))?;
        let stdin = child.stdin.take();
        let stdout = ActivityReader(
            child.stdout.take().context("missing stdout pipe")?,
            activity.clone(),
        );
        let stderr = ActivityReader(
            child.stderr.take().context("missing stderr pipe")?,
            activity.clone(),
        );
        let write = async {
            if let Some(mut stdin) = stdin {
                if let Err(error) = stdin.write_all(prompt.as_bytes()).await {
                    if error.kind() != std::io::ErrorKind::BrokenPipe {
                        return Err(error);
                    }
                }
            }
            Ok(())
        };
        let (status, (), (), ()) = tokio::try_join!(
            child.wait(),
            read_stdout(
                stdout,
                mode,
                session_id,
                &chunk,
                &on_thinking,
                &signals,
                &mut output
            ),
            read_plain(stderr, &|_| {}, &mut stderr_output),
            write
        )?;
        let diagnostics = format!("{}{}", stderr_output, output.errors);
        ensure!(
            status.success(),
            "{provider} exited with {status}: {}",
            if diagnostics.trim().is_empty() {
                output.content.trim()
            } else {
                diagnostics.trim()
            }
        );
        if output.content.trim().is_empty() && !output.fallback.trim().is_empty() {
            output.content = output.fallback.clone();
            chunk(output.content.clone());
        }
        if output.content.trim().is_empty() && !output.questions.is_empty() {
            let fallback_q = output
                .questions
                .iter()
                .map(|q| q.question.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            if !fallback_q.is_empty() {
                output.content = fallback_q;
                chunk(output.content.clone());
            }
        }
        if output.failed
            && !output.fatal_failed
            && (!output.content.trim().is_empty() || !output.questions.is_empty())
            && (output.result_succeeded || output.recovered_after_error)
        {
            output.failed = false;
        }
        ensure!(
            !output.failed,
            "{provider} reported an error: {}",
            output.errors.trim()
        );
        ensure!(
            req.prompt == "/compact"
                || !output.content.trim().is_empty()
                || !output.questions.is_empty(),
            "{provider} completed its tool steps without producing a final text reply. {} {}",
            diagnostics.trim(),
            output.result_diagnostic
        );
        Ok(())
    };
    let watchdog = async {
        if config.timeout_secs == 0 {
            std::future::pending::<(u64, bool)>().await;
        }
        loop {
            let active_tool = *tool_active_rx.borrow_and_update();
            let in_multi_step = *multi_step_rx.borrow_and_update();
            let limit_secs = if active_tool {
                if config.timeout_secs >= 30 {
                    config.timeout_secs.saturating_mul(6).max(1_800)
                } else {
                    config.timeout_secs.saturating_mul(3)
                }
            } else if in_multi_step && config.timeout_secs >= 30 {
                // Large single-turn tool calls (e.g., generating a multi-thousand-line
                // HTML file via write_file) are buffered silently by stream-json until
                // the full argument payload finishes generating.
                config.timeout_secs.max(900)
            } else {
                config.timeout_secs
            };
            let deadline = *activity_rx.borrow_and_update() + Duration::from_secs(limit_secs);
            tokio::select! {
                biased;
                changed = activity_rx.changed() => {
                    if changed.is_err() { std::future::pending::<()>().await; }
                }
                changed = tool_active_rx.changed() => {
                    if changed.is_err() { std::future::pending::<()>().await; }
                }
                changed = multi_step_rx.changed() => {
                    if changed.is_err() { std::future::pending::<()>().await; }
                }
                () = sleep_until(deadline) => break (limit_secs, active_tool),
            }
        }
    };
    let cancelled = async {
        if let Some(receiver) = cancel.as_mut() {
            loop {
                if *receiver.borrow_and_update() {
                    return;
                }
                if receiver.changed().await.is_err() {
                    break;
                }
            }
        }
        std::future::pending::<()>().await;
    };
    let result = tokio::select! {
        biased;
        () = cancelled => Err(anyhow::anyhow!("{provider} cancelled")),
        result = execution => result,
        (limit_secs, active_tool) = watchdog => {
            if active_tool {
                Err(anyhow::anyhow!("{provider} timed out after {limit_secs} seconds while waiting on an active tool"))
            } else {
                Err(anyhow::anyhow!("{provider} timed out after {limit_secs} seconds of inactivity"))
            }
        }
    };
    output.content.truncate(output.content.trim_end().len());
    output.thinking = output.thinking.and_then(|mut text| {
        text.truncate(text.trim_end().len());
        (!text.is_empty()).then_some(text)
    });
    match result {
        Ok(()) => Ok(output),
        Err(cause) => Err(CliFailure {
            cause,
            content: output.content,
            thinking: output.thinking,
            thread_id: output.thread_id,
            questions: output.questions,
        }
        .into()),
    }
}

// Observe raw reads so even incomplete JSON lines and diagnostic bytes reset the timer.
struct ActivityReader<R>(R, watch::Sender<Instant>);

impl<R: AsyncRead + Unpin> AsyncRead for ActivityReader<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let result = std::pin::Pin::new(&mut self.0).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.1.send_replace(Instant::now());
        }
        result
    }
}

#[derive(Clone, Copy)]
enum StreamMode {
    Plain,
    Agy,
    Codex,
    Claude,
}

fn stream_mode(config: &ProviderConfig, binary: &std::path::Path) -> StreamMode {
    let name = binary.file_name().and_then(|name| name.to_str());
    if name == Some("codex")
        && config.args.iter().any(|arg| arg == "exec")
        && config.args.iter().any(|arg| arg == "--json")
    {
        return StreamMode::Codex;
    }
    if name == Some("agy")
        && (config
            .args
            .windows(2)
            .any(|args| args == ["--output-format", "stream-json"])
            || config
                .args
                .iter()
                .any(|arg| arg == "--output-format=stream-json"))
    {
        return StreamMode::Agy;
    }
    if config.args.iter().any(|arg| {
        arg == "--json"
            || arg.starts_with("--json=")
            || arg == "--output-format"
            || arg.starts_with("--output-format=")
    }) {
        return StreamMode::Plain;
    }
    match name {
        Some("agy") => StreamMode::Agy,
        Some("codex") if config.args.iter().any(|arg| arg == "exec") => StreamMode::Codex,
        Some("claude") => StreamMode::Claude,
        _ => StreamMode::Plain,
    }
}

async fn read_plain(
    mut reader: impl AsyncRead + Unpin,
    chunk: &impl Fn(String),
    output: &mut String,
) -> std::io::Result<()> {
    let mut buffer = [0; 1024];
    let mut pending = Vec::new();
    loop {
        let count = reader.read(&mut buffer).await?;
        pending.extend_from_slice(&buffer[..count]);
        loop {
            let length = match std::str::from_utf8(&pending) {
                Ok(_) => pending.len(),
                Err(error) if error.valid_up_to() > 0 => error.valid_up_to(),
                Err(error) if error.error_len().is_some() => error.error_len().unwrap(),
                Err(_) if count == 0 => pending.len(),
                Err(_) => 0,
            };
            if length == 0 {
                break;
            }
            let text = String::from_utf8_lossy(&pending[..length]).into_owned();
            chunk(text.clone());
            output.push_str(&text);
            pending.drain(..length);
        }
        if count == 0 {
            break;
        }
    }
    Ok(())
}

fn image_ext_from_bytes_or_mime(bytes: &[u8], mime: Option<&str>) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return "png";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "jpg";
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "gif";
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "webp";
    }
    if let Some(m) = mime {
        let lower = m.to_ascii_lowercase();
        if lower.contains("jpeg") || lower.contains("jpg") {
            return "jpg";
        }
        if lower.contains("webp") {
            return "webp";
        }
        if lower.contains("gif") {
            return "gif";
        }
        if lower.contains("svg") {
            return "svg";
        }
    }
    "png"
}

fn format_markdown_image_from_path(alt: &str, raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    let label = if alt.trim().is_empty() {
        std::path::Path::new(trimmed)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
    } else {
        alt.trim()
    };
    let clean_label = label.replace(['[', ']', '\n', '\r'], " ");
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("file://")
        || trimmed.starts_with("data:")
    {
        format!("![{clean_label}]({trimmed})")
    } else if trimmed.starts_with('/') {
        let encoded = trimmed.replace(' ', "%20");
        format!("![{clean_label}](file://{encoded})")
    } else {
        format!("![{clean_label}]({trimmed})")
    }
}

fn persist_generated_image_base64(
    session_id: &str,
    item_id: &str,
    b64: &str,
    mime: Option<&str>,
) -> Option<PathBuf> {
    use base64::Engine as _;
    let raw = b64
        .trim()
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,").map(|(_, data)| data))
        .unwrap_or_else(|| b64.trim());
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    let ext = image_ext_from_bytes_or_mime(&bytes, mime);
    let safe_session: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();
    let safe_item: String = item_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(36)
        .collect();
    let root = std::env::var_os("AGENTDANCE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".agentdance")))
        .unwrap_or_else(|| std::env::temp_dir().join("agentdance"));
    let dir = root.join("attachments").join(if safe_session.is_empty() {
        "generated"
    } else {
        safe_session.as_str()
    });
    std::fs::create_dir_all(&dir).ok()?;
    let filename = format!(
        "generated-{}-{}.{ext}",
        if safe_item.is_empty() {
            "img".to_owned()
        } else {
            safe_item
        },
        uuid::Uuid::new_v4().simple()
    );
    let path = dir.join(filename);
    std::fs::write(&path, &bytes).ok()?;
    Some(path)
}

fn image_markdown_from_content_part(
    part: &serde_json::Value,
    session_id: &str,
    item_id: &str,
) -> Option<String> {
    let part_type = part["type"].as_str().unwrap_or_default().to_ascii_lowercase();
    let is_image_part = matches!(
        part_type.as_str(),
        "image" | "local_image" | "output_image" | "image_url" | "input_image"
    );
    if !is_image_part {
        return None;
    }
    let alt = part["alt"]
        .as_str()
        .or_else(|| part["caption"].as_str())
        .or_else(|| part["revised_prompt"].as_str())
        .unwrap_or("image");
    if let Some(path) = part["path"]
        .as_str()
        .or_else(|| part["file_path"].as_str())
        .or_else(|| part["saved_path"].as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(format_markdown_image_from_path(alt, path));
    }
    if let Some(url) = part["url"]
        .as_str()
        .or_else(|| part["image_url"].as_str())
        .or_else(|| part["image_url"]["url"].as_str())
        .filter(|s| !s.trim().is_empty())
    {
        if url.starts_with("data:image/") {
            let mime = url
                .strip_prefix("data:")
                .and_then(|r| r.split_once(';').map(|(m, _)| m));
            if let Some(saved) = persist_generated_image_base64(session_id, item_id, url, mime) {
                return Some(format_markdown_image_from_path(
                    alt,
                    &saved.to_string_lossy(),
                ));
            }
        }
        return Some(format_markdown_image_from_path(alt, url));
    }
    if let Some(data) = part["data"]
        .as_str()
        .or_else(|| part["b64_json"].as_str())
        .or_else(|| part["source"]["data"].as_str())
        .filter(|s| !s.trim().is_empty())
    {
        let mime = part["mimeType"]
            .as_str()
            .or_else(|| part["mime_type"].as_str())
            .or_else(|| part["media_type"].as_str())
            .or_else(|| part["source"]["media_type"].as_str());
        if let Some(saved) = persist_generated_image_base64(session_id, item_id, data, mime) {
            return Some(format_markdown_image_from_path(
                alt,
                &saved.to_string_lossy(),
            ));
        }
    }
    None
}

fn extract_codex_item_images(
    item: &serde_json::Value,
    session_id: &str,
    item_id: &str,
) -> Vec<String> {
    let mut images = Vec::new();
    let item_type = item["type"].as_str().unwrap_or_default();
    let alt = item["revised_prompt"]
        .as_str()
        .or_else(|| item["prompt"].as_str())
        .or_else(|| item["caption"].as_str())
        .unwrap_or("image");
    match item_type {
        "image_generation" | "image_generation_call" | "image_view" | "view_image" | "local_image" => {
            if let Some(path) = item["saved_path"]
                .as_str()
                .or_else(|| item["path"].as_str())
                .or_else(|| item["file_path"].as_str())
                .filter(|s| !s.trim().is_empty())
            {
                images.push(format_markdown_image_from_path(alt, path));
            } else if let Some(url) = item["image_url"]
                .as_str()
                .or_else(|| item["url"].as_str())
                .filter(|s| !s.trim().is_empty())
            {
                images.push(format_markdown_image_from_path(alt, url));
            } else if let Some(b64) = item["result"]
                .as_str()
                .or_else(|| item["data"].as_str())
                .or_else(|| item["b64_json"].as_str())
                .filter(|s| !s.trim().is_empty())
            {
                let mime = item["mime_type"]
                    .as_str()
                    .or_else(|| item["mimeType"].as_str());
                if let Some(saved) = persist_generated_image_base64(session_id, item_id, b64, mime)
                {
                    images.push(format_markdown_image_from_path(
                        alt,
                        &saved.to_string_lossy(),
                    ));
                }
            }
        }
        "mcp_tool_call" => {
            let parts = item["result"]["content"]
                .as_array()
                .or_else(|| item["result"].as_array());
            if let Some(parts) = parts {
                for (idx, part) in parts.iter().enumerate() {
                    let sub_id = format!("{item_id}-{idx}");
                    if let Some(md) = image_markdown_from_content_part(part, session_id, &sub_id) {
                        images.push(md);
                    }
                }
            }
        }
        _ => {}
    }
    images
}

fn message_text_with_images(
    value: &serde_json::Value,
    session_id: &str,
    item_id: &str,
) -> String {
    if let Some(text) = value["text"].as_str() {
        return text.to_owned();
    }
    let Some(items) = value["content"].as_array() else {
        return String::new();
    };
    let mut out = String::new();
    for (idx, item) in items.iter().enumerate() {
        if let Some(text) = item["text"].as_str() {
            out.push_str(text);
        } else if let Some(img_md) =
            image_markdown_from_content_part(item, session_id, &format!("{item_id}-{idx}"))
        {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&img_md);
            out.push('\n');
        }
    }
    out
}

fn message_text(value: &serde_json::Value) -> String {
    if let Some(text) = value["text"].as_str() {
        return text.to_owned();
    }
    value["content"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["text"].as_str())
                .collect()
        })
        .unwrap_or_default()
}

fn append_delta(previous: &mut String, text: String) -> String {
    if previous.starts_with(&text) {
        return String::new();
    }
    let delta = text
        .strip_prefix(previous.as_str())
        .unwrap_or(&text)
        .to_owned();
    *previous = text;
    delta
}

fn reasoning_text(item: &serde_json::Value) -> String {
    let text = message_text(item);
    if !text.is_empty() {
        return text;
    }
    for key in ["thinking", "thought", "reasoning", "summary_text"] {
        if let Some(val) = item[key].as_str() {
            if !val.is_empty() {
                return val.to_owned();
            }
        }
    }
    if let Some(items) = item["content"].as_array() {
        let joined: String = items
            .iter()
            .filter_map(|part| {
                part["thinking"]
                    .as_str()
                    .or_else(|| part["thought"].as_str())
                    .or_else(|| part["text"].as_str())
            })
            .collect();
        if !joined.is_empty() {
            return joined;
        }
    }
    if let Some(summary) = item["summary"].as_str() {
        return summary.to_owned();
    }
    item["summary"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn agy_thinking_text(step: &serde_json::Value, is_thinking_step: bool) -> String {
    for key in ["thinking", "thought", "reasoning", "thinking_text"] {
        if let Some(text) = step[key].as_str() {
            if !text.is_empty() {
                return text.to_owned();
            }
        }
        if let Some(items) = step[key].as_array() {
            let joined: String = items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item["thinking"].as_str())
                        .or_else(|| item["text"].as_str())
                })
                .collect::<Vec<_>>()
                .join("\n");
            if !joined.is_empty() {
                return joined;
            }
        }
    }
    if let Some(text) = step["planner_response"]["thinking"].as_str() {
        if !text.is_empty() {
            return text.to_owned();
        }
    }
    if is_thinking_step {
        let text = first_text(step, &["text", "content", "response"]);
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

fn claude_thinking_text(message: &serde_json::Value) -> String {
    message["content"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| item["type"].as_str() == Some("thinking"))
                .filter_map(|item| item["thinking"].as_str().or_else(|| item["text"].as_str()))
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn claude_tool_param(input: &serde_json::Value) -> String {
    first_text(
        input,
        &[
            "command",
            "file_path",
            "path",
            "pattern",
            "query",
            "url",
            "description",
            "prompt",
        ],
    )
}

fn needs_leading_newline(existing: &Option<String>, pending: &str) -> bool {
    if !pending.is_empty() {
        !pending.ends_with('\n')
    } else {
        existing
            .as_ref()
            .is_some_and(|text| !text.is_empty() && !text.ends_with('\n'))
    }
}

fn codex_activity(kind: &str, item: &serde_json::Value) -> Option<String> {
    let completed = kind == "item.completed";
    match item["type"].as_str()? {
        "command_execution" => {
            let command = item["command"].as_str()?;
            if completed {
                let exit = item["exit_code"].as_i64().unwrap_or_default();
                if exit != 0 {
                    Some(format!("> {command} (exit {exit})"))
                } else {
                    Some(format!("> {command} (completed)"))
                }
            } else if kind == "item.started" {
                Some(format!("> {command}"))
            } else {
                None
            }
        }
        "file_change" if completed => {
            let changes = item["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|change| {
                    Some(format!(
                        "{} {}",
                        change["kind"].as_str().unwrap_or("changed"),
                        change["path"].as_str()?
                    ))
                })
                .collect::<Vec<_>>();
            Some(if changes.is_empty() {
                "File changes".into()
            } else {
                format!("Files: {}", changes.join(", "))
            })
        }
        "mcp_tool_call" if kind == "item.started" || completed => Some(format!(
            "MCP {}{} ({})",
            item["server"].as_str().unwrap_or_default(),
            item["tool"]
                .as_str()
                .map_or(String::new(), |tool| format!("/{tool}")),
            item["status"]
                .as_str()
                .unwrap_or(if completed { "completed" } else { "started" })
        )),
        _ => None,
    }
}

fn first_text(value: &serde_json::Value, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|key| value[*key].as_str())
        .find(|text| !text.trim().is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn human_text(value: &serde_json::Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    let text = first_text(
        value,
        &["short_error", "message", "text", "response", "error"],
    );
    if text.is_empty() && nonempty(value) {
        value.to_string()
    } else {
        text
    }
}

fn nonempty(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::String(text) => !text.trim().is_empty(),
        serde_json::Value::Object(items) => !items.is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

fn concise(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = text.chars().take(120).collect();
    if text.chars().count() > 120 {
        short.push('…');
    }
    short
}

fn parse_option_entry(raw: &serde_json::Value) -> Option<QuestionOption> {
    if let Some(text) = raw.as_str() {
        return parse_option_string(text, None, false);
    }
    let obj = raw.as_object()?;
    let label = obj
        .get("label")
        .or_else(|| obj.get("title"))
        .or_else(|| obj.get("text"))
        .or_else(|| obj.get("value"))
        .and_then(serde_json::Value::as_str)?;
    let detail = obj
        .get("detail")
        .or_else(|| obj.get("description"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let recommended = obj
        .get("recommended")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    parse_option_string(label, detail, recommended)
}

fn parse_option_string(
    raw: &str,
    explicit_detail: Option<String>,
    explicit_recommended: bool,
) -> Option<QuestionOption> {
    let mut text = raw.trim().to_owned();
    if text.is_empty() {
        return None;
    }
    let mut recommended = explicit_recommended;
    for prefix in ["(Recommended)", "（推荐）", "[推荐]", "Recommended:", "推荐：", "推荐:"] {
        if let Some(rest) = text
            .get(..prefix.len())
            .filter(|head| head.eq_ignore_ascii_case(prefix))
            .map(|_| text[prefix.len()..].trim().to_owned())
        {
            recommended = true;
            text = rest;
            break;
        }
    }
    for suffix in ["(Recommended)", "（推荐）", "[推荐]"] {
        if text.len() >= suffix.len() {
            let split_at = text.len() - suffix.len();
            if text.is_char_boundary(split_at)
                && text[split_at..].eq_ignore_ascii_case(suffix)
            {
                recommended = true;
                text = text[..split_at].trim().to_owned();
                break;
            }
        }
    }
    if text.is_empty() {
        return None;
    }
    if let Some(detail) = explicit_detail {
        return Some(QuestionOption {
            label: text,
            detail: Some(detail),
            recommended,
        });
    }
    if let Some((lead, rest)) = text
        .split_once('：')
        .or_else(|| text.split_once(" — "))
        .or_else(|| text.split_once(" - "))
    {
        let lead = lead.trim();
        let rest = rest.trim();
        if lead.chars().count() >= 2 && lead.chars().count() <= 42 && rest.chars().count() >= 3 {
            return Some(QuestionOption {
                label: lead.to_owned(),
                detail: Some(rest.to_owned()),
                recommended,
            });
        }
    }
    Some(QuestionOption {
        label: text,
        detail: None,
        recommended,
    })
}

fn parse_single_question_value(value: &serde_json::Value) -> Option<ChoiceQuestion> {
    let options_val = value.get("options").and_then(|v| {
        v.as_array().cloned().or_else(|| {
            v.as_str()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .and_then(|parsed| parsed.as_array().cloned())
        })
    })?;
    let options: Vec<QuestionOption> = options_val.iter().filter_map(parse_option_entry).collect();
    if options.len() < 2 {
        return None;
    }
    let question = value
        .get("question")
        .or_else(|| value.get("prompt"))
        .or_else(|| value.get("title"))
        .or_else(|| value.get("header"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let multi_select = value
        .get("multi_select")
        .or_else(|| value.get("is_multi_select"))
        .or_else(|| value.get("multiSelect"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    Some(ChoiceQuestion {
        question,
        multi_select,
        options,
    })
}

pub(crate) fn parse_native_questions(params: &serde_json::Value) -> Vec<ChoiceQuestion> {
    let root = if let Some(raw_str) = params.as_str() {
        match serde_json::from_str::<serde_json::Value>(raw_str) {
            Ok(val) => val,
            Err(_) => return Vec::new(),
        }
    } else {
        params.clone()
    };
    if let Some(arr) = root.as_array() {
        return arr.iter().filter_map(parse_single_question_value).collect();
    }
    if let Some(questions_field) = root.get("questions") {
        let parsed_arr = questions_field.as_array().cloned().or_else(|| {
            questions_field
                .as_str()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .and_then(|v| v.as_array().cloned())
        });
        if let Some(arr) = parsed_arr {
            let parsed: Vec<_> = arr.iter().filter_map(parse_single_question_value).collect();
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    parse_single_question_value(&root).into_iter().collect()
}

fn push_unique_questions(target: &mut Vec<ChoiceQuestion>, incoming: Vec<ChoiceQuestion>) {
    for q in incoming {
        if !target.iter().any(|existing| existing == &q) {
            target.push(q);
        }
    }
}

fn agy_transcript_path(conversation_id: &str) -> Option<PathBuf> {
    if conversation_id.is_empty()
        || !conversation_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join(conversation_id)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl"),
    )
}

fn drain_agy_transcript(
    path: &std::path::Path,
    offset: &mut u64,
    seen_steps: &mut HashSet<u64>,
    saw_stdout_thinking: bool,
    on_thinking: &impl Fn(String),
    activity: &watch::Sender<Instant>,
    output: &mut StreamOutput,
) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return;
    };
    let Ok(meta) = file.metadata() else {
        return;
    };
    let len = meta.len();
    if len <= *offset {
        return;
    }
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return;
    }
    let mut buf = Vec::with_capacity((len - *offset).min(256 * 1024) as usize);
    if file.read_to_end(&mut buf).is_err() || buf.is_empty() {
        return;
    }
    let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') else {
        return;
    };
    *offset += (last_nl + 1) as u64;
    activity.send_replace(Instant::now());
    let text = String::from_utf8_lossy(&buf[..=last_nl]);
    for line in text.lines() {
        let Ok(row) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if row["type"].as_str() != Some("PLANNER_RESPONSE") {
            continue;
        }
        let step_index = row["step_index"].as_u64();
        if let Some(idx) = step_index {
            if !seen_steps.insert(idx) {
                continue;
            }
        }
        if saw_stdout_thinking {
            continue;
        }
        if let Some(thought) = row["thinking"].as_str().map(str::trim) {
            if !thought.is_empty() {
                let mut block = String::new();
                if needs_leading_newline(&output.thinking, &block) {
                    block.push('\n');
                }
                block.push_str(thought);
                block.push('\n');
                on_thinking(block.clone());
                output.thinking.get_or_insert_default().push_str(&block);
            }
        }
    }
}

struct WatchdogSignals {
    tool_active: watch::Sender<bool>,
    multi_step: watch::Sender<bool>,
    activity: watch::Sender<Instant>,
}

#[allow(clippy::too_many_arguments)]
async fn read_stdout(
    reader: impl AsyncRead + Unpin,
    mode: StreamMode,
    session_id: &str,
    chunk: &impl Fn(String),
    on_thinking: &impl Fn(String),
    signals: &WatchdogSignals,
    output: &mut StreamOutput,
) -> std::io::Result<()> {
    let tool_active = &signals.tool_active;
    let multi_step = &signals.multi_step;
    let activity_tx = &signals.activity;
    if matches!(mode, StreamMode::Plain) {
        return read_plain(reader, chunk, &mut output.content).await;
    }
    let mut lines = BufReader::new(reader).lines();
    let mut reasoning = HashMap::<String, String>::new();
    let mut emitted = HashMap::<String, String>::new();
    let mut active_tools = HashSet::new();
    let mut in_flight_tools = HashSet::new();
    let mut in_flight_steps = HashSet::new();
    let mut completed_tools = HashSet::new();
    let mut claude_message = "claude".to_owned();
    let mut claude_blocks = HashMap::<u64, String>::new();
    let mut claude_ask_blocks = HashMap::<u64, String>::new();
    let mut claude_tool_ids = HashSet::<String>::new();
    let mut transcript_path: Option<PathBuf> = None;
    let mut transcript_offset: u64 = 0;
    let mut transcript_seen_steps = HashSet::<u64>::new();
    let mut saw_stdout_thinking = false;
    let mut transcript_poll = tokio::time::interval(Duration::from_millis(600));
    transcript_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let next_line = if matches!(mode, StreamMode::Agy) && transcript_path.is_some() {
            tokio::select! {
                biased;
                res = lines.next_line() => res?,
                _ = transcript_poll.tick() => {
                    if let Some(path) = transcript_path.as_deref() {
                        drain_agy_transcript(
                            path,
                            &mut transcript_offset,
                            &mut transcript_seen_steps,
                            saw_stdout_thinking,
                            on_thinking,
                            activity_tx,
                            output,
                        );
                    }
                    continue;
                }
            }
        } else {
            lines.next_line().await?
        };
        let Some(line) = next_line else {
            break;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            let line = line.trim();
            if matches!(mode, StreamMode::Agy)
                && (line.starts_with("AGY_ERROR:")
                    || line.starts_with("error:")
                    || line.starts_with("Error:"))
            {
                let detail = line
                    .strip_prefix("AGY_ERROR:")
                    .and_then(|json| serde_json::from_str::<serde_json::Value>(json.trim()).ok())
                    .map(|value| human_text(&value))
                    .filter(|text| !text.trim().is_empty())
                    .unwrap_or_else(|| line.to_owned());
                let _ = writeln!(output.errors, "{detail}");
                output.failed = true;
                output.fatal_failed = true;
            }
            continue;
        };
        let kind = value["type"].as_str().unwrap_or_default();
        let mut delta = String::new();
        let mut activity = String::new();
        match mode {
            StreamMode::Agy => match value["event"].as_str().unwrap_or_default() {
                "init" => {
                    output.thread_id = value["conversation_id"].as_str().map(str::to_owned);
                    if let Some(cid) = output.thread_id.as_deref() {
                        if let Some(path) = agy_transcript_path(cid) {
                            transcript_offset =
                                std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                            transcript_path = Some(path);
                        }
                    }
                }
                "thinking" | "thought" | "reasoning" => {
                    saw_stdout_thinking = true;
                    let t_delta = first_text(
                        &value,
                        &["thinking_delta", "thought_delta", "reasoning_delta", "delta"],
                    );
                    if !t_delta.is_empty() {
                        let prev = reasoning.entry("agy:top".into()).or_default();
                        let is_new = prev.is_empty();
                        prev.push_str(&t_delta);
                        if is_new && needs_leading_newline(&output.thinking, &activity) {
                            activity.push('\n');
                        }
                        activity.push_str(&t_delta);
                    } else {
                        let full = agy_thinking_text(&value, true);
                        if !full.is_empty() {
                            let prev = reasoning.entry("agy:top".into()).or_default();
                            let is_new = prev.is_empty();
                            let piece = append_delta(prev, full);
                            if !piece.is_empty() {
                                if is_new && needs_leading_newline(&output.thinking, &activity) {
                                    activity.push('\n');
                                }
                                activity.push_str(&piece);
                            }
                        }
                    }
                }
                "step_update" => {
                    let step = &value["step_update"];
                    let id = step["step_index"].to_string();
                    let step_type = step["step_type"].as_str().unwrap_or_default();
                    let step_state = step["state"].as_str().unwrap_or_default();
                    if matches!(step_state, "ACTIVE" | "RUNNING" | "IN_PROGRESS") {
                        in_flight_steps.insert(id.clone());
                        tool_active.send_replace(true);
                    } else if matches!(
                        step_state,
                        "DONE" | "COMPLETED" | "ERROR" | "FAILED" | "CANCELLED"
                    ) {
                        in_flight_steps.remove(&id);
                        tool_active.send_replace(
                            !in_flight_tools.is_empty() || !in_flight_steps.is_empty(),
                        );
                    }
                    let is_thinking_step = matches!(
                        step_type,
                        "thinking" | "thought" | "reasoning" | "planner_thought"
                    );
                    let mut t_delta = first_text(
                        step,
                        &["thinking_delta", "thought_delta", "reasoning_delta"],
                    );
                    if t_delta.is_empty() && is_thinking_step {
                        t_delta = step["text_delta"].as_str().unwrap_or_default().into();
                    }
                    if !t_delta.is_empty() {
                        saw_stdout_thinking = true;
                        let prev = reasoning.entry(id.clone()).or_default();
                        let is_new = prev.is_empty();
                        prev.push_str(&t_delta);
                        if is_new && needs_leading_newline(&output.thinking, &activity) {
                            activity.push('\n');
                        }
                        activity.push_str(&t_delta);
                    } else {
                        let full_thinking = agy_thinking_text(step, is_thinking_step);
                        if !full_thinking.is_empty() {
                            saw_stdout_thinking = true;
                            let prev = reasoning.entry(id.clone()).or_default();
                            let is_new = prev.is_empty();
                            let piece = append_delta(prev, full_thinking);
                            if !piece.is_empty() {
                                if is_new && needs_leading_newline(&output.thinking, &activity) {
                                    activity.push('\n');
                                }
                                activity.push_str(&piece);
                            }
                        }
                    }
                    if !is_thinking_step {
                        delta = step["text_delta"].as_str().unwrap_or_default().into();
                        let previous = emitted.entry(id.clone()).or_default();
                        if !delta.is_empty() {
                            previous.push_str(&delta);
                        } else if step_type == "agent_response" {
                            delta = append_delta(previous, first_text(step, &["text", "response"]));
                        }
                        if !delta.trim().is_empty() && output.failed && !output.fatal_failed {
                            output.recovered_after_error = true;
                        }
                    }
                    if step_type == "tool" {
                        let info = &step["tool_info"];
                        let name = step["tool_name"]
                            .as_str()
                            .or_else(|| info["name"].as_str())
                            .unwrap_or("tool");
                        let parameters = &info["parameters"];
                        let summary = first_text(
                            parameters,
                            &[
                                "summary", "question", "message", "response", "text", "answer",
                                "content",
                            ],
                        );
                        if name == "ask_question" {
                            let parsed = parse_native_questions(parameters);
                            if !parsed.is_empty() {
                                if output.fallback.trim().is_empty() {
                                    let q_text = parsed
                                        .iter()
                                        .map(|q| q.question.trim())
                                        .filter(|s| !s.is_empty())
                                        .collect::<Vec<_>>()
                                        .join("\n\n");
                                    if !q_text.is_empty() {
                                        output.fallback = q_text;
                                    }
                                }
                                push_unique_questions(&mut output.questions, parsed);
                            } else if !summary.trim().is_empty() {
                                output.fallback.clone_from(&summary);
                            }
                        } else if matches!(name, "finish" | "ask_permission")
                            && !summary.trim().is_empty()
                        {
                            output.fallback.clone_from(&summary);
                        }
                        let parameter = if summary.is_empty() {
                            first_text(
                                parameters,
                                &[
                                    "CommandLine",
                                    "command",
                                    "Path",
                                    "AbsolutePath",
                                    "TargetFile",
                                    "Query",
                                    "DirectoryPath",
                                    "SearchPath",
                                    "path",
                                    "query",
                                ],
                            )
                        } else {
                            summary
                        };
                        let state = step["state"].as_str().unwrap_or_default();
                        let tool_output = human_text(&info["output"]);
                        let lower = tool_output.to_lowercase();
                        let tool_error = ["error", "failed", "permission denied"]
                            .iter()
                            .any(|word| lower.contains(word))
                            || nonempty(&info["error"])
                            || info["output"]["success"] == false;
                        let show = if matches!(state, "ACTIVE" | "RUNNING" | "IN_PROGRESS") {
                            in_flight_tools.insert(id.clone());
                            active_tools.insert(id.clone())
                        } else {
                            in_flight_tools.remove(&id);
                            state == "DONE"
                                && completed_tools.insert(id.clone())
                                && (tool_error || !active_tools.contains(&id))
                        };
                        tool_active
                            .send_replace(!in_flight_tools.is_empty() || !in_flight_steps.is_empty());
                        if show {
                            if needs_leading_newline(&output.thinking, &activity) {
                                activity.push('\n');
                            }
                            let _ = writeln!(
                                activity,
                                "> {name} {}{}",
                                concise(&parameter),
                                if state == "DONE" {
                                    format!(
                                        " ({})",
                                        if tool_error {
                                            concise(&tool_output)
                                        } else {
                                            "completed".into()
                                        }
                                    )
                                } else {
                                    String::new()
                                }
                            );
                        }
                    } else if step_type == "error_message" {
                        let error = human_text(step);
                        let error = if error.is_empty() {
                            step.to_string()
                        } else {
                            error
                        };
                        let _ = writeln!(output.errors, "{error}");
                        if needs_leading_newline(&output.thinking, &activity) {
                            activity.push('\n');
                        }
                        let _ = writeln!(activity, "Error: {error}");
                        output.failed = true;
                        output.recovered_after_error = false;
                    }
                }
                "result" => {
                    in_flight_tools.clear();
                    in_flight_steps.clear();
                    tool_active.send_replace(false);
                    let result = &value["result"];
                    let status = result["status"].as_str().unwrap_or_default().trim();
                    let reason = result["finished_reason"]
                        .as_str()
                        .unwrap_or_default()
                        .trim();
                    output.result_diagnostic = format!("status={status}, finished_reason={reason}");
                    if output.content.trim().is_empty() {
                        delta = first_text(result, &["response", "text", "message"]);
                    }
                    if (!status.is_empty() && !status.eq_ignore_ascii_case("SUCCESS"))
                        || nonempty(&result["error"])
                        || nonempty(&value["error"])
                        || matches!(
                            reason.to_lowercase().as_str(),
                            "error" | "cancelled" | "permission_denied"
                        )
                    {
                        output.failed = true;
                        output.fatal_failed = true;
                        let _ = writeln!(
                            output.errors,
                            "{}: {} {}",
                            output.result_diagnostic,
                            human_text(&result["error"]),
                            human_text(&value["error"])
                        );
                    } else if status.eq_ignore_ascii_case("SUCCESS") {
                        output.result_succeeded = true;
                    }
                }
                _ => {}
            },
            StreamMode::Codex => {
                if kind == "error" || kind == "turn.failed" {
                    let _ = writeln!(output.errors, "{line}");
                    if kind == "turn.failed" {
                        output.failed = true;
                        output.fatal_failed = true;
                    }
                    if let Some(error) = value["message"]
                        .as_str()
                        .or_else(|| value["error"]["message"].as_str())
                    {
                        activity = format!("Error: {error}");
                    }
                }
                if kind == "thread.started" {
                    output.thread_id = value["thread_id"].as_str().map(str::to_owned);
                }
                if matches!(
                    kind,
                    "item.reasoning.delta"
                        | "response.reasoning_summary_text.delta"
                        | "response.reasoning_text.delta"
                        | "reasoning.delta"
                        | "agent_reasoning_delta"
                ) {
                    let r_delta = first_text(&value, &["delta", "text", "thinking"]);
                    if !r_delta.is_empty() {
                        let r_id = value["item_id"]
                            .as_str()
                            .or_else(|| value["id"].as_str())
                            .unwrap_or("reasoning")
                            .to_owned();
                        let previous = reasoning.entry(r_id).or_default();
                        let is_new = previous.is_empty();
                        previous.push_str(&r_delta);
                        if is_new && needs_leading_newline(&output.thinking, &activity) {
                            activity.push('\n');
                        }
                        activity.push_str(&r_delta);
                    }
                }
                let item = &value["item"];
                let id = item["id"].as_str().unwrap_or_default();
                if matches!(kind, "item.started" | "item.updated" | "item.completed") {
                    match item["type"].as_str() {
                        Some("agent_message" | "message") => {
                            let previous = emitted.entry(id.into()).or_default();
                            let is_new = previous.is_empty();
                            delta = append_delta(previous, message_text_with_images(item, session_id, id));
                            if is_new
                                && !delta.is_empty()
                                && !output.content.is_empty()
                                && !output.content.ends_with("\n\n")
                            {
                                delta.insert_str(
                                    0,
                                    if output.content.ends_with('\n') {
                                        "\n"
                                    } else {
                                        "\n\n"
                                    },
                                );
                            }
                        }
                        Some("reasoning" | "thinking") => {
                            let previous = reasoning.entry(id.into()).or_default();
                            let is_new = previous.is_empty();
                            activity = append_delta(previous, reasoning_text(item));
                            if is_new
                                && !activity.is_empty()
                                && output
                                    .thinking
                                    .as_ref()
                                    .is_some_and(|text| !text.ends_with('\n'))
                            {
                                activity.insert(0, '\n');
                            }
                        }
                        _ => {
                            let tool_name = item["name"]
                                .as_str()
                                .or_else(|| item["tool_name"].as_str())
                                .unwrap_or_default();
                            if matches!(
                                tool_name,
                                "request_user_input" | "request_user_input_async"
                            ) {
                                let params = item
                                    .get("arguments")
                                    .or_else(|| item.get("input"))
                                    .or_else(|| item.get("parameters"))
                                    .unwrap_or(&serde_json::Value::Null);
                                let parsed = parse_native_questions(params);
                                if !parsed.is_empty() {
                                    push_unique_questions(&mut output.questions, parsed);
                                }
                            }
                            if kind == "item.started" {
                                in_flight_tools.insert(id.to_owned());
                                tool_active.send_replace(true);
                            } else if kind == "item.completed" {
                                in_flight_tools.remove(id);
                                tool_active.send_replace(!in_flight_tools.is_empty());
                                let item_images = extract_codex_item_images(item, session_id, id);
                                if !item_images.is_empty() {
                                    let key = format!("img:{id}");
                                    let previous = emitted.entry(key).or_default();
                                    let joined = item_images.join("\n\n");
                                    let img_delta = append_delta(previous, joined);
                                    if !img_delta.is_empty() {
                                        if !output.content.is_empty()
                                            && !output.content.ends_with("\n\n")
                                        {
                                            delta.push_str(if output.content.ends_with('\n') {
                                                "\n"
                                            } else {
                                                "\n\n"
                                            });
                                        }
                                        delta.push_str(&img_delta);
                                    }
                                }
                            }
                            if let Some(line) = codex_activity(kind, item) {
                                if output
                                    .thinking
                                    .as_ref()
                                    .is_some_and(|text| !text.ends_with('\n'))
                                {
                                    activity.push('\n');
                                }
                                let _ = writeln!(activity, "{line}");
                            }
                        }
                    }
                }
            }
            StreamMode::Claude => match kind {
                "system" if value["subtype"] == "init" => {
                    output.thread_id = value["session_id"].as_str().map(str::to_owned);
                }
                "stream_event" => {
                    let ev = &value["event"];
                    let ev_type = ev["type"].as_str().unwrap_or_default();
                    if ev_type == "message_start" {
                        tool_active.send_replace(false);
                        claude_message = ev["message"]["id"]
                            .as_str()
                            .unwrap_or("claude")
                            .to_owned();
                        emitted.remove(&claude_message);
                        claude_blocks.clear();
                        claude_ask_blocks.clear();
                    } else if ev_type == "content_block_start" {
                        let idx = ev["index"].as_u64().unwrap_or(0);
                        let block = &ev["content_block"];
                        let block_type = block["type"].as_str().unwrap_or_default();
                        claude_blocks.insert(idx, block_type.to_owned());
                        if block_type == "tool_use" {
                            tool_active.send_replace(true);
                            let name = block["name"].as_str().unwrap_or("tool");
                            if name == "AskUserQuestion" {
                                let parsed = parse_native_questions(&block["input"]);
                                if !parsed.is_empty() {
                                    push_unique_questions(&mut output.questions, parsed);
                                } else {
                                    claude_ask_blocks.insert(idx, String::new());
                                }
                            }
                            let tool_id = block["id"].as_str().unwrap_or_default();
                            if tool_id.is_empty() || claude_tool_ids.insert(tool_id.to_owned()) {
                                if needs_leading_newline(&output.thinking, &activity) {
                                    activity.push('\n');
                                }
                                let param = claude_tool_param(&block["input"]);
                                if param.is_empty() {
                                    let _ = writeln!(activity, "> {name}");
                                } else {
                                    let _ = writeln!(activity, "> {name} {}", concise(&param));
                                }
                            }
                        } else if block_type == "thinking" {
                            if let Some(initial) = block["thinking"].as_str() {
                                if !initial.is_empty() {
                                    let key = format!("{claude_message}:thinking");
                                    let prev = reasoning.entry(key).or_default();
                                    let is_new = prev.is_empty();
                                    prev.push_str(initial);
                                    if is_new && needs_leading_newline(&output.thinking, &activity)
                                    {
                                        activity.push('\n');
                                    }
                                    activity.push_str(initial);
                                }
                            }
                        }
                    } else if ev_type == "content_block_delta" {
                        let idx = ev["index"].as_u64().unwrap_or(0);
                        if let Some(buf) = claude_ask_blocks.get_mut(&idx) {
                            if let Some(partial) = ev["delta"]["partial_json"].as_str() {
                                buf.push_str(partial);
                            }
                        }
                    } else if ev_type == "content_block_stop" {
                        let idx = ev["index"].as_u64().unwrap_or(0);
                        if let Some(raw_json) = claude_ask_blocks.remove(&idx) {
                            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw_json) {
                                let parsed = parse_native_questions(&val);
                                if !parsed.is_empty() {
                                    push_unique_questions(&mut output.questions, parsed);
                                }
                            }
                        }
                        if claude_blocks
                            .get(&idx)
                            .is_some_and(|block_type| block_type == "thinking")
                            && needs_leading_newline(&output.thinking, &activity)
                        {
                            activity.push('\n');
                        }
                    }
                    if let Some(thinking_delta) = ev["delta"]["thinking"].as_str() {
                        if !thinking_delta.is_empty() {
                            let key = format!("{claude_message}:thinking");
                            let prev = reasoning.entry(key).or_default();
                            let is_new = prev.is_empty();
                            prev.push_str(thinking_delta);
                            if is_new && needs_leading_newline(&output.thinking, &activity) {
                                activity.push('\n');
                            }
                            activity.push_str(thinking_delta);
                        }
                    }
                    delta = ev["delta"]["text"].as_str().unwrap_or_default().into();
                }
                "assistant" => {
                    tool_active.send_replace(false);
                    claude_message = value["message"]["id"]
                        .as_str()
                        .unwrap_or(&claude_message)
                        .to_owned();
                    let full_thinking = claude_thinking_text(&value["message"]);
                    if !full_thinking.is_empty() {
                        let key = format!("{claude_message}:thinking");
                        let prev = reasoning.entry(key).or_default();
                        let is_new = prev.is_empty();
                        let piece = append_delta(prev, full_thinking);
                        if !piece.is_empty() {
                            if is_new && needs_leading_newline(&output.thinking, &activity) {
                                activity.push('\n');
                            }
                            activity.push_str(&piece);
                            if !activity.ends_with('\n') {
                                activity.push('\n');
                            }
                        }
                    }
                    if let Some(items) = value["message"]["content"].as_array() {
                        for item in items {
                            if item["type"].as_str() == Some("tool_use")
                                && item["name"].as_str() == Some("AskUserQuestion")
                            {
                                let parsed = parse_native_questions(&item["input"]);
                                if !parsed.is_empty() {
                                    push_unique_questions(&mut output.questions, parsed);
                                }
                            }
                            if item["type"].as_str() == Some("tool_use") {
                                let name = item["name"].as_str().unwrap_or("tool");
                                let tool_id = item["id"].as_str().unwrap_or_default();
                                if tool_id.is_empty() || claude_tool_ids.insert(tool_id.to_owned())
                                {
                                    if needs_leading_newline(&output.thinking, &activity) {
                                        activity.push('\n');
                                    }
                                    let param = claude_tool_param(&item["input"]);
                                    if param.is_empty() {
                                        let _ = writeln!(activity, "> {name}");
                                    } else {
                                        let _ = writeln!(activity, "> {name} {}", concise(&param));
                                    }
                                }
                            }
                        }
                    }
                    let text = message_text(&value["message"]);
                    let previous = emitted.entry(claude_message.clone()).or_default();
                    if let Some(suffix) = text.strip_prefix(previous.as_str()) {
                        delta = suffix.into();
                    }
                }
                "user" => {
                    if let Some(items) = value["message"]["content"].as_array() {
                        for item in items {
                            if item["type"].as_str() == Some("tool_result")
                                && item["is_error"] == true
                            {
                                let err = human_text(&item["content"]);
                                if !err.trim().is_empty() {
                                    if needs_leading_newline(&output.thinking, &activity) {
                                        activity.push('\n');
                                    }
                                    let _ = writeln!(activity, "Error: {}", concise(&err));
                                }
                            }
                        }
                    }
                }
                "result" if output.content.is_empty() => {
                    delta = value["result"].as_str().unwrap_or_default().into()
                }
                _ => {}
            },
            StreamMode::Plain => unreachable!(),
        }
        if !activity.is_empty() {
            multi_step.send_replace(true);
            on_thinking(activity.clone());
            output
                .thinking
                .get_or_insert_with(String::new)
                .push_str(&activity);
        }
        if !delta.is_empty() {
            chunk(delta.clone());
            output.content.push_str(&delta);
            if matches!(mode, StreamMode::Claude) {
                emitted
                    .entry(claude_message.clone())
                    .or_default()
                    .push_str(&delta);
            }
        }
    }
    if matches!(mode, StreamMode::Agy) {
        if let Some(path) = transcript_path.as_deref() {
            drain_agy_transcript(
                path,
                &mut transcript_offset,
                &mut transcript_seen_steps,
                saw_stdout_thinking,
                on_thinking,
                activity_tx,
                output,
            );
        }
    }
    Ok(())
}

pub(crate) fn execution_path() -> std::ffi::OsString {
    let mut paths: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    let mut extra = vec![PathBuf::from("/opt/homebrew/bin")];
    if let Some(home) = std::env::var_os("HOME") {
        extra.push(PathBuf::from(home).join(".local/bin"));
    }
    for path in extra {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    std::env::join_paths(paths).unwrap_or_default()
}

const CODEX_WORKSPACE_APPROVAL: [&str; 4] = [
    "-c",
    "approval_policy=\"never\"",
    "-c",
    "sandbox_mode=\"workspace-write\"",
];

const CODEX_AUTO_REVIEW_RESUME: [&str; 6] = [
    "-c",
    "approval_policy=\"on-request\"",
    "-c",
    "approvals_reviewer=\"auto_review\"",
    "-c",
    "sandbox_mode=\"workspace-write\"",
];

fn has_option(config: &ProviderConfig, options: &[&str]) -> bool {
    config
        .args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| {
            let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
            options.contains(&name)
        })
}

async fn codex_exec_approval(
    binary: &std::path::Path,
    cwd: &std::path::Path,
    proxy_env: &[(String, String)],
) -> Vec<String> {
    // Recent Codex releases removed --full-auto. Probe the parser without running a task.
    let help = tokio::time::timeout(
        Duration::from_secs(2),
        Command::new(binary)
            .envs(proxy_env.iter().cloned())
            .env("PATH", execution_path())
            .args(["exec", "--full-auto", "--help"])
            .current_dir(cwd)
            .kill_on_drop(true)
            .output(),
    )
    .await;
    if matches!(help, Ok(Ok(output)) if !output.status.success()
        && String::from_utf8_lossy(&output.stderr).contains("unexpected argument '--full-auto'"))
    {
        CODEX_WORKSPACE_APPROVAL.map(str::to_owned).to_vec()
    } else {
        vec!["--full-auto".into()]
    }
}

async fn codex_exec_auto_review(
    binary: &std::path::Path,
    cwd: &std::path::Path,
    proxy_env: &[(String, String)],
) -> Vec<String> {
    let help = tokio::time::timeout(
        Duration::from_secs(2),
        Command::new(binary)
            .envs(proxy_env.iter().cloned())
            .env("PATH", execution_path())
            .args(["exec", "--approve-for-me", "--help"])
            .current_dir(cwd)
            .kill_on_drop(true)
            .output(),
    )
    .await;
    if matches!(help, Ok(Ok(output)) if output.status.success()) {
        vec!["--approve-for-me".into()]
    } else {
        codex_exec_approval(binary, cwd, proxy_env).await
    }
}

fn codex_resume_args(
    config: &ProviderConfig,
    permission_mode: Option<PermissionMode>,
    req: &AgentRequest,
    attachment_paths: &[PathBuf],
    thread_id: &str,
    prompt: &str,
) -> Vec<String> {
    let mut args = vec!["exec".into(), "resume".into()];
    let mut custom_approval = false;
    let mut custom_source = false;
    let mut configured = config.args.iter().take_while(|arg| *arg != "--");
    while let Some(arg) = configured.next() {
        let (flag, inline_value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value)));
        match flag {
            "--thread-source" | "-c" | "--config" => {
                let value = inline_value.or_else(|| configured.next().map(String::as_str));
                let approval = value.is_some_and(|value| {
                    value
                        .split_once('=')
                        .is_some_and(|(key, _)| key.trim() == "approval_policy")
                });
                if let Some(value) = value.filter(|_| flag == "--thread-source" || approval) {
                    args.extend([flag.into(), value.into()]);
                    custom_approval |= approval && flag != "--thread-source";
                    custom_source |= flag == "--thread-source";
                }
            }
            "--dangerously-bypass-approvals-and-sandbox" => {
                args.push(arg.clone());
                custom_approval = true;
            }
            _ => {}
        }
    }
    if config.auto_approve && !custom_approval {
        match permission_mode {
            Some(PermissionMode::FullAccess) | None => {
                args.insert(2, "--dangerously-bypass-approvals-and-sandbox".into());
            }
            Some(PermissionMode::AutoReview) => {
                args.splice(2..2, CODEX_AUTO_REVIEW_RESUME.map(str::to_owned));
            }
            Some(PermissionMode::Sandbox) => {
                args.splice(2..2, CODEX_WORKSPACE_APPROVAL.map(str::to_owned));
            }
        }
    }
    if !custom_source {
        args.extend(["--thread-source".into(), "vscode".into()]);
    }
    if let Some(model) = &config.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(level) = config
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.extend([
            "-c".into(),
            format!(
                "model_reasoning_effort={}",
                serde_json::to_string(level).unwrap()
            ),
        ]);
    }
    if let Some(tier) = config
        .service_tier
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !config.args.iter().any(|a| a.contains("service_tier")) {
            args.extend([
                "-c".into(),
                format!("service_tier={}", serde_json::to_string(tier).unwrap()),
            ]);
        }
    }
    args.extend(image_args(req, attachment_paths));
    args.extend(["--skip-git-repo-check".into(), "--json".into()]);
    if thread_id.starts_with('-') || prompt.starts_with('-') {
        args.push("--".into());
    }
    args.extend([thread_id.into(), prompt.into()]);
    args
}

fn image_args<'a>(
    req: &'a AgentRequest,
    attachment_paths: &'a [PathBuf],
) -> impl Iterator<Item = String> + 'a {
    req.attachments
        .iter()
        .zip(attachment_paths)
        .filter(|(file, path)| {
            file.is_image && path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        })
        .flat_map(|(_, path)| ["-i".into(), path.to_string_lossy().into_owned()])
}

#[allow(clippy::too_many_arguments)]
async fn invocation_args(
    config: &ProviderConfig,
    permission_mode: Option<PermissionMode>,
    req: &AgentRequest,
    binary: &std::path::Path,
    prompt: &str,
    cwd: &std::path::Path,
    attachment_paths: &[PathBuf],
    proxy_env: &[(String, String)],
) -> Vec<String> {
    let agy = binary.file_name().is_some_and(|name| name == "agy");
    let codex = binary.file_name().is_some_and(|name| name == "codex");
    let mut extra = match stream_mode(config, binary) {
        StreamMode::Agy
            if !config
                .args
                .iter()
                .any(|arg| arg.starts_with("--output-format")) =>
        {
            vec!["--output-format".into(), "stream-json".into()]
        }
        StreamMode::Codex if !config.args.iter().any(|arg| arg == "--json") => {
            vec!["--json".into()]
        }
        StreamMode::Claude => vec![
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--include-partial-messages".into(),
        ],
        _ => Vec::new(),
    };
    if agy
        && !config
            .args
            .iter()
            .any(|arg| arg == "--project" || arg.starts_with("--project="))
    {
        if let Some(id) = &req.agy_project_id {
            extra.extend(["--project".to_owned(), id.clone()]);
        }
    }
    let codex_exec = codex && config.args.iter().any(|arg| arg == "exec");
    if codex_exec {
        extra.extend(image_args(req, attachment_paths));
    }
    let has_images = codex_exec && extra.iter().any(|arg| arg == "-i");
    if agy || codex {
        let workspace = normalized_path(cwd);
        let mut seen = HashSet::new();
        for (index, arg) in config.args.iter().enumerate() {
            let dir = if arg == "--add-dir" {
                config.args.get(index + 1).map(String::as_str)
            } else {
                arg.strip_prefix("--add-dir=")
            };
            if let Some(dir) = dir {
                seen.insert(normalized_path(&cwd.join(dir)));
            }
        }
        let attachment_dirs = attachment_paths
            .iter()
            .map(|path| normalized_path(path))
            .filter(|path| !path.starts_with(&workspace))
            .filter_map(|path| path.parent().map(std::path::Path::to_path_buf));
        for dir in req
            .extra_dirs
            .iter()
            .cloned()
            .chain(attachment_dirs)
            .filter(|dir| dir.is_dir())
        {
            if seen.insert(normalized_path(&dir)) {
                extra.extend(["--add-dir".to_owned(), dir.to_string_lossy().into_owned()]);
            }
        }
    }
    let insertion = if agy {
        0
    } else if codex_exec {
        config.args.iter().position(|arg| arg == "exec").unwrap() + 1
    } else {
        0
    };
    let separator = if has_images && !config.args.iter().any(|arg| arg == "--") {
        config.args.iter().position(|arg| arg == "{prompt}")
    } else {
        None
    };
    let mut args: Vec<_> = config
        .args
        .iter()
        .map(|arg| arg.replace("{prompt}", prompt))
        .collect();
    if let Some(model) = &config.model {
        extra.splice(0..0, ["--model".to_owned(), model.clone()]);
    }
    // Codex's image option accepts multiple values, so delimit the positional prompt.
    if let Some(index) = separator {
        args.insert(index, "--".into());
    }
    args.splice(insertion..insertion, extra);
    if let Some(level) = config
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if codex_exec
            && !config
                .args
                .iter()
                .any(|a| a.contains("model_reasoning_effort"))
        {
            let index = args.iter().position(|a| a == "exec").unwrap() + 1;
            args.splice(
                index..index,
                [
                    "-c".into(),
                    format!(
                        "model_reasoning_effort={}",
                        serde_json::to_string(level).unwrap()
                    ),
                ],
            );
        } else if (agy || binary.file_name().is_some_and(|n| n == "claude"))
            && !config
                .args
                .iter()
                .any(|a| a == "--effort" || a.starts_with("--effort="))
        {
            let index = args.iter().position(|a| a == "-p").unwrap_or(0);
            args.splice(index..index, ["--effort".into(), level.into()]);
        }
    }
    if codex_exec
        && !config.args.iter().any(|a| a.contains("service_tier"))
    {
        if let Some(tier) = config
            .service_tier
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let index = args.iter().position(|a| a == "exec").unwrap() + 1;
            args.splice(
                index..index,
                [
                    "-c".into(),
                    format!("service_tier={}", serde_json::to_string(tier).unwrap()),
                ],
            );
        }
    }
    if agy
        && !config
            .args
            .iter()
            .any(|arg| arg == "--conversation" || arg.starts_with("--conversation="))
    {
        if let Some(id) = req
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let index = args.iter().position(|arg| arg == "-p").unwrap_or(0);
            args.splice(index..index, ["--conversation".into(), id.into()]);
        }
    }
    if matches!(stream_mode(config, binary), StreamMode::Claude) {
        let index = args.iter().position(|arg| arg == "-p").unwrap_or(0);
        let mut options = Vec::new();
        if !has_option(config, &["--autocompact"]) {
            options.extend(["--autocompact".into(), "auto".into()]);
        }
        if let Some(id) = &req.thread_id {
            if !has_option(config, &["--resume", "-r", "--continue", "-c"]) {
                options.extend(["--resume".into(), id.clone()]);
            }
        }
        args.splice(index..index, options);
    }
    if codex_exec {
        let mut options = Vec::new();
        if config.auto_approve
            && !has_option(
                config,
                &[
                    "--full-auto",
                    "--approve-for-me",
                    "--sandbox",
                    "-s",
                    "--dangerously-bypass-approvals-and-sandbox",
                ],
            )
        {
            match permission_mode {
                Some(PermissionMode::FullAccess) | None => {
                    options.push("--dangerously-bypass-approvals-and-sandbox".into());
                }
                Some(PermissionMode::AutoReview) => {
                    options.extend(codex_exec_auto_review(binary, cwd, proxy_env).await);
                }
                Some(PermissionMode::Sandbox) => {
                    options.extend(codex_exec_approval(binary, cwd, proxy_env).await);
                }
            }
        }
        if !has_option(config, &["--thread-source"]) {
            options.extend(["--thread-source".into(), "vscode".into()]);
        }
        args.splice(insertion..insertion, options);
    } else if config.auto_approve
        && agy
        && !has_option(
            config,
            &["--dangerously-skip-permissions", "--mode", "--sandbox"],
        )
    {
        let index = args.iter().position(|arg| arg == "-p").unwrap_or(0);
        let flags: Vec<String> = match permission_mode {
            Some(PermissionMode::Sandbox) => {
                vec!["--sandbox".into(), "--mode".into(), "accept-edits".into()]
            }
            Some(PermissionMode::AutoReview) => vec!["--mode".into(), "auto".into()],
            Some(PermissionMode::FullAccess) | None => {
                vec!["--dangerously-skip-permissions".into()]
            }
        };
        args.splice(index..index, flags);
    } else if config.auto_approve
        && binary.file_name().is_some_and(|name| name == "claude")
        && !has_option(
            config,
            &["--dangerously-skip-permissions", "--permission-mode"],
        )
    {
        let index = args.iter().position(|arg| arg == "-p").unwrap_or(0);
        let flags: Vec<String> = match permission_mode {
            Some(PermissionMode::Sandbox) => {
                vec!["--permission-mode".into(), "acceptEdits".into()]
            }
            Some(PermissionMode::AutoReview) => {
                vec!["--permission-mode".into(), "auto".into()]
            }
            Some(PermissionMode::FullAccess) | None => {
                vec!["--dangerously-skip-permissions".into()]
            }
        };
        args.splice(index..index, flags);
    }
    args
}
