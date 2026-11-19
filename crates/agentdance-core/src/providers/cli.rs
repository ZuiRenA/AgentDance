use super::AgentRequest;
use crate::{config::ProviderConfig, discovery::normalized_path, models::ProviderKind};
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
    time::timeout,
};

#[derive(Debug, Default)]
pub(super) struct StreamOutput {
    pub content: String,
    pub thinking: Option<String>,
    pub thread_id: Option<String>,
    errors: String,
    failed: bool,
}

#[derive(Debug)]
pub(crate) struct CliFailure {
    cause: anyhow::Error,
    pub content: String,
    pub thinking: Option<String>,
    pub thread_id: Option<String>,
}

impl std::fmt::Display for CliFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.cause)
    }
}

impl std::error::Error for CliFailure {}

pub async fn run(
    provider: ProviderKind,
    config: &ProviderConfig,
    req: &AgentRequest,
    binary: PathBuf,
    chunk: impl Fn(String),
    on_thinking: impl Fn(String),
) -> Result<StreamOutput> {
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
    command.env("PATH", execution_path());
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
        Some(id) => codex_resume_args(config, req, &attachment_paths, id, &prompt),
        None => invocation_args(config, req, &binary, &prompt, &cwd, &attachment_paths),
    });
    let mut output = StreamOutput::default();
    let mut stderr_output = String::new();
    let result = timeout(Duration::from_secs(config.timeout_secs), async {
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {provider} executable {}", binary.display()))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().context("missing stdout pipe")?;
        let stderr = child.stderr.take().context("missing stderr pipe")?;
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
            read_stdout(stdout, mode, &chunk, &on_thinking, &mut output),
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
        ensure!(
            !output.failed,
            "{provider} reported an error: {}",
            output.errors.trim()
        );
        Ok(())
    })
    .await
    .with_context(|| format!("{provider} timed out after {} seconds", config.timeout_secs))
    .and_then(|result| result);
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
        }
        .into()),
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

async fn read_stdout(
    reader: impl AsyncRead + Unpin,
    mode: StreamMode,
    chunk: &impl Fn(String),
    on_thinking: &impl Fn(String),
    output: &mut StreamOutput,
) -> std::io::Result<()> {
    if matches!(mode, StreamMode::Plain) {
        return read_plain(reader, chunk, &mut output.content).await;
    }
    let mut lines = BufReader::new(reader).lines();
    let mut reasoning = HashMap::<String, String>::new();
    let mut emitted = HashMap::<String, String>::new();
    let mut claude_message = "claude".to_owned();
    while let Some(line) = lines.next_line().await? {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let kind = value["type"].as_str().unwrap_or_default();
        let mut delta = String::new();
        let mut activity = String::new();
        match mode {
            StreamMode::Agy => match value["event"].as_str().unwrap_or_default() {
                "init" => {
                    output.thread_id = value["conversation_id"].as_str().map(str::to_owned);
                }
                "step_update" => {
                    activity = value["step_update"]["thinking_delta"]
                        .as_str()
                        .unwrap_or_default()
                        .into();
                    delta = value["step_update"]["text_delta"]
                        .as_str()
                        .unwrap_or_default()
                        .into()
                }
                "result" => {
                    if output.content.is_empty() {
                        delta = value["result"]["response"]
                            .as_str()
                            .unwrap_or_default()
                            .into();
                    }
                    if value["result"]["status"] == "ERROR"
                        || value["result"].get("error").is_some()
                        || value.get("error").is_some()
                    {
                        output.failed = true;
                        let _ = writeln!(output.errors, "{line}");
                    }
                }
                _ => {}
            },
            StreamMode::Codex => {
                if kind == "error" || kind == "turn.failed" {
                    let _ = writeln!(output.errors, "{line}");
                    if kind == "turn.failed" {
                        output.failed = true;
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
                let item = &value["item"];
                let id = item["id"].as_str().unwrap_or_default();
                if matches!(kind, "item.started" | "item.updated" | "item.completed") {
                    match item["type"].as_str() {
                        Some("agent_message" | "message") => {
                            let previous = emitted.entry(id.into()).or_default();
                            let is_new = previous.is_empty();
                            delta = append_delta(previous, message_text(item));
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
                        Some("reasoning") => {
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
                "stream_event" => {
                    if value["event"]["type"] == "message_start" {
                        claude_message = value["event"]["message"]["id"]
                            .as_str()
                            .unwrap_or("claude")
                            .to_owned();
                        emitted.remove(&claude_message);
                    }
                    delta = value["event"]["delta"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .into()
                }
                "assistant" => {
                    let text = message_text(&value["message"]);
                    claude_message = value["message"]["id"]
                        .as_str()
                        .unwrap_or(&claude_message)
                        .to_owned();
                    let previous = emitted.entry(claude_message.clone()).or_default();
                    if let Some(suffix) = text.strip_prefix(previous.as_str()) {
                        delta = suffix.into();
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
    Ok(())
}

pub(super) fn execution_path() -> std::ffi::OsString {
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

fn codex_resume_args(
    config: &ProviderConfig,
    req: &AgentRequest,
    attachment_paths: &[PathBuf],
    thread_id: &str,
    prompt: &str,
) -> Vec<String> {
    let mut args = vec!["exec".into(), "resume".into()];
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
        .filter(|(file, path)| file.is_image && path.is_file())
        .flat_map(|(_, path)| ["-i".into(), path.to_string_lossy().into_owned()])
}

fn invocation_args(
    config: &ProviderConfig,
    req: &AgentRequest,
    binary: &std::path::Path,
    prompt: &str,
    cwd: &std::path::Path,
    attachment_paths: &[PathBuf],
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
    args
}
