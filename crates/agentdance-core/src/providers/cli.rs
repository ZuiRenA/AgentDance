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

pub async fn run(
    provider: ProviderKind,
    config: &ProviderConfig,
    req: &AgentRequest,
    binary: PathBuf,
    chunk: impl Fn(String),
) -> Result<String> {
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
    let via_stdin = !config.args.iter().any(|arg| arg.contains("{prompt}"));
    let mode = stream_mode(config, &binary);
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
    command.args(invocation_args(
        config,
        req,
        &binary,
        &prompt,
        &cwd,
        &attachment_paths,
    ));
    timeout(Duration::from_secs(config.timeout_secs), async {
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
        let (status, output, diagnostics, ()) = tokio::try_join!(
            child.wait(),
            read_stdout(stdout, mode, &chunk),
            read_plain(stderr, &|_| {}),
            write
        )?;
        let (output, protocol_errors) = output;
        let diagnostics = format!("{diagnostics}{protocol_errors}");
        ensure!(
            status.success(),
            "{provider} exited with {status}: {}",
            if diagnostics.trim().is_empty() {
                output.trim()
            } else {
                diagnostics.trim()
            }
        );
        Ok(output.trim_end().to_owned())
    })
    .await
    .with_context(|| format!("{provider} timed out after {} seconds", config.timeout_secs))?
}

#[derive(Clone, Copy)]
enum StreamMode {
    Plain,
    Agy,
    Codex,
    Claude,
}

fn stream_mode(config: &ProviderConfig, binary: &std::path::Path) -> StreamMode {
    if config.args.iter().any(|arg| {
        arg == "--json"
            || arg.starts_with("--json=")
            || arg == "--output-format"
            || arg.starts_with("--output-format=")
    }) {
        return StreamMode::Plain;
    }
    match binary.file_name().and_then(|name| name.to_str()) {
        Some("agy") => StreamMode::Agy,
        Some("codex") if config.args.iter().any(|arg| arg == "exec") => StreamMode::Codex,
        Some("claude") => StreamMode::Claude,
        _ => StreamMode::Plain,
    }
}

async fn read_plain(
    mut reader: impl AsyncRead + Unpin,
    chunk: &impl Fn(String),
) -> std::io::Result<String> {
    let mut buffer = [0; 1024];
    let mut pending = Vec::new();
    let mut output = String::new();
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
    Ok(output)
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

async fn read_stdout(
    reader: impl AsyncRead + Unpin,
    mode: StreamMode,
    chunk: &impl Fn(String),
) -> std::io::Result<(String, String)> {
    if matches!(mode, StreamMode::Plain) {
        return Ok((read_plain(reader, chunk).await?, String::new()));
    }
    let mut lines = BufReader::new(reader).lines();
    let mut output = String::new();
    let mut errors = String::new();
    let mut emitted = HashMap::<String, String>::new();
    let mut claude_message = "claude".to_owned();
    while let Some(line) = lines.next_line().await? {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let kind = value["type"].as_str().unwrap_or_default();
        let mut delta = String::new();
        match mode {
            StreamMode::Agy => match value["event"].as_str().unwrap_or_default() {
                "step_update" => {
                    delta = value["step_update"]["text_delta"]
                        .as_str()
                        .unwrap_or_default()
                        .into()
                }
                "result" => {
                    if output.is_empty() {
                        delta = value["result"]["response"]
                            .as_str()
                            .unwrap_or_default()
                            .into();
                    }
                    if value["result"]["status"] == "ERROR"
                        || value["result"].get("error").is_some()
                        || value.get("error").is_some()
                    {
                        errors.push_str(&line);
                    }
                }
                _ => {}
            },
            StreamMode::Codex => {
                if kind == "error" || kind == "turn.failed" {
                    errors.push_str(&line);
                }
                let item = &value["item"];
                if matches!(kind, "item.updated" | "item.completed")
                    && matches!(item["type"].as_str(), Some("agent_message" | "message"))
                {
                    let text = message_text(item);
                    let previous = emitted
                        .entry(item["id"].as_str().unwrap_or_default().into())
                        .or_default();
                    if let Some(suffix) = text.strip_prefix(previous.as_str()) {
                        delta = suffix.into();
                        *previous = text;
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
                "result" if output.is_empty() => {
                    delta = value["result"].as_str().unwrap_or_default().into()
                }
                _ => {}
            },
            StreamMode::Plain => unreachable!(),
        }
        if !delta.is_empty() {
            chunk(delta.clone());
            output.push_str(&delta);
            if matches!(mode, StreamMode::Claude) {
                emitted
                    .entry(claude_message.clone())
                    .or_default()
                    .push_str(&delta);
            }
        }
    }
    Ok((output, errors))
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
        StreamMode::Agy => vec!["--output-format".into(), "stream-json".into()],
        StreamMode::Codex => vec!["--json".into()],
        StreamMode::Claude => vec![
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--include-partial-messages".into(),
        ],
        StreamMode::Plain => Vec::new(),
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
        for (file, path) in req.attachments.iter().zip(attachment_paths) {
            if file.is_image && path.is_file() {
                extra.extend(["-i".to_owned(), path.to_string_lossy().into_owned()]);
            }
        }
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
    args
}
