mod cli;

pub(crate) use cli::{execution_path, CliFailure};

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
const CONTINUATION_PROMPT: &str = "The previous network stream disconnected due to a transient network error (EOF). Continue from where you left off and finish the response without repeating completed tool work.";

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
            "\"status\":\"unavailable\"",
        ]
        .iter()
        .any(|marker| detail.contains(marker))
}

fn merge_partial(error: &mut anyhow::Error, prior: &cli::StreamOutput) {
    if let Some(failure) = error.downcast_mut::<CliFailure>() {
        failure.content.insert_str(0, &prior.content);
        if let Some(thinking) = &prior.thinking {
            failure
                .thinking
                .get_or_insert_default()
                .insert_str(0, thinking);
        }
        if failure.thread_id.is_none() {
            failure.thread_id = prior.thread_id.clone();
        }
    } else if !prior.content.is_empty() || prior.thinking.is_some() || prior.thread_id.is_some() {
        *error = CliFailure {
            cause: std::mem::replace(error, anyhow::anyhow!("retry failed")),
            content: prior.content.clone(),
            thinking: prior.thinking.clone(),
            thread_id: prior.thread_id.clone(),
        }
        .into();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentRequest {
    pub prompt: String,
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

    pub(crate) fn update_config(&self, store: &Store, config: AppConfig) -> Result<AppConfig> {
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
        let chunk = |chunk| {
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
        let thinking = |chunk| {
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
                req.extra_dirs = workspace.extra_dirs.clone();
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
            let mut attempt_req = req;
            let mut prior = cli::StreamOutput::default();
            let mut cancel = cancel;
            for retries in 0..=MAX_TRANSIENT_RETRIES {
                match cli::run(provider, &settings, &attempt_req, path.clone(), &chunk, &thinking, cancel.clone()).await {
                    Ok(mut output) => {
                        output.content.insert_str(0, &prior.content);
                        if let Some(text) = &prior.thinking {
                            output.thinking.get_or_insert_default().insert_str(0, text);
                        }
                        output.thread_id = output.thread_id.or(prior.thread_id);
                        return Ok(output);
                    }
                    Err(mut error) => {
                        if cancel.as_ref().is_some_and(|rx| *rx.borrow())
                            || retries == MAX_TRANSIENT_RETRIES
                            || !is_transient_network_error(&format!("{error:#}"))
                        {
                            merge_partial(&mut error, &prior);
                            return Err(error);
                        }
                        if let Some(failure) = error.downcast_ref::<CliFailure>() {
                            if let Some(tid) = &failure.thread_id {
                                if !failure.content.is_empty() || failure.thinking.as_ref().is_some_and(|text| !text.is_empty()) {
                                    attempt_req.thread_id = Some(tid.clone());
                                    attempt_req.prompt = CONTINUATION_PROMPT.into();
                                }
                                prior.thread_id = Some(tid.clone());
                            }
                            prior.content.push_str(&failure.content);
                            if let Some(text) = &failure.thinking {
                                prior.thinking.get_or_insert_default().push_str(text);
                            }
                        }
                        let notice = format!("\n↻ Transient network error, retrying ({}/{MAX_TRANSIENT_RETRIES})…\n", retries + 1);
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
                                merge_partial(&mut error, &prior);
                                return Err(error);
                            }
                            () = tokio::time::sleep(Duration::from_millis(1500 * (retries as u64 + 1))) => {}
                        }
                    }
                }
            }
            unreachable!("retry loop always returns")
        }
        .await;
        let latency_ms = started.elapsed().as_millis() as u64;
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
            latency_ms,
        })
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
