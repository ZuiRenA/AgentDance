use crate::{
    config::AppConfig,
    models::*,
    providers::{AgentRequest, AgentResponse, ProviderRegistry},
    store::Store,
};
use anyhow::Result;
use chrono::Utc;
use futures::stream::{FuturesUnordered, StreamExt};
use regex::Regex;
use std::{path::PathBuf, sync::LazyLock};
use tokio::sync::broadcast;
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
}
impl AgentEngine {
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
        let mut prompt = format!(
            "Latest user message: {latest}\n\nRespond using this recent board history:\n\n{context}"
        );
        if orchestrate {
            prompt.push_str(&format!("\nWorkspace: {}. Available enabled subagents: {:?}. You are Lead. Answer directly or delegate using fenced ```delegate JSON blocks: {{\"agent\":\"provider\",\"role\":\"Implementer\",\"task\":\"clear instruction\"}}. Only delegate to other enabled providers.", session.workspace_path.display(), enabled));
        }
        let mut tasks: Vec<_> = mentions
            .into_iter()
            .map(|agent| DelegationTask {
                agent,
                role: "Lead".into(),
                task: prompt.clone(),
            })
            .collect();
        let mut replies = Vec::new();
        let mut parent = None;
        let mut coordinator = lead;
        for round in 0..=4 {
            let mut pending: FuturesUnordered<_> = tasks
                .into_iter()
                .map(|task| {
                    let cwd = session.workspace_path.clone();
                    let id = &session.id;
                    let attachments = attachments.clone();
                    async move {
                        let result = self
                            .execute(
                                task.agent,
                                AgentRequest {
                                    prompt: task.task.clone(),
                                    system_role: Some(task.role.clone()),
                                    cwd,
                                    attachments,
                                    ..Default::default()
                                },
                                id,
                            )
                            .await;
                        (task, result)
                    }
                })
                .collect();
            let mut batch = Vec::new();
            while let Some((task, response)) = pending.next().await {
                let reply = match response {
                    Ok(response) => {
                        let mut reply = message(Author::Agent(response.provider), response.content);
                        reply.thinking = response.thinking;
                        reply.latency_ms = Some(response.latency_ms);
                        reply.role = Some(task.role);
                        reply.delegated_by = parent;
                        reply
                    }
                    Err(error) => {
                        message(Author::System, format!("{} failed: {error:#}", task.agent))
                    }
                };
                self.append(&session.id, vec![reply.clone()], extract_artifacts(&reply))?;
                batch.push(reply.clone());
                replies.push(reply);
            }
            if !orchestrate {
                break;
            }
            if round % 2 == 1 {
                tasks = vec![DelegationTask { agent: coordinator, role: "Synthesis".into(), task: format!("{prompt}\nSynthesize and verify these subagent results. Delegate again only if necessary:\n{}", batch.iter().map(|m| format!("{:?}: {}", m.author, m.content)).collect::<Vec<_>>().join("\n")) }];
                parent = None;
            } else {
                if round == 4 {
                    break;
                }
                tasks = Vec::new();
                for reply in batch {
                    if let Author::Agent(agent) = reply.author {
                        coordinator = agent;
                    }
                    for task in parse_delegations(&reply.content) {
                        if task.agent == coordinator || !enabled.contains(&task.agent) {
                            let note = message(
                                Author::System,
                                format!(
                                    "Skipped delegation to {}: disabled or Lead itself",
                                    task.agent
                                ),
                            );
                            self.append(&session.id, vec![note.clone()], vec![])?;
                            replies.push(note);
                        } else {
                            tasks.push(task);
                        }
                    }
                }
                if tasks.is_empty() {
                    break;
                }
                parent = Some(coordinator);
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
        self.registry.execute(provider, req, &self.events, id).await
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
fn extract_artifacts(reply: &Message) -> Vec<Artifact> {
    static FENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?ms)^ {0,3}```([^`\r\n]*)\r?\n(.*?)^ {0,3}```[ \t]*\r?$").unwrap()
    });
    let mut artifacts = FENCE
        .captures_iter(&reply.content)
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
    if artifacts.is_empty()
        && reply.content.chars().count() >= 400
        && reply
            .content
            .lines()
            .any(|line| line.starts_with('#') && line.to_ascii_lowercase().contains("plan"))
    {
        artifacts.push(artifact(
            reply.author,
            "Agent plan".into(),
            "plan",
            reply.content.clone(),
        ));
    }
    artifacts
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DelegationTask {
    #[serde(alias = "provider")]
    pub agent: ProviderKind,
    #[serde(default = "default_role")]
    pub role: String,
    pub task: String,
}
fn default_role() -> String {
    "Subagent".into()
}
pub fn parse_delegations(content: &str) -> Vec<DelegationTask> {
    static BLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?ms)^ *```(?:delegate|json delegate)[ \t]*\r?\n(.*?)^ *```[ \t]*\r?$")
            .unwrap()
    });
    BLOCK
        .captures_iter(content)
        .flat_map(|c| {
            serde_json::from_str::<Vec<DelegationTask>>(&c[1])
                .or_else(|_| serde_json::from_str::<DelegationTask>(&c[1]).map(|t| vec![t]))
                .unwrap_or_default()
        })
        .collect()
}
