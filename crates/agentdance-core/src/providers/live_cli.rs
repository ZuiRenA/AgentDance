use crate::{
    config::AppConfig,
    models::ProviderKind,
    providers::cli::execution_path,
};
use anyhow::{Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};
use uuid::Uuid;

fn live_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join("agentdance-live");
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

fn sanitize_key(session_id: &str, provider: ProviderKind) -> String {
    let safe_session: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = if safe_session.is_empty() {
        "session"
    } else {
        &safe_session
    };
    format!("{trimmed}_{provider}")
}

pub fn live_paths(session_id: &str, provider: ProviderKind) -> Result<(PathBuf, PathBuf)> {
    let dir = live_dir()?;
    let key = sanitize_key(session_id, provider);
    Ok((dir.join(format!("{key}.log")), dir.join(format!("{key}.done"))))
}

pub fn is_live_running(session_id: &str, provider: ProviderKind) -> bool {
    live_paths(session_id, provider)
        .map(|(log_path, done_path)| log_path.exists() && !done_path.exists())
        .unwrap_or(false)
}

struct WriterState {
    file: File,
    wrote_thinking: bool,
    wrote_output: bool,
}

pub(crate) struct LiveCliLog {
    done_path: PathBuf,
    initial_thread_id: Option<String>,
    state: Mutex<Option<WriterState>>,
    finished: AtomicBool,
}

impl LiveCliLog {
    pub(crate) fn start(
        session_id: &str,
        provider: ProviderKind,
        binary: &str,
        cwd: &Path,
        initial_thread_id: Option<String>,
    ) -> Option<Self> {
        let (log_path, done_path) = live_paths(session_id, provider).ok()?;
        let _ = fs::remove_file(&done_path);
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&log_path, fs::Permissions::from_mode(0o600));
        }
        let title = match provider {
            ProviderKind::Gemini if binary == "agy" => "Antigravity (agy)",
            ProviderKind::Gemini => "Gemini",
            ProviderKind::Codex => "Codex",
            ProviderKind::Claude => "Claude",
        };
        let _ = writeln!(
            file,
            "\x1b[1;36m━━━ AgentDance Live CLI · {title} ━━━\x1b[0m"
        );
        let _ = writeln!(file, "\x1b[2mWorkspace: {}\x1b[0m", cwd.display());
        let _ = writeln!(
            file,
            "\x1b[2mMode:      Live stream (non-intrusive · auto-resumes interactive CLI on finish)\x1b[0m\n"
        );
        let _ = file.flush();
        Some(Self {
            done_path,
            initial_thread_id,
            state: Mutex::new(Some(WriterState {
                file,
                wrote_thinking: false,
                wrote_output: false,
            })),
            finished: AtomicBool::new(false),
        })
    }

    pub(crate) fn write_thinking(&self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.state.lock() {
            if let Some(state) = guard.as_mut() {
                state.wrote_thinking = true;
                for segment in chunk.split_inclusive('\n') {
                    let trimmed = segment.trim_start();
                    let style = if trimmed.starts_with("> ")
                        || trimmed.starts_with("Files: ")
                        || trimmed.starts_with("MCP ")
                    {
                        "\x1b[33m"
                    } else if trimmed.starts_with("Error:") || trimmed.starts_with('⚠') {
                        "\x1b[31m"
                    } else {
                        "\x1b[2m"
                    };
                    let _ = write!(state.file, "{style}{segment}\x1b[0m");
                }
                let _ = state.file.flush();
            }
        }
    }

    pub(crate) fn write_output(&self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.state.lock() {
            if let Some(state) = guard.as_mut() {
                if !state.wrote_output {
                    state.wrote_output = true;
                    if state.wrote_thinking {
                        let _ = writeln!(state.file, "\n\x1b[1;32m─── Response ───\x1b[0m");
                    }
                }
                let _ = write!(state.file, "{chunk}");
                let _ = state.file.flush();
            }
        }
    }

    pub(crate) fn write_reset(&self) {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(state) = guard.as_mut() {
                state.wrote_output = false;
                let _ = writeln!(state.file, "\n\x1b[33m↻ Resetting stream for retry…\x1b[0m");
                let _ = state.file.flush();
            }
        }
    }

    pub(crate) fn finish(
        &self,
        thread_id: Option<&str>,
        latency_ms: u64,
        error: Option<&str>,
    ) {
        if self.finished.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut guard) = self.state.lock() {
            if let Some(mut state) = guard.take() {
                match error {
                    Some(msg) => {
                        let _ = writeln!(state.file, "\n\x1b[1;31m✗ {msg}\x1b[0m");
                    }
                    None => {
                        let secs = (latency_ms as f64) / 1000.0;
                        let _ = writeln!(
                            state.file,
                            "\n\x1b[1;32m✓ Completed in {secs:.1}s\x1b[0m"
                        );
                    }
                }
                let _ = state.file.flush();
            }
        }
        let resolved = thread_id.or(self.initial_thread_id.as_deref()).unwrap_or("");
        write_done_marker(&self.done_path, resolved);
    }
}

impl Drop for LiveCliLog {
    fn drop(&mut self) {
        if !self.finished.swap(true, Ordering::SeqCst) {
            if let Ok(mut guard) = self.state.lock() {
                if let Some(mut state) = guard.take() {
                    let _ = writeln!(state.file, "\n\x1b[33m■ Turn ended\x1b[0m");
                    let _ = state.file.flush();
                }
            }
            let resolved = self.initial_thread_id.as_deref().unwrap_or("");
            write_done_marker(&self.done_path, resolved);
        }
    }
}

fn write_done_marker(done_path: &Path, thread_id: &str) {
    let tmp = done_path.with_extension(format!("done.{}", Uuid::new_v4()));
    if fs::write(&tmp, thread_id).is_ok() {
        let _ = fs::rename(&tmp, done_path);
    } else {
        let _ = fs::write(done_path, thread_id);
    }
}

pub fn shell_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn resume_exec_line(binary_path: &Path, binary_name: &str) -> String {
    let bin = shell_quote(&binary_path.to_string_lossy());
    match binary_name {
        "codex" => format!("exec {bin} resume \"$THREAD_ID\""),
        "agy" => format!("exec {bin} --conversation \"$THREAD_ID\""),
        "claude" | "gemini" => format!("exec {bin} --resume \"$THREAD_ID\""),
        _ => format!("exec {bin}"),
    }
}

pub fn create_terminal_launch_script(
    settings: &AppConfig,
    session_id: &str,
    provider: ProviderKind,
    cwd: &Path,
    persisted_thread_id: Option<&str>,
) -> Result<PathBuf> {
    let config = settings
        .providers
        .get(&provider)
        .with_context(|| format!("{provider} is not configured"))?;
    let binary_path = which::which_in(&config.binary, Some(execution_path()), cwd)
        .unwrap_or_else(|_| PathBuf::from(&config.binary));
    let binary_name = binary_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&config.binary)
        .to_ascii_lowercase();
    let dir = live_dir()?;
    let (log_path, done_path) = live_paths(session_id, provider)?;
    let is_live = log_path.exists() && !done_path.exists();

    let mut script = String::new();
    script.push_str("#!/bin/zsh\n");
    script.push_str(&format!(
        "export PATH={}:\"$PATH\"\n",
        shell_quote(&execution_path().to_string_lossy())
    ));
    for (k, v) in crate::proxy::proxy_env_for_config(settings) {
        if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            script.push_str(&format!("export {k}={}\n", shell_quote(&v)));
        }
    }
    script.push_str(&format!("cd {} || exit 1\n", shell_quote(&cwd.to_string_lossy())));

    let fallback_thread = persisted_thread_id.unwrap_or("").trim();
    let resume_cmd = resume_exec_line(&binary_path, &binary_name);
    let plain_cmd = format!("exec {}", shell_quote(&binary_path.to_string_lossy()));

    if is_live {
        let log_q = shell_quote(&log_path.to_string_lossy());
        let done_q = shell_quote(&done_path.to_string_lossy());
        script.push_str("clear\n");
        script.push_str(&format!("tail -n +1 -f {log_q} &\n"));
        script.push_str("TAIL_PID=$!\n");
        script.push_str("trap 'kill $TAIL_PID 2>/dev/null' EXIT INT TERM\n");
        script.push_str(&format!("while [ ! -f {done_q} ]; do\n  sleep 0.2\ndone\n"));
        script.push_str("sleep 0.15\n");
        script.push_str("kill $TAIL_PID 2>/dev/null\n");
        script.push_str("wait $TAIL_PID 2>/dev/null\n");
        script.push_str("trap - EXIT INT TERM\n");
        script.push_str(&format!(
            "THREAD_ID=\"$(cat {done_q} 2>/dev/null | tr -d '\\r\\n')\"\n"
        ));
        if !fallback_thread.is_empty() {
            script.push_str(&format!(
                "[ -z \"$THREAD_ID\" ] && THREAD_ID={}\n",
                shell_quote(fallback_thread)
            ));
        }
        script.push_str("rm -f \"$0\"\n");
        script.push_str("echo \"\"\n");
        script.push_str("if [ -n \"$THREAD_ID\" ]; then\n");
        script.push_str(
            "  printf '\\033[1;36m↳ Entering interactive CLI (%s)…\\033[0m\\n\\n' \"$THREAD_ID\"\n",
        );
        script.push_str(&format!("  {resume_cmd}\n"));
        script.push_str("else\n");
        script.push_str("  printf '\\033[1;36m↳ Entering interactive CLI…\\033[0m\\n\\n'\n");
        script.push_str(&format!("  {plain_cmd}\n"));
        script.push_str("fi\n");
    } else {
        script.push_str("clear\n");
        script.push_str("rm -f \"$0\"\n");
        script.push_str(&format!("THREAD_ID={}\n", shell_quote(fallback_thread)));
        script.push_str("if [ -n \"$THREAD_ID\" ]; then\n");
        script.push_str(
            "  printf '\\033[1;36m↳ Resuming interactive CLI (%s)…\\033[0m\\n\\n' \"$THREAD_ID\"\n",
        );
        script.push_str(&format!("  {resume_cmd}\n"));
        script.push_str("else\n");
        script.push_str("  printf '\\033[1;36m↳ Starting interactive CLI…\\033[0m\\n\\n'\n");
        script.push_str(&format!("  {plain_cmd}\n"));
        script.push_str("fi\n");
    }

    let script_path = dir.join(format!("open_{}.command", Uuid::new_v4()));
    fs::write(&script_path, script)
        .with_context(|| format!("writing {}", script_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("chmod {}", script_path.display()))?;
    }
    Ok(script_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_escapes_single_quotes() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote("/tmp/my dir"), "'/tmp/my dir'");
    }

    #[test]
    fn live_log_tracks_running_and_writes_done_with_thread_id() {
        let session = format!("test-live-{}", Uuid::new_v4());
        let log = LiveCliLog::start(
            &session,
            ProviderKind::Codex,
            "codex",
            Path::new("/tmp"),
            None,
        )
        .expect("live log created");
        assert!(is_live_running(&session, ProviderKind::Codex));
        log.write_thinking("> cargo test\n");
        log.write_output("All tests passed.");
        log.finish(Some("thr-123"), 1500, None);
        assert!(!is_live_running(&session, ProviderKind::Codex));

        let (log_path, done_path) = live_paths(&session, ProviderKind::Codex).unwrap();
        let content = fs::read_to_string(&log_path).unwrap();
        assert!(content.contains("cargo test"));
        assert!(content.contains("All tests passed."));
        assert_eq!(fs::read_to_string(&done_path).unwrap(), "thr-123");
        let _ = fs::remove_file(log_path);
        let _ = fs::remove_file(done_path);
    }

    #[test]
    fn launch_script_uses_live_tail_and_resume_per_provider() {
        let settings = AppConfig::default();
        let session = format!("test-script-{}", Uuid::new_v4());
        let log = LiveCliLog::start(
            &session,
            ProviderKind::Codex,
            "codex",
            Path::new("/tmp"),
            None,
        )
        .unwrap();
        let script_path = create_terminal_launch_script(
            &settings,
            &session,
            ProviderKind::Codex,
            Path::new("/tmp"),
            None,
        )
        .unwrap();
        let script = fs::read_to_string(&script_path).unwrap();
        assert!(script.contains("tail -n +1 -f"));
        assert!(script.contains("resume \"$THREAD_ID\""));
        let _ = fs::remove_file(script_path);
        drop(log);
        if let Ok((lp, dp)) = live_paths(&session, ProviderKind::Codex) {
            let _ = fs::remove_file(lp);
            let _ = fs::remove_file(dp);
        }
    }
}
