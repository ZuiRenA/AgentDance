mod cli;
pub mod live_cli;
mod usage;

pub(crate) use cli::{execution_path, parse_native_questions, CliFailure};

use crate::{config::AppConfig, models::*, store::Store};
use anyhow::{ensure, Context, Result};
use futures::future::join_all;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::RwLock,
    time::{Duration, Instant},
};
use tokio::{
    process::Command,
    sync::{broadcast, watch},
    time::timeout,
};

const MAX_TRANSIENT_RETRIES: usize = 2;
const MAX_STARTUP_EOF_RETRIES: usize = 4;
const CONTINUATION_PROMPT: &str = "The previous network stream disconnected due to a transient network error (EOF). Continue from where you left off and finish the response without repeating completed tool work.";
const INACTIVITY_CONTINUATION_PROMPT: &str = "The previous response stream stalled (inactivity timeout). Continue directly from where you left off and complete your response without repeating completed tool work.";

pub fn is_transient_network_error(detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    if [
        "cancelled",
        "timed out after",
        "failed_precondition",
        "invalid_argument",
        "permission",
        "unauthorized",
        "forbidden",
        "code 400",
        "code 401",
        "code 403",
        "code 404",
        "not found",
    ]
    .iter()
    .any(|marker| detail.contains(marker))
    {
        return false;
    }
    detail.ends_with(" eof")
        || [
            ": eof",
            "unexpected eof",
            "eof\n",
            "connection reset",
            "econnreset",
            "broken pipe",
            "tls handshake timeout",
            "bad gateway",
            "service unavailable",
            "http 502",
            "http 503",
            "http 504",
            "502 bad gateway",
            "503 service unavailable",
            "504 gateway timeout",
            "connection closed",
            "stream closed",
            "network is down",
            "network is unreachable",
            "no route to host",
            "connection aborted",
            "software caused connection abort",
            "nodename nor servname provided",
            "temporary failure in name resolution",
            "dns error",
            "\"status\":\"unavailable\"",
            "goaway",
            "http2",
            "stream error",
            "deadline exceeded",
        ]
        .iter()
        .any(|marker| detail.contains(marker))
}

pub fn is_context_overflow_error(detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    if ["cancelled", "timed out after"]
        .iter()
        .any(|marker| detail.contains(marker))
    {
        return false;
    }
    [
        "context length exceeded",
        "maximum context length",
        "context_length_exceeded",
        "context window",
        "prompt is too long",
        "input is too long",
        "request too large",
        "exceeds the maximum number of tokens",
        "max_tokens_exceeded",
        "token limit",
        "too many tokens",
        "exceeds model context",
        "exceeded the model's context",
        "prompt exceeds",
    ]
    .iter()
    .any(|marker| detail.contains(marker))
}

const DELEGATION_RECOVERY_NOTICE: &str = "\n⚠ Stream disconnected (EOF) after emitting a complete delegation block; proceeding with dispatch.";
const TRAILING_ERROR_DELEGATION_NOTICE: &str =
    "\n⚠ Trailing CLI error after emitting a complete delegation block; proceeding with dispatch.";
const FRESH_RETRY_NOTICE: &str =
    "\n↻ Repeated EOF on existing thread; retrying on a fresh conversation…\n";
const FRESH_PRECONDITION_NOTICE: &str =
    "\n↻ Existing thread failed with FAILED_PRECONDITION; retrying once on a fresh conversation…\n";
const FRESH_POISONED_MEDIA_NOTICE: &str =
    "\n↻ Conversation thread failed with INVALID_ARGUMENT (empty/corrupted media input); switching to a fresh conversation…\n";
const POISONED_MEDIA_RECOVERY_SUFFIX: &str = "\n\n[System recovery note: The previous conversation thread became unusable due to HTTP 400 INVALID_ARGUMENT (empty, corrupted, or malformed file/media data). You are now on a fresh conversation. First inspect current workspace/git state so you do not repeat already-completed actions, and do not call read_file directly on raw/unverified video or potentially corrupted media files (validate with ffprobe/file or extract valid PNG keyframes first).]";
const INACTIVITY_RESUME_NOTICE: &str =
    "\n↻ Stream stalled (inactivity timeout); resuming conversation…\n";
const INACTIVITY_FRESH_NOTICE: &str =
    "\n↻ Resumed thread stalled (inactivity timeout); switching to a fresh conversation…\n";

pub(crate) fn is_poisoned_media_thread_error(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    if ["cancelled", "timed out after"]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return false;
    }
    lower.contains("the file or media data is empty, corrupted, or malformed")
        || lower.contains("file or media data is empty")
        || (lower.contains("unable to process input")
            && (lower.contains("invalid_argument")
                || lower.contains("code 400")
                || lower.contains("media")
                || lower.contains("image")
                || lower.contains("video")
                || lower.contains("audio")
                || lower.contains("file")))
        || ((lower.contains("invalid_argument") || lower.contains("invalid_request_error"))
            && (lower.contains("corrupted image")
                || lower.contains("could not process image")
                || lower.contains("invalid image data")
                || lower.contains("image cannot be empty")
                || lower.contains("empty image")))
}

fn is_startup_eligibility_error(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("eligibility check failed") || lower.contains("loadcodeassist")
}

fn is_inactivity_timeout_error(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("timed out after") && lower.contains("seconds of inactivity")
}

fn prepend_content(content: &mut String, prior: &str) {
    if !prior.is_empty()
        && !content.is_empty()
        && !prior.ends_with(char::is_whitespace)
        && !content.starts_with(char::is_whitespace)
    {
        content.insert_str(0, "\n\n");
    }
    content.insert_str(0, prior);
}

fn merge_partial(error: &mut anyhow::Error, prior: &cli::StreamOutput) {
    if let Some(failure) = error.downcast_mut::<CliFailure>() {
        prepend_content(&mut failure.content, &prior.content);
        if let Some(thinking) = &prior.thinking {
            failure
                .thinking
                .get_or_insert_default()
                .insert_str(0, thinking);
        }
        if failure.thread_id.is_none() {
            failure.thread_id = prior.thread_id.clone();
        }
        if failure.questions.is_empty() && !prior.questions.is_empty() {
            failure.questions.clone_from(&prior.questions);
        }
    } else if !prior.content.is_empty()
        || prior.thinking.is_some()
        || prior.thread_id.is_some()
        || !prior.questions.is_empty()
    {
        *error = CliFailure {
            cause: std::mem::replace(error, anyhow::anyhow!("retry failed")),
            content: prior.content.clone(),
            thinking: prior.thinking.clone(),
            thread_id: prior.thread_id.clone(),
            questions: prior.questions.clone(),
        }
        .into();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentRequest {
    pub prompt: String,
    #[serde(default)]
    pub fresh_prompt: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    pub system_role: Option<String>,
    pub cwd: PathBuf,
    pub agy_project_id: Option<String>,
    pub extra_dirs: Vec<PathBuf>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentResponse {
    pub provider: ProviderKind,
    pub content: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<ChoiceQuestion>,
    pub latency_ms: u64,
}

pub struct ProviderRegistry {
    config: RwLock<AppConfig>,
}

impl ProviderRegistry {
    pub fn new(config: AppConfig) -> Self {
        Self {
            config: RwLock::new(config),
        }
    }
    pub fn config(&self) -> AppConfig {
        self.config.read().expect("config lock poisoned").clone()
    }

    pub(crate) fn update_config(&self, store: &Store, mut config: AppConfig) -> Result<AppConfig> {
        config.config_version = config
            .config_version
            .max(crate::config::CURRENT_CONFIG_VERSION);
        let mut current = self.config.write().expect("config lock poisoned");
        store.save_config(&config)?;
        *current = config.clone();
        Ok(config)
    }

    pub async fn execute(
        &self,
        provider: ProviderKind,
        mut req: AgentRequest,
        event_tx: &broadcast::Sender<WorkflowEvent>,
        session_id: &str,
        cancel: Option<watch::Receiver<bool>>,
    ) -> Result<AgentResponse> {
        let started = Instant::now();
        let settings_snapshot = self.config();
        let binary_name = settings_snapshot
            .providers
            .get(&provider)
            .map(|c| c.binary.as_str())
            .unwrap_or("");
        let live_log = live_cli::LiveCliLog::start(
            session_id,
            provider,
            binary_name,
            &req.cwd,
            req.thread_id.clone(),
        );
        let chunk = |chunk: String| {
            if let Some(log) = &live_log {
                log.write_output(&chunk);
            }
            let _ = event_tx.send(WorkflowEvent::AgentChunk {
                session_id: session_id.into(),
                provider,
                chunk,
            });
        };
        let _ = event_tx.send(WorkflowEvent::AgentStarted {
            session_id: session_id.into(),
            provider,
            role: req.system_role.clone(),
        });
        let thinking = |chunk: String| {
            if let Some(log) = &live_log {
                log.write_thinking(&chunk);
            }
            let _ = event_tx.send(WorkflowEvent::AgentThinking {
                session_id: session_id.into(),
                provider,
                chunk,
            });
        };
        let result = async {
            let settings = self.config();
            if let Some(workspace) = settings.workspaces.iter().find(|workspace| {
                crate::discovery::normalized_path(&workspace.path)
                    == crate::discovery::normalized_path(&req.cwd)
            }) {
                req.agy_project_id = workspace.agy_project_id.clone();
                for dir in &workspace.extra_dirs {
                    if !req.extra_dirs.contains(dir) {
                        req.extra_dirs.push(dir.clone());
                    }
                }
            }
            let config = settings
                .providers
                .get(&provider)
                .with_context(|| format!("{provider} is not configured"))?;
            ensure!(config.enabled, "{provider} is disabled");
            let path = which::which_in(&config.binary, Some(cli::execution_path()), &req.cwd)
                .with_context(|| {
                    format!("{provider}: cannot resolve executable {}", config.binary)
                })?;
            let original_prompt = req.fresh_prompt.clone().unwrap_or_else(|| req.prompt.clone());
            let has_fresh_prompt = req.fresh_prompt.is_some();
            let mut attempt_req = req;
            let mut prior = cli::StreamOutput::default();
            let mut best_prior_content = String::new();
            let mut cancel = cancel;
            let mut fresh_precondition_retried = false;
            let mut fresh_poisoned_media_retried = false;
            let mut switched_from_wedged_thread = false;
            let mut resumed_after_inactivity = false;
            let mut startup_eof_retries = 0usize;
            let mut retries = 0usize;
            let restore_best = |error: &mut anyhow::Error, prior: &mut cli::StreamOutput, best: &str| {
                let err_empty = error
                    .downcast_ref::<CliFailure>()
                    .is_none_or(|failure| failure.content.trim().is_empty());
                if err_empty && prior.content.trim().is_empty() && !best.trim().is_empty() {
                    prior.content = best.to_owned();
                }
                merge_partial(error, prior);
            };
            let reset_stream = || {
                if let Some(log) = &live_log {
                    log.write_reset();
                }
                let _ = event_tx.send(WorkflowEvent::AgentStreamReset {
                    session_id: session_id.into(),
                    provider,
                });
            };
            loop {
                match cli::run(provider, &settings, &attempt_req, session_id, path.clone(), &chunk, &thinking, cancel.clone()).await {
                    Ok(mut output) => {
                        prepend_content(&mut output.content, &prior.content);
                        if let Some(text) = &prior.thinking {
                            output.thinking.get_or_insert_default().insert_str(0, text);
                        }
                        output.thread_id = output.thread_id.or(prior.thread_id);
                        if output.questions.is_empty() && !prior.questions.is_empty() {
                            output.questions = prior.questions;
                        }
                        return Ok(output);
                    }
                    Err(mut error) => {
                        if attempt_req.prompt == "/compact" || cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
                            restore_best(&mut error, &mut prior, &best_prior_content);
                            return Err(error);
                        }
                        let detail = format!("{error:#}");
                        let transient = is_transient_network_error(&detail);
                        if let Some(failure) = error.downcast_ref::<CliFailure>() {
                            if crate::board::ends_with_complete_fence(&failure.content)
                                && !crate::board::parse_delegations(&failure.content).is_empty()
                            {
                                // Earlier partial text can contain an unclosed fence that
                                // would hide the complete delegation from the board parser.
                                let notice = if transient {
                                    DELEGATION_RECOVERY_NOTICE
                                } else {
                                    TRAILING_ERROR_DELEGATION_NOTICE
                                };
                                thinking(notice.into());
                                let mut output = prior;
                                output.content.clone_from(&failure.content);
                                output.thread_id = if transient {
                                    failure.thread_id.clone().or(attempt_req.thread_id)
                                } else {
                                    None
                                };
                                let trace = output.thinking.get_or_insert_default();
                                if let Some(text) = &failure.thinking {
                                    trace.push_str(text);
                                }
                                trace.push_str(notice);
                                return Ok(output);
                            }
                        }
                        if !transient {
                            let empty_content = error
                                .downcast_ref::<CliFailure>()
                                .is_none_or(|failure| failure.content.trim().is_empty());
                            if provider == ProviderKind::Gemini
                                && !fresh_precondition_retried
                                && retries < MAX_TRANSIENT_RETRIES
                                && attempt_req.thread_id.is_some()
                                && has_fresh_prompt
                                && empty_content
                                && detail.to_ascii_lowercase().contains("failed_precondition")
                            {
                                fresh_precondition_retried = true;
                                thinking(FRESH_PRECONDITION_NOTICE.into());
                                prior
                                    .thinking
                                    .get_or_insert_default()
                                    .push_str(FRESH_PRECONDITION_NOTICE);
                                attempt_req.thread_id = None;
                                attempt_req.prompt.clone_from(&original_prompt);
                                if prior.content.len() > best_prior_content.len() {
                                    best_prior_content.clone_from(&prior.content);
                                }
                                prior.content.clear();
                                prior.thread_id = None;
                                reset_stream();
                                continue;
                            }
                            let attempt_had_tool_calls = error
                                .downcast_ref::<CliFailure>()
                                .and_then(|failure| failure.thinking.as_deref())
                                .is_some_and(|trace| {
                                    trace.lines().any(|line| {
                                        let trimmed = line.trim_start();
                                        trimmed.starts_with("> ")
                                            || trimmed.starts_with("Files: ")
                                            || trimmed.starts_with("MCP ")
                                    })
                                });
                            if !fresh_poisoned_media_retried
                                && empty_content
                                && is_poisoned_media_thread_error(&detail)
                                && (attempt_req.thread_id.is_some() || attempt_had_tool_calls)
                            {
                                fresh_poisoned_media_retried = true;
                                if let Some(failure) = error.downcast_ref::<CliFailure>() {
                                    if let Some(text) = &failure.thinking {
                                        prior.thinking.get_or_insert_default().push_str(text);
                                    }
                                }
                                thinking(FRESH_POISONED_MEDIA_NOTICE.into());
                                prior
                                    .thinking
                                    .get_or_insert_default()
                                    .push_str(FRESH_POISONED_MEDIA_NOTICE);
                                attempt_req.thread_id = None;
                                attempt_req.prompt =
                                    format!("{original_prompt}{POISONED_MEDIA_RECOVERY_SUFFIX}");
                                if prior.content.len() > best_prior_content.len() {
                                    best_prior_content.clone_from(&prior.content);
                                }
                                prior.content.clear();
                                prior.thread_id = None;
                                reset_stream();
                                continue;
                            }
                            if config.timeout_secs >= 30 && is_inactivity_timeout_error(&detail) {
                                let was_resumed_thread = attempt_req.thread_id.is_some();
                                let attempt_had_text = error
                                    .downcast_ref::<CliFailure>()
                                    .is_some_and(|failure| !failure.content.trim().is_empty());
                                let switch_to_fresh = was_resumed_thread && !attempt_had_text;
                                let can_recover = if switch_to_fresh {
                                    !switched_from_wedged_thread
                                } else {
                                    !resumed_after_inactivity
                                };
                                if can_recover {
                                    if switch_to_fresh {
                                        switched_from_wedged_thread = true;
                                    } else {
                                        resumed_after_inactivity = true;
                                    }
                                    if let Some(failure) = error.downcast_mut::<CliFailure>() {
                                        prior.thread_id = if switch_to_fresh {
                                            None
                                        } else {
                                            failure
                                                .thread_id
                                                .clone()
                                                .or_else(|| attempt_req.thread_id.clone())
                                        };
                                        if let Some(text) = &failure.thinking {
                                            prior.thinking.get_or_insert_default().push_str(text);
                                        }
                                        prepend_content(&mut failure.content, &prior.content);
                                        prior.content = std::mem::take(&mut failure.content);
                                    }
                                    let notice = if switch_to_fresh {
                                        INACTIVITY_FRESH_NOTICE
                                    } else {
                                        INACTIVITY_RESUME_NOTICE
                                    };
                                    thinking(notice.into());
                                    prior.thinking.get_or_insert_default().push_str(notice);
                                    let cancelled = async {
                                        if let Some(rx) = cancel.as_mut() {
                                            loop {
                                                if *rx.borrow_and_update() { return; }
                                                if rx.changed().await.is_err() { break; }
                                            }
                                        }
                                        std::future::pending::<()>().await;
                                    };
                                    tokio::select! {
                                        biased;
                                        () = cancelled => {
                                            let mut error = anyhow::anyhow!("{provider} cancelled");
                                            restore_best(&mut error, &mut prior, &best_prior_content);
                                            return Err(error);
                                        }
                                        () = tokio::time::sleep(Duration::from_secs(2)) => {}
                                    }
                                    if !switch_to_fresh && prior.thread_id.is_some() {
                                        attempt_req.thread_id = prior.thread_id.clone();
                                        attempt_req.prompt = INACTIVITY_CONTINUATION_PROMPT.into();
                                    } else {
                                        attempt_req.thread_id = None;
                                        attempt_req.prompt.clone_from(&original_prompt);
                                        if prior.content.len() > best_prior_content.len() {
                                            best_prior_content.clone_from(&prior.content);
                                        }
                                        prior.content.clear();
                                        prior.thread_id = None;
                                        reset_stream();
                                    }
                                    continue;
                                }
                            }
                            restore_best(&mut error, &mut prior, &best_prior_content);
                            return Err(error);
                        }
                        let is_clean_startup_eof = is_startup_eligibility_error(&detail)
                            && prior.content.is_empty()
                            && prior.thinking.is_none()
                            && error
                                .downcast_ref::<CliFailure>()
                                .is_none_or(|failure| {
                                    failure.content.is_empty() && failure.thinking.is_none()
                                });
                        if is_clean_startup_eof {
                            if startup_eof_retries >= MAX_STARTUP_EOF_RETRIES {
                                restore_best(&mut error, &mut prior, &best_prior_content);
                                return Err(error);
                            }
                            startup_eof_retries += 1;
                            let notice = format!(
                                "\n↻ Startup eligibility network error, retrying ({startup_eof_retries}/{MAX_STARTUP_EOF_RETRIES})…\n"
                            );
                            thinking(notice.clone());
                            let cancelled = async {
                                if let Some(rx) = cancel.as_mut() {
                                    loop {
                                        if *rx.borrow_and_update() { return; }
                                        if rx.changed().await.is_err() { break; }
                                    }
                                }
                                std::future::pending::<()>().await;
                            };
                            tokio::select! {
                                biased;
                                () = cancelled => {
                                    let mut error = anyhow::anyhow!("{provider} cancelled");
                                    restore_best(&mut error, &mut prior, &best_prior_content);
                                    return Err(error);
                                }
                                () = tokio::time::sleep(Duration::from_millis(1500 * startup_eof_retries as u64)) => {}
                            }
                            continue;
                        }
                        let failure = error.downcast_mut::<CliFailure>();
                        if retries >= MAX_TRANSIENT_RETRIES {
                            restore_best(&mut error, &mut prior, &best_prior_content);
                            return Err(error);
                        }
                        let repeated_on_thread = retries > 0 && attempt_req.thread_id.is_some();
                        let mut resumed_thread = None;
                        if let Some(failure) = failure {
                            prior.thread_id = failure.thread_id.clone().or_else(|| attempt_req.thread_id.clone());
                            if let Some(text) = &failure.thinking {
                                if retries == 0 && !text.is_empty() {
                                    resumed_thread.clone_from(&prior.thread_id);
                                }
                                prior.thinking.get_or_insert_default().push_str(text);
                            }
                            prepend_content(&mut failure.content, &prior.content);
                            prior.content = std::mem::take(&mut failure.content);
                        }
                        let fresh_retry = resumed_thread.is_none();
                        let notice = if repeated_on_thread {
                            FRESH_RETRY_NOTICE.into()
                        } else {
                            format!("\n↻ Transient network error, retrying ({}/{MAX_TRANSIENT_RETRIES})…\n", retries + 1)
                        };
                        thinking(notice.clone());
                        prior.thinking.get_or_insert_default().push_str(&notice);
                        let cancelled = async {
                            if let Some(rx) = cancel.as_mut() {
                                loop {
                                    if *rx.borrow_and_update() { return; }
                                    if rx.changed().await.is_err() { break; }
                                }
                            }
                            std::future::pending::<()>().await;
                        };
                        tokio::select! {
                            biased;
                            () = cancelled => {
                                let mut error = anyhow::anyhow!("{provider} cancelled");
                                restore_best(&mut error, &mut prior, &best_prior_content);
                                return Err(error);
                            }
                            () = tokio::time::sleep(Duration::from_millis(1500 * (retries as u64 + 1))) => {}
                        }
                        retries += 1;
                        attempt_req.thread_id = resumed_thread;
                        if fresh_retry {
                            attempt_req.prompt.clone_from(&original_prompt);
                            if prior.content.len() > best_prior_content.len() {
                                best_prior_content.clone_from(&prior.content);
                            }
                            prior.content.clear();
                            prior.thread_id = None;
                            reset_stream();
                        } else {
                            attempt_req.prompt = CONTINUATION_PROMPT.into();
                        }
                    }
                }
            }
        }
        .await;
        let latency_ms = started.elapsed().as_millis() as u64;
        if let Some(log) = &live_log {
            match &result {
                Ok(output) => log.finish(output.thread_id.as_deref(), latency_ms, None),
                Err(err) => {
                    let failed_thread = err
                        .downcast_ref::<CliFailure>()
                        .and_then(|f| f.thread_id.as_deref());
                    log.finish(failed_thread, latency_ms, Some(&format!("{err:#}")));
                }
            }
        }
        let _ = event_tx.send(WorkflowEvent::AgentFinished {
            session_id: session_id.into(),
            provider,
            latency_ms,
        });
        let output = result?;
        Ok(AgentResponse {
            provider,
            content: output.content,
            thinking: output.thinking,
            thread_id: output.thread_id,
            questions: output.questions,
            latency_ms,
        })
    }

    pub async fn check_usage(&self) -> Vec<ProviderUsage> {
        let settings = self.config();
        usage::check_all_usage(&settings).await
    }

    pub async fn check_provider_usage(&self, provider: ProviderKind) -> ProviderUsage {
        let settings = self.config();
        usage::check_single_usage(provider, &settings).await
    }

    pub async fn check_health(&self) -> Vec<ProviderHealth> {
        let settings = &self.config();
        join_all(ProviderKind::ALL.map(|provider| async move {
            let config = settings.providers.get(&provider);
            let mut health = ProviderHealth {
                provider,
                binary: config.map_or_else(|| provider.to_string(), |c| c.binary.clone()),
                resolved_path: None,
                version: None,
                status: ProviderStatus::Unavailable,
                note: None,
            };

            if !config.is_some_and(|c| c.enabled) {
                health.note = Some("Provider disabled or unconfigured".into());
                return health;
            }
            match which::which_in(
                &health.binary,
                Some(cli::execution_path()),
                &settings.default_workspace,
            ) {
                Ok(path) => {
                    health.resolved_path = Some(path.to_string_lossy().into_owned());
                    match timeout(
                        Duration::from_secs(3),
                        Command::new(path)
                            .arg("--version")
                            .stdin(std::process::Stdio::null())
                            .kill_on_drop(true)
                            .output(),
                    )
                    .await
                    {
                        Ok(Ok(output)) if output.status.success() => {
                            health.status = ProviderStatus::Ready;
                            let bytes = if output.stdout.is_empty() {
                                output.stderr
                            } else {
                                output.stdout
                            };
                            health.version = String::from_utf8_lossy(&bytes)
                                .lines()
                                .next()
                                .map(str::to_owned);
                        }
                        _ => health.note = Some("Version probe failed".into()),
                    }
                }
                Err(error) => {
                    health.note = Some(error.to_string());
                }
            }
            health
        }))
        .await
    }
}
