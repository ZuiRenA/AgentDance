use crate::{
    config::AppConfig,
    models::*,
    providers::{AgentRequest, AgentResponse, CliFailure, ProviderRegistry},
    store::Store,
};
use anyhow::Result;
use chrono::Utc;
use futures::stream::{FuturesUnordered, StreamExt};
use regex::Regex;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Weak},
};
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

pub fn parse_mentions(text: &str) -> Vec<ProviderKind> {
    static MENTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(^|[^\w@])@(gemini|codex|claude|all)\b").unwrap());
    let mut result = Vec::new();
    for captures in MENTION.captures_iter(text) {
        let mention = &captures[2];
        let providers = if mention.eq_ignore_ascii_case("all") {
            ProviderKind::ALL.to_vec()
        } else {
            mention.parse().into_iter().collect()
        };
        for provider in providers {
            if !result.contains(&provider) {
                result.push(provider);
            }
        }
    }
    result
}

pub fn is_default_session_title(title: &str) -> bool {
    static DEFAULT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:new session|新会话|board|session [0-9]+|会话 [0-9]+)?$").unwrap()
    });
    DEFAULT.is_match(title.trim())
}

pub fn derive_session_title(content: &str, attachments: &[Attachment]) -> Option<String> {
    static MENTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(^|[^\w@])@(gemini|codex|claude|all)\b").unwrap());
    let stripped = MENTION.replace_all(content, "$1");
    let title = stripped
        .trim_start_matches(|ch: char| ch.is_whitespace() || "#-*>`".contains(ch))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let title = if title.is_empty() {
        attachments.first()?.name.trim().to_owned()
    } else {
        title
    };
    if title.is_empty() {
        return None;
    }
    let mut chars = title.chars();
    let mut title: String = chars.by_ref().take(28).collect();
    if chars.next().is_some() {
        title.push('…');
    }
    Some(title)
}

pub struct AgentEngine {
    store: Store,
    registry: ProviderRegistry,
    events: broadcast::Sender<WorkflowEvent>,
    active_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    board_turns: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
}
struct ActiveTurn<'a> {
    engine: &'a AgentEngine,
    session_id: &'a str,
}
impl Drop for ActiveTurn<'_> {
    fn drop(&mut self) {
        self.engine
            .active_cancels
            .lock()
            .expect("cancel lock poisoned")
            .remove(self.session_id);
    }
}
impl AgentEngine {
    pub fn cancel_session(&self, session_id: &str) -> bool {
        self.active_cancels
            .lock()
            .expect("cancel lock poisoned")
            .get(session_id)
            .is_some_and(|sender| sender.send(true).is_ok())
    }
    pub fn from_env() -> Result<Self> {
        let store = Store::from_env()?;
        let config = store.load_config()?;
        Ok(Self::new(store, config))
    }
    pub fn new(store: Store, config: AppConfig) -> Self {
        Self {
            store,
            registry: ProviderRegistry::new(config),
            events: broadcast::channel(256).0,
            board_turns: Mutex::default(),
            active_cancels: Mutex::default(),
        }
    }
    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }
    pub fn config(&self) -> AppConfig {
        self.registry.config()
    }
    pub fn update_config(&self, config: AppConfig) -> Result<AppConfig> {
        self.registry.update_config(&self.store, config)
    }
    pub fn sync_external_projects(&self, import_new: bool) -> Result<AppConfig> {
        let discovered = crate::discovery::discover_projects()?;
        let mut config = self.config();
        if crate::discovery::merge_discovered_into_config(&mut config, &discovered, import_new) {
            return self.update_config(config);
        }
        Ok(config)
    }
    pub fn subscribe(&self) -> broadcast::Receiver<WorkflowEvent> {
        self.events.subscribe()
    }
    pub(crate) fn emit(&self, event: WorkflowEvent) {
        let _ = self.events.send(event);
    }

    pub fn create_session(
        &self,
        title: impl Into<String>,
        workspace_path: PathBuf,
    ) -> Result<Session> {
        let now = Utc::now();
        let session = Session {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            workspace_path,
            messages: Vec::new(),
            artifacts: Vec::new(),
            provider_threads: HashMap::new(),
            created_at: now,
            updated_at: now,
        };
        self.store.save_session(&session)?;
        Ok(session)
    }
    pub fn list_sessions(&self) -> Result<Vec<Session>> {
        self.store.list_sessions()
    }
    pub fn get_session(&self, id: &str) -> Result<Session> {
        self.store.load_session(id)
    }
    pub fn update_session_workspace(&self, id: &str, workspace_path: PathBuf) -> Result<Session> {
        let _guard = self.store.lock_sessions()?;
        let mut session = self.get_session(id)?;
        session.workspace_path = workspace_path;
        session.updated_at = Utc::now();
        self.store.save_session(&session)?;
        Ok(session)
    }
    pub fn rename_session(&self, id: &str, title: impl Into<String>) -> Result<Session> {
        let title = title.into().trim().to_owned();
        anyhow::ensure!(!title.is_empty(), "session title must not be empty");
        let _guard = self.store.lock_sessions()?;
        let mut session = self.get_session(id)?;
        session.title = title.clone();
        session.updated_at = Utc::now();
        self.store.save_session(&session)?;
        self.emit(WorkflowEvent::SessionUpdated {
            session_id: id.into(),
            title,
        });
        Ok(session)
    }
    pub(crate) fn auto_title_session(&self, id: &str, content: &str) -> Result<()> {
        let _guard = self.store.lock_sessions()?;
        let mut session = self.get_session(id)?;
        if is_default_session_title(&session.title) {
            if let Some(title) = derive_session_title(content, &[]) {
                session.title = title.clone();
                session.updated_at = Utc::now();
                self.store.save_session(&session)?;
                self.emit(WorkflowEvent::SessionUpdated {
                    session_id: id.into(),
                    title,
                });
            }
        }
        Ok(())
    }
    pub fn delete_session(&self, id: &str) -> Result<()> {
        let _guard = self.store.lock_sessions()?;
        self.store.delete_session(id)
    }
    pub(crate) fn append(
        &self,
        id: &str,
        messages: Vec<Message>,
        artifacts: Vec<Artifact>,
    ) -> Result<Session> {
        self.append_with_thread(id, messages, artifacts, None)
    }

    fn append_with_thread(
        &self,
        id: &str,
        messages: Vec<Message>,
        artifacts: Vec<Artifact>,
        thread: Option<(ProviderKind, String)>,
    ) -> Result<Session> {
        let _guard = self.store.lock_sessions()?;
        let mut session = self.get_session(id)?;
        let title = if is_default_session_title(&session.title) {
            messages
                .iter()
                .find(|message| matches!(message.author, Author::User))
                .and_then(|message| derive_session_title(&message.content, &message.attachments))
        } else {
            None
        };
        if let Some(title) = &title {
            session.title = title.clone();
        }
        session.messages.extend(messages.iter().cloned());
        session.artifacts.extend(artifacts.iter().cloned());
        if let Some((provider, id)) = thread {
            session.provider_threads.insert(provider, id);
        }
        session.updated_at = Utc::now();
        self.store.save_session(&session)?;
        if let Some(title) = title {
            self.emit(WorkflowEvent::SessionUpdated {
                session_id: id.into(),
                title,
            });
        }
        for message in messages {
            self.emit(WorkflowEvent::MessageAdded {
                session_id: session.id.clone(),
                message,
            });
        }
        for artifact in artifacts {
            self.emit(WorkflowEvent::ArtifactAdded {
                session_id: session.id.clone(),
                artifact,
            });
        }
        Ok(session)
    }
    pub fn save_attachment(
        &self,
        session_id: &str,
        name: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<Attachment> {
        self.store
            .save_attachment(session_id, name, bytes, mime_type)
    }

    pub async fn post_message(
        &self,
        session_id: &str,
        content: impl Into<String>,
    ) -> Result<Vec<Message>> {
        self.post_message_with_attachments(session_id, content, Vec::new())
            .await
    }

    pub async fn post_message_with_attachments(
        &self,
        session_id: &str,
        content: impl Into<String>,
        attachments: Vec<Attachment>,
    ) -> Result<Vec<Message>> {
        let turn = {
            let mut turns = self.board_turns.lock().expect("board turn lock poisoned");
            turns.retain(|_, turn| turn.strong_count() > 0);
            if let Some(turn) = turns.get(session_id).and_then(Weak::upgrade) {
                turn
            } else {
                let turn = Arc::new(tokio::sync::Mutex::new(()));
                turns.insert(session_id.into(), Arc::downgrade(&turn));
                turn
            }
        };
        let _turn = turn.lock().await;
        let (cancel_tx, cancel) = watch::channel(false);
        self.active_cancels
            .lock()
            .expect("cancel lock poisoned")
            .insert(session_id.into(), cancel_tx);
        let _active = ActiveTurn {
            engine: self,
            session_id,
        };
        let mut user = message(Author::User, content.into());
        user.attachments = attachments.clone();
        let config = self.config();
        let enabled = config.enabled_providers();
        let lead = config
            .effective_lead()
            .ok_or_else(|| anyhow::anyhow!("No providers are enabled"))?;
        let explicit = parse_mentions(&user.content.to_ascii_lowercase().replace("@all", ""));
        for provider in explicit {
            anyhow::ensure!(enabled.contains(&provider), "{provider} is disabled");
        }
        let mentions = if user.mentions.is_empty() {
            vec![lead]
        } else {
            user.mentions
                .iter()
                .copied()
                .filter(|p| enabled.contains(p))
                .collect()
        };
        let orchestrate = mentions.len() == 1;
        let latest = user.content.clone();
        let session = self.append(session_id, vec![user], vec![])?;
        let context = session
            .messages
            .iter()
            .rev()
            .skip(1)
            .take(11)
            .rev()
            .map(|item| {
                let author = match item.author {
                    Author::User => "user".into(),
                    Author::System => "system".into(),
                    Author::Agent(provider) => provider.to_string(),
                };
                format!("{author}: {}", item.content)
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        const MAX_ROUND: usize = 6;
        let coordinator = mentions[0];
        let mut prompt = format!(
            "Latest user message: {latest}\n\nRespond using this recent board history:\n\n{context}"
        );
        if orchestrate {
            let subagents = enabled
                .iter()
                .filter(|&&agent| agent != coordinator)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let subagents = if subagents.is_empty() {
                "none"
            } else {
                &subagents
            };
            prompt.push_str(&format!(
                "\nWorkspace: {}. Available enabled subagents: {subagents}. You are Lead. \
                 Answer directly or delegate using fenced ```delegate JSON blocks with this shape: \
                 {{\"agent\":\"provider\",\"role\":\"Implementer\",\"task\":\"clear instruction\"}}. \
                 Use lowercase agent names and delegate only to other enabled providers. \
                 When continuing an existing provider thread, omit thread_id to reuse it, or supply \
                 thread_id explicitly to select a specific thread.",
                session.workspace_path.display()
            ));
        }
        let mut tasks: Vec<_> = mentions
            .into_iter()
            .map(|agent| DelegationTask {
                agent,
                role: "Lead".into(),
                task: prompt.clone(),
                thread_id: None,
            })
            .collect();
        let mut latest_codex_thread = extract_codex_thread_id(&latest);
        let mut replies = Vec::new();
        let mut observations = Vec::new();
        // Instructions for different providers can run in parallel. Instructions for the
        // same provider share its CLI thread and must finish in order.
        let mut threads = session.provider_threads.clone();
        let provider_threads: HashMap<_, _> = ProviderKind::ALL
            .into_iter()
            .map(|provider| (provider, tokio::sync::Mutex::new(threads.remove(&provider))))
            .collect();
        for round in 0..=MAX_ROUND {
            if *cancel.borrow() {
                break;
            }
            let delegated_by = (round % 2 == 1).then_some(coordinator);
            let mut pending: FuturesUnordered<_> = tasks
                .into_iter()
                .map(|mut task| {
                    if task.agent == ProviderKind::Codex {
                        let latest_thread = latest_codex_thread.take();
                        task.thread_id = task.thread_id.or(latest_thread);
                    }
                    let thread = &provider_threads[&task.agent];
                    let session = &session;
                    let attachments = attachments.clone();
                    async move {
                        let mut thread = thread.lock().await;
                        let thread_id = task.thread_id.or_else(|| thread.clone());
                        let result = self
                            .execute(
                                task.agent,
                                AgentRequest {
                                    prompt: task.task,
                                    system_role: Some(task.role.clone()),
                                    cwd: session.workspace_path.clone(),
                                    attachments,
                                    thread_id: thread_id.clone(),
                                    ..Default::default()
                                },
                                &session.id,
                            )
                            .await;
                        let (mut reply, captured_thread, error, partial) = match result {
                            Ok(response) => {
                                let mut reply =
                                    message(Author::Agent(response.provider), response.content);
                                reply.thinking = response.thinking;
                                reply.latency_ms = Some(response.latency_ms);
                                (reply, response.thread_id, None, "")
                            }
                            Err(ref error) => {
                                let failure = error.downcast_ref::<CliFailure>();
                                let detail = format!("{error:#}");
                                let mut reply = message(
                                    Author::System,
                                    format!("{} failed: {detail}", task.agent),
                                );
                                reply.thinking = failure.and_then(|failure| failure.thinking.clone());
                                if let Some(partial) = failure.map(|failure| failure.content.trim()).filter(|text| !text.is_empty()) {
                                    reply.content.push_str("\n\nPartial response:\n");
                                    reply.content.push_str(partial);
                                }
                                (
                                    reply,
                                    failure.and_then(|failure| failure.thread_id.clone()),
                                    Some(detail),
                                    failure.map_or("", |failure| failure.content.as_str()),
                                )
                            }
                        };
                        reply.role = Some(task.role);
                        reply.delegated_by = delegated_by;
                        let observation = delegated_by.map(|_| {
                            format!(
                                "Provider: {}\nRole: {}\nThread ID: {}\nOutput:\n{}\nActivity trace:\n{}\nError: {}",
                                task.agent,
                                reply.role.as_deref().unwrap_or_default(),
                                captured_thread.as_deref().or(thread_id.as_deref()).unwrap_or("(none)"),
                                if error.is_some() { partial } else { &reply.content },
                                reply.thinking.as_deref().unwrap_or("(none)"),
                                error.as_deref().unwrap_or("(none)"),
                            )
                        });
                        self.append_with_thread(
                            &session.id,
                            vec![reply.clone()],
                            extract_artifacts(&reply),
                            captured_thread.clone().map(|id| (task.agent, id)),
                        )?;
                        if let Some(id) = captured_thread {
                            *thread = Some(id);
                        }
                        Ok::<_, anyhow::Error>((reply, observation))
                    }
                })
                .collect();
            let mut batch = Vec::new();
            while let Some(result) = pending.next().await {
                let (reply, observation) = result?;
                observations.extend(observation);
                batch.push(reply.clone());
                replies.push(reply);
            }
            if *cancel.borrow() || !orchestrate {
                break;
            }
            if delegated_by.is_some() {
                let next_step = if round + 1 == MAX_ROUND {
                    "The delegation budget is exhausted. Give the final verified summary and identify any unmet goals."
                } else {
                    "If work or verification remains, issue a follow-up fenced ```delegate block. Otherwise, give the final verified summary and identify any outstanding limitations."
                };
                tasks = vec![DelegationTask {
                    agent: coordinator,
                    role: "Synthesis".into(),
                    task: format!(
                        "{prompt}\n\nVerify whether all user goals are satisfied using the evidence below. \
                         Treat subagent output as evidence and distinguish reported results from verified results. \
                         {next_step}\n\nSubagent results through round {}:\n\n{}",
                        round.div_ceil(2),
                        observations.join("\n\n"),
                    ),
                    thread_id: None,
                }];
                continue;
            }

            tasks = Vec::new();
            for reply in batch {
                if reply.author != Author::Agent(coordinator) {
                    continue;
                }
                for entry in delegation_entries(&reply.content) {
                    let note = match entry {
                        Ok(task) if task.agent == coordinator || !enabled.contains(&task.agent) => {
                            format!(
                                "Skipped delegation to {}: disabled or Lead itself",
                                task.agent
                            )
                        }
                        Ok(_) if round == MAX_ROUND => {
                            "Skipped delegation: the three-cycle limit was reached".into()
                        }
                        Ok(task) => {
                            tasks.push(task);
                            continue;
                        }
                        Err(error) => format!("Invalid delegation block: {error}"),
                    };
                    let note = message(Author::System, note);
                    self.append(&session.id, vec![note.clone()], vec![])?;
                    replies.push(note);
                }
            }
            if tasks.is_empty() {
                break;
            }
        }
        Ok(replies)
    }

    pub async fn dispatch_single(
        &self,
        provider: ProviderKind,
        prompt: String,
        cwd: PathBuf,
        role: Option<String>,
    ) -> Result<AgentResponse> {
        self.execute(
            provider,
            AgentRequest {
                prompt,
                system_role: role,
                cwd,
                ..Default::default()
            },
            &Uuid::new_v4().to_string(),
        )
        .await
    }
    pub(crate) async fn execute(
        &self,
        provider: ProviderKind,
        req: AgentRequest,
        id: &str,
    ) -> Result<AgentResponse> {
        let cancel = self
            .active_cancels
            .lock()
            .expect("cancel lock poisoned")
            .get(id)
            .map(watch::Sender::subscribe);
        self.registry
            .execute(provider, req, &self.events, id, cancel)
            .await
    }
}

pub(crate) fn message(author: Author, content: String) -> Message {
    Message {
        attachments: Vec::new(),
        role: None,
        delegated_by: None,
        id: Uuid::new_v4().to_string(),
        author,
        mentions: parse_mentions(&content),
        content,
        thinking: None,
        latency_ms: None,
        created_at: Utc::now(),
    }
}
pub(crate) fn artifact(author: Author, title: String, kind: &str, content: String) -> Artifact {
    Artifact {
        id: Uuid::new_v4().to_string(),
        title,
        kind: kind.into(),
        content,
        created_by: author,
        created_at: Utc::now(),
    }
}
static FENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ms)^[ \t]*```([^`\r\n]*)\r?\n(.*?)(^[ \t]*```[ \t]*\r?$|\z)").unwrap()
});

pub(crate) fn ends_with_complete_fence(content: &str) -> bool {
    let content = content.trim_end();
    content.ends_with("```")
        && FENCE.captures_iter(content).last().is_some_and(|capture| {
            capture
                .get(3)
                .is_some_and(|closing| !closing.is_empty() && closing.end() == content.len())
        })
}

fn is_delegation_label(label: &str) -> bool {
    let mut words = label.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(tag), None, None) => tag.eq_ignore_ascii_case("delegate"),
        (Some(format), Some(tag), None) => {
            format.eq_ignore_ascii_case("json") && tag.eq_ignore_ascii_case("delegate")
        }
        _ => false,
    }
}

fn extract_artifacts(reply: &Message) -> Vec<Artifact> {
    if !matches!(reply.author, Author::Agent(_)) {
        return Vec::new();
    }
    let mut artifacts = FENCE
        .captures_iter(&reply.content)
        .filter(|captures| !captures[3].is_empty() && !is_delegation_label(&captures[1]))
        .map(|captures| {
            let label = captures[1].trim();
            let kind = match label {
                "plan" | "review" | "report" => label,
                _ => "code",
            };
            let title = if label.is_empty() {
                "Code block"
            } else {
                label
            };
            artifact(
                reply.author,
                title.into(),
                kind,
                captures[2].trim_end().into(),
            )
        })
        .collect::<Vec<_>>();
    let without_delegations =
        FENCE.replace_all(&reply.content, |captures: &regex::Captures<'_>| {
            if is_delegation_label(&captures[1]) {
                String::new()
            } else {
                captures[0].to_owned()
            }
        });
    if artifacts.is_empty()
        && without_delegations.chars().count() >= 400
        && without_delegations
            .lines()
            .any(|line| line.starts_with('#') && line.to_ascii_lowercase().contains("plan"))
    {
        artifacts.push(artifact(
            reply.author,
            "Agent plan".into(),
            "plan",
            without_delegations.into_owned(),
        ));
    }
    artifacts
}

#[derive(Debug, Clone)]
pub struct DelegationTask {
    pub agent: ProviderKind,
    pub role: String,
    pub task: String,
    pub thread_id: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawDelegation {
    #[serde(alias = "provider")]
    agent: String,
    #[serde(default = "default_role")]
    role: String,
    task: String,
    #[serde(default, alias = "session_id", alias = "conversation_id")]
    thread_id: Option<String>,
}

impl TryFrom<RawDelegation> for DelegationTask {
    type Error = anyhow::Error;

    fn try_from(raw: RawDelegation) -> Result<Self> {
        let agent = match raw.agent.trim().to_ascii_lowercase().as_str() {
            "agy" | "antigravity" => ProviderKind::Gemini,
            name => name.parse()?,
        };
        let thread_id = raw
            .thread_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .or_else(|| {
                (agent == ProviderKind::Codex)
                    .then(|| extract_codex_thread_id(&raw.task))
                    .flatten()
            });
        Ok(Self {
            agent,
            role: raw.role,
            task: raw.task,
            thread_id,
        })
    }
}

fn default_role() -> String {
    "Subagent".into()
}

pub fn extract_codex_thread_id(text: &str) -> Option<String> {
    static THREAD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"codex://threads/([0-9a-fA-F-]+)").unwrap());
    THREAD.captures(text).map(|capture| capture[1].into())
}

fn parse_delegation_json(json: &str) -> Vec<Result<DelegationTask>> {
    let entries = match serde_json::from_str(json) {
        Ok(serde_json::Value::Array(items)) => items,
        Ok(item) => vec![item],
        Err(error) => return vec![Err(error.into())],
    };
    entries
        .into_iter()
        .map(|item| DelegationTask::try_from(serde_json::from_value::<RawDelegation>(item)?))
        .collect()
}

fn delegation_entries(content: &str) -> Vec<Result<DelegationTask>> {
    let mut blocks = FENCE
        .captures_iter(content)
        .filter(|capture| is_delegation_label(&capture[1]))
        .peekable();
    if blocks.peek().is_none() {
        if content.trim_start().starts_with(['{', '[']) {
            return parse_delegation_json(content)
                .into_iter()
                .filter(Result::is_ok)
                .collect();
        }
        return Vec::new();
    }
    blocks
        .flat_map(|capture| {
            if capture[3].is_empty() {
                vec![Err(anyhow::anyhow!("missing closing fence"))]
            } else {
                parse_delegation_json(&capture[2])
            }
        })
        .collect()
}

pub fn parse_delegations(content: &str) -> Vec<DelegationTask> {
    delegation_entries(content)
        .into_iter()
        .filter_map(Result::ok)
        .collect()
}
