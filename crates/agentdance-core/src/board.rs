use crate::{
    config::AppConfig,
    models::*,
    power::{SleepGuard, SleepInhibitor},
    providers::{AgentRequest, AgentResponse, CliFailure, ProviderRegistry},
    store::Store,
};
use anyhow::Result;
use chrono::Utc;
use futures::stream::{FuturesUnordered, StreamExt};
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

pub fn parse_mentions(text: &str) -> Vec<ProviderKind> {
    static MENTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(^|[^\w@])@(gemini|codex|claude|all)\b").unwrap());
    let mut result = Vec::new();
    for captures in MENTION.captures_iter(text) {
        let full = captures.get(0).unwrap();
        let mut after = text[full.end()..].chars();
        if match after.next() {
            Some('/' | '\\' | '-' | '_') => true,
            Some('.') => after.next().is_some_and(|c| c.is_ascii_alphanumeric()),
            _ => false,
        } {
            continue;
        }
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

pub fn parse_skill_invocations(text: &str) -> Vec<String> {
    static SKILL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|\s)/skill:([^\s,;，；]+)").unwrap());
    let mut result = Vec::new();
    for captures in SKILL.captures_iter(text) {
        let name = captures[1].trim();
        if !name.is_empty() && !result.iter().any(|s: &String| s.eq_ignore_ascii_case(name)) {
            result.push(name.to_owned());
        }
    }
    result
}

pub fn parse_shared_session_ids(text: &str) -> Vec<String> {
    static SHARED_SESSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:agentdance://session/|(?:\b|@)session:)([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})",
        )
        .unwrap()
    });
    let mut result = Vec::new();
    for captures in SHARED_SESSION.captures_iter(text) {
        if let Ok(uuid) = Uuid::parse_str(&captures[1]) {
            let normalized = uuid.to_string();
            if !result.contains(&normalized) {
                result.push(normalized);
                if result.len() >= 3 {
                    break;
                }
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
    static SLASH_CMD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|\s)/(?:skill:[^\s,;，；]+|compa(?:ct|t))\b").unwrap());
    static SESSION_LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\[([^\]]*)\]\(agentdance://session/[0-9a-f-]+\)|(?:agentdance://session/|(?:\b|@)session:)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
        )
        .unwrap()
    });
    static FILE_MENTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|\s)@([^\s,;，；]+/[^\s,;，；]+)").unwrap());

    let stripped = MENTION.replace_all(content, "$1");
    let stripped = SLASH_CMD.replace_all(&stripped, " ");
    let stripped = SESSION_LINK.replace_all(&stripped, "$1");

    // If the prompt has file mentions like `@src/foo/bar.ts 请修这个`, strip them when
    // descriptive text remains; otherwise keep the file basename.
    let without_files = FILE_MENTION.replace_all(&stripped, " ");
    let base_text = if without_files.trim().is_empty() {
        FILE_MENTION
            .captures(&stripped)
            .and_then(|c| c.get(1))
            .map(|m| {
                let raw = m.as_str();
                raw.rsplit(['/', '\\']).next().unwrap_or(raw).to_owned()
            })
            .unwrap_or_else(|| stripped.into_owned())
    } else {
        without_files.into_owned()
    };

    let collapsed = base_text
        .trim_start_matches(|ch: char| ch.is_whitespace() || "#-*>`".contains(ch))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let cleaned = strip_conversational_prefix(&collapsed);
    let title = if cleaned.is_empty() {
        collapsed
    } else {
        cleaned.to_owned()
    };

    let title = if title.is_empty() {
        attachments.first()?.name.trim().to_owned()
    } else {
        title
    };
    if title.is_empty() {
        return None;
    }
    Some(truncate_title(&title, 28))
}

fn strip_conversational_prefix(text: &str) -> &str {
    const ZH_PREFIXES: &[&str] = &[
        "请问一下",
        "我想问一下",
        "我想问下",
        "问一下",
        "问下",
        "请问",
        "麻烦帮我",
        "请帮我",
        "可以帮我",
        "能不能帮我",
        "能否帮我",
        "帮我看一下",
        "帮我看下",
        "帮我",
        "麻烦",
        "帮忙",
        "看一下",
        "看下",
        "能不能",
        "能否",
        "可以",
    ];
    const EN_PREFIXES: &[&str] = &[
        "please help me ",
        "could you please ",
        "can you please ",
        "would you please ",
        "could you ",
        "can you ",
        "would you ",
        "help me ",
        "please ",
    ];

    let mut current = text.trim();
    for _ in 0..2 {
        let before = current;
        let mut matched = false;
        for prefix in ZH_PREFIXES {
            if let Some(rest) = current.strip_prefix(prefix) {
                let trimmed = rest.trim_start_matches(|ch: char| {
                    ch.is_whitespace() || "，,:：、-—".contains(ch)
                });
                if !trimmed.is_empty() {
                    current = trimmed;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            let lower = current.to_ascii_lowercase();
            for prefix in EN_PREFIXES {
                if lower.starts_with(prefix) && current.is_char_boundary(prefix.len()) {
                    let trimmed = current[prefix.len()..].trim_start_matches(|ch: char| {
                        ch.is_whitespace() || ",:-—".contains(ch)
                    });
                    if !trimmed.is_empty() {
                        current = trimmed;
                        break;
                    }
                }
            }
        }
        if current == before {
            break;
        }
    }
    current
}

fn truncate_title(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

pub fn sanitize_ai_session_title(raw: &str) -> Option<String> {
    const LABEL_PREFIXES: &[&str] = &[
        "会话标题：",
        "会话标题:",
        "标题：",
        "标题:",
        "session title:",
        "title:",
    ];
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            continue;
        }
        let mut candidate = trimmed
            .trim_start_matches(|ch: char| ch.is_whitespace() || "#-*>`•".contains(ch))
            .trim();
        let lower = candidate.to_ascii_lowercase();
        for prefix in LABEL_PREFIXES {
            if lower.starts_with(prefix) && candidate.is_char_boundary(prefix.len()) {
                candidate = candidate[prefix.len()..].trim();
                break;
            }
        }
        let candidate = candidate
            .trim_end_matches(|ch: char| "。.！!？?；;：:".contains(ch) || ch.is_whitespace())
            .trim_matches(|ch: char| {
                "\"'`「」『』《》“”‘’【】".contains(ch) || ch.is_whitespace()
            })
            .trim_end_matches(|ch: char| "。.！!？?；;：:".contains(ch) || ch.is_whitespace())
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if candidate.is_empty() || is_default_session_title(&candidate) {
            continue;
        }
        return Some(truncate_title(&candidate, 32));
    }
    None
}

fn should_auto_ai_title(session: &Session) -> bool {
    let eligible_source = match session.title_source {
        TitleSource::Heuristic => true,
        TitleSource::Default => is_default_session_title(&session.title),
        TitleSource::Ai | TitleSource::Manual => false,
    };
    if !eligible_source {
        return false;
    }
    let has_user = session
        .messages
        .iter()
        .any(|message| matches!(message.author, Author::User));
    let has_agent = session.messages.iter().any(|message| {
        matches!(message.author, Author::Agent(_)) && !message.content.trim().is_empty()
    });
    has_user && has_agent
}

fn build_title_prompt(session: &Session) -> Option<String> {
    let mut lines = Vec::new();
    let mut user_count = 0usize;
    let mut agent_count = 0usize;
    for message in &session.messages {
        match message.author {
            Author::User if user_count < 2 => {
                let text = message.content.trim();
                let mut entry = String::new();
                if !text.is_empty() {
                    entry.push_str(&truncate_title(text, 420));
                }
                if !message.attachments.is_empty() {
                    let names: Vec<&str> = message
                        .attachments
                        .iter()
                        .take(3)
                        .map(|a| a.name.as_str())
                        .collect();
                    if !entry.is_empty() {
                        entry.push(' ');
                    }
                    entry.push_str(&format!("[Attachments: {}]", names.join(", ")));
                }
                if !entry.is_empty() {
                    lines.push(format!("User: {entry}"));
                    user_count += 1;
                }
            }
            Author::Agent(_) if agent_count < 2 => {
                let text = message.content.trim();
                if !text.is_empty() {
                    lines.push(format!("Assistant: {}", truncate_title(text, 420)));
                    agent_count += 1;
                }
            }
            _ => {}
        }
        if user_count >= 2 && agent_count >= 2 {
            break;
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "Generate a concise, searchable topic title for this coding/AI session.\n\
         Rules:\n\
         - Output ONLY the title on a single line (no quotes, no prefix, no markdown, no trailing period).\n\
         - Match the user's primary language: 6-14 Chinese characters for Chinese, or 3-6 words for English.\n\
         - Focus on the concrete feature, bug, or topic (skip greetings or filler words).\n\n\
         Conversation:\n{}",
        lines.join("\n\n")
    ))
}

struct SessionRunControl {
    cancel_tx: watch::Sender<bool>,
    accepts_steers: bool,
    stop_requested: bool,
    interrupt_for_steer: bool,
    promoted_steer_id: Option<String>,
    pending_steers: Vec<PendingSteer>,
}

#[derive(Debug, Clone, Default)]
struct SidechatStreamCursor {
    thinking_len: usize,
    text_len: usize,
}

#[derive(Debug, Clone, Default)]
struct SidechatSyncCursor {
    thread_id: String,
    synced_main_msg_id: Option<String>,
    synced_main_count: usize,
    streams: HashMap<ProviderKind, SidechatStreamCursor>,
}

pub struct AgentEngine {
    store: Store,
    registry: ProviderRegistry,
    events: broadcast::Sender<WorkflowEvent>,
    active_runs: Mutex<HashMap<String, SessionRunControl>>,
    bg_compact_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    bg_title_tasks: Mutex<HashSet<String>>,
    board_turns: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    sidechat_cursors: Mutex<HashMap<(String, ProviderKind), SidechatSyncCursor>>,
    sleep_inhibitor: SleepInhibitor,
}
pub(crate) struct ActiveTurn<'a> {
    engine: &'a AgentEngine,
    session_id: &'a str,
}
impl Drop for ActiveTurn<'_> {
    fn drop(&mut self) {
        let had_pending = self
            .engine
            .active_runs
            .lock()
            .expect("run lock poisoned")
            .remove(self.session_id)
            .is_some_and(|control| !control.pending_steers.is_empty());
        if had_pending {
            self.engine.emit(WorkflowEvent::SteerQueueUpdated {
                session_id: self.session_id.into(),
                pending: Vec::new(),
            });
        }
    }
}
struct ActiveBgCompact<'a> {
    engine: &'a AgentEngine,
    session_id: &'a str,
}
impl Drop for ActiveBgCompact<'_> {
    fn drop(&mut self) {
        self.engine
            .bg_compact_cancels
            .lock()
            .expect("bg compact lock poisoned")
            .remove(self.session_id);
    }
}
impl AgentEngine {
    pub(crate) fn preempt_auto_compact(&self, session_id: &str) -> bool {
        self.bg_compact_cancels
            .lock()
            .expect("bg compact lock poisoned")
            .get(session_id)
            .is_some_and(|sender| sender.send(true).is_ok())
    }
    pub(crate) fn register_session_run<'a>(
        &'a self,
        session_id: &'a str,
        accepts_steers: bool,
    ) -> (watch::Receiver<bool>, ActiveTurn<'a>) {
        let (cancel_tx, cancel) = watch::channel(false);
        self.active_runs
            .lock()
            .expect("run lock poisoned")
            .insert(
                session_id.into(),
                SessionRunControl {
                    cancel_tx,
                    accepts_steers,
                    stop_requested: false,
                    interrupt_for_steer: false,
                    promoted_steer_id: None,
                    pending_steers: Vec::new(),
                },
            );
        (
            cancel,
            ActiveTurn {
                engine: self,
                session_id,
            },
        )
    }
    pub fn cancel_session(&self, session_id: &str) -> bool {
        let (fg, cleared_pending) = {
            let mut runs = self.active_runs.lock().expect("run lock poisoned");
            if let Some(control) = runs.get_mut(session_id) {
                control.stop_requested = true;
                control.interrupt_for_steer = false;
                control.promoted_steer_id = None;
                let had_pending = !control.pending_steers.is_empty();
                control.pending_steers.clear();
                (control.cancel_tx.send(true).is_ok(), had_pending)
            } else {
                (false, false)
            }
        };
        if cleared_pending {
            self.emit(WorkflowEvent::SteerQueueUpdated {
                session_id: session_id.into(),
                pending: Vec::new(),
            });
        }
        let bg = self.preempt_auto_compact(session_id);
        fg || bg
    }
    pub fn steer_session(
        &self,
        session_id: &str,
        content: impl Into<String>,
        attachments: Vec<Attachment>,
        interrupt_now: bool,
    ) -> Result<SteerResult> {
        let content = content.into();
        anyhow::ensure!(
            !content.trim().is_empty() || !attachments.is_empty(),
            "steering message must not be empty"
        );
        let config = self.config();
        let enabled = config.enabled_providers();
        let explicit = parse_mentions(&content.to_ascii_lowercase().replace("@all", ""));
        for provider in explicit {
            anyhow::ensure!(enabled.contains(&provider), "{provider} is disabled");
        }
        let (result, snapshot) = {
            let mut runs = self.active_runs.lock().expect("run lock poisoned");
            if let Some(control) = runs
                .get_mut(session_id)
                .filter(|c| c.accepts_steers && !c.stop_requested)
            {
                let steer = PendingSteer {
                    id: Uuid::new_v4().to_string(),
                    content,
                    attachments,
                    created_at: Utc::now(),
                };
                let id = steer.id.clone();
                control.pending_steers.push(steer);
                let snapshot = control.pending_steers.clone();
                if interrupt_now {
                    control.promoted_steer_id = Some(id.clone());
                    control.interrupt_for_steer = true;
                    let _ = control.cancel_tx.send(true);
                }
                (SteerResult::Queued { id }, Some(snapshot))
            } else {
                (SteerResult::NotRunning, None)
            }
        };
        if let Some(pending) = snapshot {
            self.emit(WorkflowEvent::SteerQueueUpdated {
                session_id: session_id.into(),
                pending,
            });
        }
        Ok(result)
    }
    pub fn promote_pending_steers(&self, session_id: &str, steer_id: Option<&str>) -> bool {
        let mut runs = self.active_runs.lock().expect("run lock poisoned");
        let Some(control) = runs
            .get_mut(session_id)
            .filter(|c| c.accepts_steers && !c.stop_requested && !c.pending_steers.is_empty())
        else {
            return false;
        };
        if let Some(target_id) = steer_id {
            if !control.pending_steers.iter().any(|item| item.id == target_id) {
                return false;
            }
            control.promoted_steer_id = Some(target_id.to_owned());
        } else {
            control.promoted_steer_id = None;
        }
        control.interrupt_for_steer = true;
        control.cancel_tx.send(true).is_ok()
    }
    pub fn remove_pending_steer(&self, session_id: &str, steer_id: &str) -> bool {
        let updated = {
            let mut runs = self.active_runs.lock().expect("run lock poisoned");
            let Some(control) = runs.get_mut(session_id) else {
                return false;
            };
            let before = control.pending_steers.len();
            control.pending_steers.retain(|item| item.id != steer_id);
            if control.promoted_steer_id.as_deref() == Some(steer_id) {
                control.promoted_steer_id = None;
            }
            (control.pending_steers.len() != before).then(|| control.pending_steers.clone())
        };
        if let Some(pending) = updated {
            self.emit(WorkflowEvent::SteerQueueUpdated {
                session_id: session_id.into(),
                pending,
            });
            true
        } else {
            false
        }
    }
    fn is_stop_requested(&self, session_id: &str) -> bool {
        self.active_runs
            .lock()
            .expect("run lock poisoned")
            .get(session_id)
            .is_some_and(|control| control.stop_requested)
    }
    fn is_steer_interrupt(&self, session_id: &str) -> bool {
        self.active_runs
            .lock()
            .expect("run lock poisoned")
            .get(session_id)
            .is_some_and(|control| control.interrupt_for_steer && !control.stop_requested)
    }
    fn take_next_steer(
        &self,
        session_id: &str,
    ) -> (Option<PendingSteer>, Option<watch::Receiver<bool>>) {
        let (steer, remaining, refreshed_cancel) = {
            let mut runs = self.active_runs.lock().expect("run lock poisoned");
            let Some(control) = runs
                .get_mut(session_id)
                .filter(|c| !c.stop_requested && !c.pending_steers.is_empty())
            else {
                return (None, None);
            };
            let target_idx = control
                .promoted_steer_id
                .take()
                .and_then(|id| control.pending_steers.iter().position(|item| item.id == id))
                .unwrap_or(0);
            let next = control.pending_steers.remove(target_idx);
            let remaining = control.pending_steers.clone();
            let was_interrupted = control.interrupt_for_steer || *control.cancel_tx.borrow();
            control.interrupt_for_steer = false;
            let refreshed = if was_interrupted {
                let (tx, rx) = watch::channel(false);
                control.cancel_tx = tx;
                Some(rx)
            } else {
                None
            };
            (Some(next), Some(remaining), refreshed)
        };
        if let Some(pending) = remaining {
            self.emit(WorkflowEvent::SteerQueueUpdated {
                session_id: session_id.into(),
                pending,
            });
        }
        (steer, refreshed_cancel)
    }
    pub fn from_env() -> Result<Self> {
        let store = Store::from_env()?;
        let config = store.load_config()?;
        Ok(Self::new(store, config))
    }
    pub fn new(store: Store, config: AppConfig) -> Self {
        let prevent_sleep = config.prevent_sleep_while_running;
        Self {
            store,
            registry: ProviderRegistry::new(config),
            events: broadcast::channel(256).0,
            board_turns: Mutex::default(),
            active_runs: Mutex::default(),
            bg_compact_cancels: Mutex::default(),
            bg_title_tasks: Mutex::default(),
            sidechat_cursors: Mutex::default(),
            sleep_inhibitor: SleepInhibitor::new(prevent_sleep),
        }
    }
    pub(crate) fn keep_awake(&self) -> SleepGuard<'_> {
        self.sleep_inhibitor.acquire()
    }
    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }
    pub fn config(&self) -> AppConfig {
        self.registry.config()
    }
    pub fn update_config(&self, config: AppConfig) -> Result<AppConfig> {
        let updated = self.registry.update_config(&self.store, config)?;
        self.sleep_inhibitor
            .set_enabled(updated.prevent_sleep_while_running);
        Ok(updated)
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

    pub fn general_workspace_dir(&self) -> Result<PathBuf> {
        self.store.general_workspace_dir()
    }

    pub fn create_session(
        &self,
        title: impl Into<String>,
        workspace_path: PathBuf,
    ) -> Result<Session> {
        let workspace_path = if workspace_path.as_os_str().is_empty() {
            self.store.general_workspace_dir()?
        } else {
            workspace_path
        };
        let now = Utc::now();
        let title = title.into();
        let title_source = if is_default_session_title(&title) {
            TitleSource::Default
        } else {
            TitleSource::Manual
        };
        let session = Session {
            id: Uuid::new_v4().to_string(),
            title,
            title_source,
            workspace_path,
            messages: Vec::new(),
            artifacts: Vec::new(),
            provider_threads: HashMap::new(),
            summary: None,
            compacted_message_count: 0,
            sidechat_messages: Vec::new(),
            sidechat_threads: HashMap::new(),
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
        session.title_source = TitleSource::Manual;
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
        if session.title_source == TitleSource::Default && is_default_session_title(&session.title)
        {
            if let Some(title) = derive_session_title(content, &[]) {
                session.title = title.clone();
                session.title_source = TitleSource::Heuristic;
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
        self.clear_sidechat_cursors(id);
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
        let title =
            if session.title_source == TitleSource::Default && is_default_session_title(&session.title) {
                messages
                    .iter()
                    .find(|message| matches!(message.author, Author::User))
                    .and_then(|message| derive_session_title(&message.content, &message.attachments))
            } else {
                None
            };
        if let Some(title) = &title {
            session.title = title.clone();
            session.title_source = TitleSource::Heuristic;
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

    fn clear_provider_thread(&self, id: &str, provider: ProviderKind) -> Result<()> {
        let _guard = self.store.lock_sessions()?;
        let mut session = self.get_session(id)?;
        if session.provider_threads.remove(&provider).is_some() {
            session.updated_at = Utc::now();
            self.store.save_session(&session)?;
        }
        Ok(())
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

    pub(crate) fn board_turn(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        {
            let mut turns = self.board_turns.lock().expect("board turn lock poisoned");
            turns.retain(|_, turn| turn.strong_count() > 0);
            if let Some(turn) = turns.get(session_id).and_then(Weak::upgrade) {
                turn
            } else {
                let turn = Arc::new(tokio::sync::Mutex::new(()));
                turns.insert(session_id.into(), Arc::downgrade(&turn));
                turn
            }
        }
    }

    pub async fn compact_session(&self, session_id: &str) -> Result<Session> {
        let preempted = self.preempt_auto_compact(session_id);
        let turn = self.board_turn(session_id);
        let _turn = if preempted {
            turn.lock().await
        } else {
            turn.try_lock()
                .map_err(|_| anyhow::anyhow!("Session is busy"))?
        };
        let (cancel_tx, cancel) = watch::channel(false);
        self.active_runs
            .lock()
            .expect("run lock poisoned")
            .insert(
                session_id.into(),
                SessionRunControl {
                    cancel_tx,
                    accepts_steers: false,
                    stop_requested: false,
                    interrupt_for_steer: false,
                    promoted_steer_id: None,
                    pending_steers: Vec::new(),
                },
            );
        let _active = ActiveTurn {
            engine: self,
            session_id,
        };
        let _awake = self.keep_awake();
        self.compact_session_inner(session_id, cancel, false)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Nothing to compact in this session yet"))
    }

    pub async fn auto_compact_if_needed(&self, session_id: &str) -> Result<Option<Session>> {
        let config = self.config();
        let session = self.get_session(session_id)?;
        if !should_auto_compact(&session, &config.auto_compact) {
            return Ok(None);
        }
        let turn = self.board_turn(session_id);
        let Ok(_turn) = turn.try_lock() else {
            return Ok(None);
        };
        let (cancel_tx, cancel) = watch::channel(false);
        self.bg_compact_cancels
            .lock()
            .expect("bg compact lock poisoned")
            .insert(session_id.into(), cancel_tx);
        let _active = ActiveBgCompact {
            engine: self,
            session_id,
        };
        let _awake = self.keep_awake();
        let session = self.get_session(session_id)?;
        if !should_auto_compact(&session, &self.config().auto_compact) {
            return Ok(None);
        }
        self.compact_session_inner(session_id, cancel, true).await
    }

    pub fn maybe_spawn_auto_compact(self: &Arc<Self>, session_id: String) {
        let config = self.config();
        if !config.auto_compact.enabled {
            return;
        }
        let Ok(session) = self.get_session(&session_id) else {
            return;
        };
        if !should_auto_compact(&session, &config.auto_compact) {
            return;
        }
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            let _ = engine.auto_compact_if_needed(&session_id).await;
        });
    }

    pub fn maybe_spawn_auto_title(self: &Arc<Self>, session_id: String) {
        let Ok(session) = self.get_session(&session_id) else {
            return;
        };
        if !should_auto_ai_title(&session) {
            return;
        }
        {
            let mut active = self
                .bg_title_tasks
                .lock()
                .expect("bg title lock poisoned");
            if !active.insert(session_id.clone()) {
                return;
            }
        }
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            let _ = engine.generate_session_title_inner(&session_id, true).await;
            engine
                .bg_title_tasks
                .lock()
                .expect("bg title lock poisoned")
                .remove(&session_id);
        });
    }

    pub async fn regenerate_session_title(&self, session_id: &str) -> Result<Session> {
        self.generate_session_title_inner(session_id, false)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Could not generate a title for this session"))
    }

    async fn generate_session_title_inner(
        &self,
        session_id: &str,
        automatic: bool,
    ) -> Result<Option<Session>> {
        let session = self.get_session(session_id)?;
        if automatic && !should_auto_ai_title(&session) {
            return Ok(None);
        }
        let Some(prompt) = build_title_prompt(&session) else {
            if automatic {
                return Ok(None);
            }
            anyhow::bail!("Session has no messages to summarize yet");
        };
        let config = self.config();
        let Some(provider) = config.effective_lead().or_else(|| {
            ProviderKind::ALL
                .into_iter()
                .find(|p| config.providers.get(p).is_some_and(|cfg| cfg.enabled))
        }) else {
            if automatic {
                return Ok(None);
            }
            anyhow::bail!("No enabled CLI provider available to generate title");
        };

        let response = tokio::time::timeout(
            Duration::from_secs(45),
            self.registry.execute(
                provider,
                AgentRequest {
                    prompt,
                    system_role: Some("TitleGenerator".into()),
                    cwd: session.workspace_path.clone(),
                    thread_id: None,
                    ..Default::default()
                },
                &broadcast::channel(1).0,
                session_id,
                None,
            ),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Title generation timed out"))??;

        let Some(title) = sanitize_ai_session_title(&response.content) else {
            return Ok(None);
        };

        let _guard = self.store.lock_sessions()?;
        let mut current = self.get_session(session_id)?;
        if automatic && matches!(current.title_source, TitleSource::Manual | TitleSource::Ai) {
            return Ok(None);
        }
        current.title = title.clone();
        current.title_source = TitleSource::Ai;
        current.updated_at = Utc::now();
        self.store.save_session(&current)?;
        self.emit(WorkflowEvent::SessionUpdated {
            session_id: session_id.into(),
            title,
        });
        Ok(Some(current))
    }

    async fn summarize_shared_board(
        &self,
        session: &Session,
        config: &AppConfig,
        end_index: usize,
        keep_tail: usize,
        cancel: watch::Receiver<bool>,
    ) -> Option<Result<(String, usize, Artifact, ProviderKind, u64)>> {
        let uncompacted_start = session.compacted_message_count.min(end_index);
        let uncompacted = &session.messages[uncompacted_start..end_index];
        let keep_tail = if uncompacted.len() > keep_tail {
            keep_tail
        } else {
            0
        };
        let to_compact = &uncompacted[..uncompacted.len().saturating_sub(keep_tail)];
        if *cancel.borrow() || to_compact.is_empty() {
            return None;
        }
        let lead = config.effective_lead()?;
        let mut sum_prompt = String::from(
            "Summarize the following shared multi-agent session history into a concise, \
             structured Markdown briefing for future turns. Preserve: (1) User goals & constraints, \
             (2) Key architectural/technical decisions, (3) Files modified or inspected, \
             (4) Current status & remaining open tasks. Be concise and factual.",
        );
        if let Some(prev) = session
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            sum_prompt.push_str("\n\nExisting session summary:\n");
            sum_prompt.push_str(prev);
        }
        let prompt = board_prompt(&sum_prompt, None, to_compact, "");
        let result = self
            .registry
            .execute(
                lead,
                AgentRequest {
                    prompt,
                    system_role: Some("Compactor".into()),
                    cwd: session.workspace_path.clone(),
                    thread_id: None,
                    ..Default::default()
                },
                &broadcast::channel(1).0,
                &session.id,
                Some(cancel),
            )
            .await;
        match result {
            Ok(response) if !response.content.trim().is_empty() => {
                let summary_text = response.content.trim().to_owned();
                let compacted_up_to = uncompacted_start + to_compact.len();
                let summary_artifact = artifact(
                    Author::Agent(lead),
                    "Session summary".into(),
                    "report",
                    summary_text.clone(),
                );
                Some(Ok((
                    summary_text,
                    compacted_up_to,
                    summary_artifact,
                    lead,
                    response.latency_ms,
                )))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        }
    }

    async fn compact_session_inner(
        &self,
        session_id: &str,
        cancel: watch::Receiver<bool>,
        automatic: bool,
    ) -> Result<Option<Session>> {
        let session = self.get_session(session_id)?;
        let config = self.config();
        let mut summaries = Vec::new();
        let mut successes = 0;

        // Layer A: Native CLI thread compaction (agy / claude)
        for provider in config.enabled_providers() {
            let Some(id) = session
                .provider_threads
                .get(&provider)
                .filter(|id| !id.trim().is_empty())
            else {
                continue;
            };
            if provider == ProviderKind::Codex {
                if !automatic {
                    summaries.push("Codex manages native thread compaction automatically.".into());
                }
                continue;
            }
            if !supports_native_compact(provider, &config) {
                continue;
            }
            if *cancel.borrow() {
                if automatic {
                    return Ok(None);
                }
                break;
            }
            let result = self
                .registry
                .execute(
                    provider,
                    AgentRequest {
                        prompt: "/compact".into(),
                        thread_id: Some(id.clone()),
                        cwd: session.workspace_path.clone(),
                        ..Default::default()
                    },
                    &broadcast::channel(1).0,
                    session_id,
                    Some(cancel.clone()),
                )
                .await;
            match result {
                Ok(response) => {
                    successes += 1;
                    summaries.push(format!(
                        "Compacted native context for {provider} ({:.1} s)",
                        response.latency_ms as f64 / 1000.0
                    ));
                }
                Err(error) if !automatic => {
                    summaries.push(format!("Could not compact {provider}: {error:#}"))
                }
                Err(_) => {}
            }
        }

        if automatic && *cancel.borrow() {
            return Ok(None);
        }

        // Layer B: Shared-board rolling summary via Lead provider (preserves cross-model history)
        let mut updated_summary: Option<(String, usize, Artifact)> = None;
        if let Some(summary_result) = self
            .summarize_shared_board(&session, &config, session.messages.len(), 4, cancel.clone())
            .await
        {
            match summary_result {
                Ok((summary_text, compacted_up_to, summary_artifact, lead, latency_ms)) => {
                    successes += 1;
                    summaries.push(format!(
                        "Updated shared board summary via {lead} ({:.1} s, compacted {} messages)",
                        latency_ms as f64 / 1000.0,
                        compacted_up_to
                    ));
                    updated_summary = Some((summary_text, compacted_up_to, summary_artifact));
                }
                Err(error) if !automatic => {
                    if let Some(lead) = config.effective_lead() {
                        summaries.push(format!("Could not summarize board via {lead}: {error:#}"));
                    }
                }
                Err(_) => {}
            }
        }

        if automatic && (*cancel.borrow() || successes == 0) {
            return Ok(None);
        }

        if successes == 0 && !summaries.iter().any(|s| s.contains("Codex manages")) {
            anyhow::bail!(
                "{}",
                if summaries.is_empty() {
                    "Nothing to compact in this session yet".into()
                } else {
                    summaries.join("\n")
                }
            );
        }

        let mut artifacts = Vec::new();
        if let Some((summary_text, compacted_up_to, summary_artifact)) = updated_summary {
            {
                let _guard = self.store.lock_sessions()?;
                let mut current = self.get_session(session_id)?;
                current.summary = Some(summary_text);
                current.compacted_message_count = compacted_up_to;
                current.updated_at = Utc::now();
                self.store.save_session(&current)?;
            }
            artifacts.push(summary_artifact);
        }

        let note = if automatic {
            format!("Auto-compacted context:\n{}", summaries.join("\n"))
        } else {
            summaries.join("\n")
        };
        self.append(session_id, vec![message(Author::System, note)], artifacts)
            .map(Some)
    }

    async fn compact_shared_summary_for_recovery(
        &self,
        session_id: &str,
        cancel: watch::Receiver<bool>,
    ) {
        let Ok(session) = self.get_session(session_id) else {
            return;
        };
        let config = self.config();
        let end_index = session.messages.len().saturating_sub(1);
        let Some(Ok((summary_text, compacted_up_to, summary_artifact, _, _))) = self
            .summarize_shared_board(&session, &config, end_index, 2, cancel)
            .await
        else {
            return;
        };
        if let Ok(_guard) = self.store.lock_sessions() {
            if let Ok(mut current) = self.get_session(session_id) {
                current.summary = Some(summary_text);
                current.compacted_message_count =
                    current.compacted_message_count.max(compacted_up_to);
                current.artifacts.push(summary_artifact.clone());
                current.updated_at = Utc::now();
                if self.store.save_session(&current).is_ok() {
                    self.emit(WorkflowEvent::ArtifactAdded {
                        session_id: current.id,
                        artifact: summary_artifact,
                    });
                }
            }
        }
    }

    fn build_shared_session_context(
        &self,
        current_session_id: &str,
        text: &str,
    ) -> (String, Vec<PathBuf>) {
        let ids = parse_shared_session_ids(text);
        if ids.is_empty() {
            return (String::new(), Vec::new());
        }
        let mut sections = Vec::new();
        let mut extra_dirs = Vec::new();
        for id in ids {
            if id.eq_ignore_ascii_case(current_session_id) {
                continue;
            }
            let Ok(ref_session) = self.store.load_session(&id) else {
                continue;
            };
            let mut block = format!(
                "\n--- Shared Session Reference: {} ---\nSession ID: {}\nWorkspace: {}",
                ref_session.title,
                ref_session.id,
                ref_session.workspace_path.display()
            );
            if let Ok(path) = self.store.session_path(&ref_session.id) {
                block.push_str(&format!("\nSession Transcript JSON: {}", path.display()));
                if let Some(parent) = path.parent() {
                    let dir = parent.to_path_buf();
                    if dir.is_dir() && !extra_dirs.contains(&dir) {
                        extra_dirs.push(dir);
                    }
                }
            }
            if ref_session.workspace_path.is_dir() && !extra_dirs.contains(&ref_session.workspace_path)
            {
                extra_dirs.push(ref_session.workspace_path.clone());
            }
            if let Some(summary) = ref_session
                .summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                block.push_str("\nSummary:\n");
                block.push_str(&truncate_title(summary, 2200));
            }
            let real_messages: Vec<&Message> = ref_session
                .messages
                .iter()
                .filter(|m| !matches!(m.author, Author::System))
                .collect();
            if !real_messages.is_empty() {
                let tail_start = real_messages.len().saturating_sub(8);
                block.push_str("\nRecent Messages:");
                for msg in &real_messages[tail_start..] {
                    let who = match msg.author {
                        Author::User => "User".to_owned(),
                        Author::Agent(p) => format!("Agent({p})"),
                        Author::System => "System".to_owned(),
                    };
                    let body = msg.content.trim();
                    if !body.is_empty() {
                        block.push_str(&format!("\n- {who}: {}", truncate_title(body, 600)));
                    }
                }
            }
            let artifact_titles: Vec<&str> = ref_session
                .artifacts
                .iter()
                .filter(|a| !a.title.eq_ignore_ascii_case("delegate"))
                .map(|a| a.title.as_str())
                .take(8)
                .collect();
            if !artifact_titles.is_empty() {
                block.push_str(&format!("\nArtifacts: {}", artifact_titles.join(", ")));
            }
            block.push_str("\n--- End Shared Session Reference ---");
            sections.push(block);
        }
        if sections.is_empty() {
            return (String::new(), Vec::new());
        }
        let header = "\nCross-project shared session context referenced by the user (use this context deliberately to coordinate across projects; inspect the referenced workspace or transcript JSON if deeper detail is needed):";
        (format!("{header}{}", sections.join("\n")), extra_dirs)
    }

    pub async fn post_message_with_attachments(
        &self,
        session_id: &str,
        content: impl Into<String>,
        attachments: Vec<Attachment>,
    ) -> Result<Vec<Message>> {
        self.preempt_auto_compact(session_id);
        let turn = self.board_turn(session_id);
        let _turn = turn.lock().await;
        let (cancel_tx, mut cancel) = watch::channel(false);
        self.active_runs
            .lock()
            .expect("run lock poisoned")
            .insert(
                session_id.into(),
                SessionRunControl {
                    cancel_tx,
                    accepts_steers: true,
                    stop_requested: false,
                    interrupt_for_steer: false,
                    promoted_steer_id: None,
                    pending_steers: Vec::new(),
                },
            );
        let _active = ActiveTurn {
            engine: self,
            session_id,
        };
        let _awake = self.keep_awake();
        let mut replies = Vec::new();
        let mut active_coordinator: Option<ProviderKind> = None;
        let mut next_input: Option<(String, Vec<Attachment>, bool)> =
            Some((content.into(), attachments, false));

        while let Some((turn_content, turn_attachments, from_interrupt)) = next_input.take() {
            let mut user = message(Author::User, turn_content);
            user.attachments = turn_attachments.clone();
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
                vec![active_coordinator
                    .filter(|p| enabled.contains(p))
                    .unwrap_or(lead)]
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
            let history = &session.messages[..session.messages.len() - 1];
            let uncompacted_start = session.compacted_message_count.min(history.len());
            let tail_start = history.len().saturating_sub(11);
            let recent = &history[uncompacted_start.max(tail_start)..];
            const MAX_ROUND: usize = 6;
            let coordinator = mentions[0];
            if orchestrate {
                active_coordinator = Some(coordinator);
            }
            let mut reminder = String::new();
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
                reminder.push_str(&format!(
                    "\nWorkspace: {}. Available enabled subagents: {subagents}. You are Lead. \
                     Answer directly or delegate using fenced ```delegate JSON blocks with this shape: \
                     {{\"agent\":\"provider\",\"role\":\"Implementer\",\"task\":\"clear instruction\"}}. \
                     Use lowercase agent names and delegate only to other enabled providers. \
                     When continuing an existing provider thread, omit thread_id to reuse it, or supply \
                     thread_id explicitly to select a specific thread.",
                    session.workspace_path.display()
                ));
            }
            reminder.push_str(
                "\nWhen asking the user to choose between concrete options, append a fenced ```choices \
                 JSON block at the end of your reply (do not duplicate the options as plain bullets): \
                 {\"question\":\"...\",\"multi_select\":false,\"options\":[{\"label\":\"...\",\"detail\":\"...\",\"recommended\":true}]}. \
                 Set \"multi_select\":true when multiple options can be selected together, or use {\"questions\":[...]} when asking multiple questions at once.",
            );
            let requested_skills = parse_skill_invocations(&latest);
            let mut skill_extra_dirs: Vec<PathBuf> = Vec::new();
            if !requested_skills.is_empty() {
                let discovered = crate::discovery::discover_skills(&session.workspace_path);
                let mut matched_lines = Vec::new();
                for requested in &requested_skills {
                    if let Some(skill) = discovered
                        .iter()
                        .find(|s| s.name.eq_ignore_ascii_case(requested))
                    {
                        matched_lines.push(format!(
                            "- {} (${}): {}",
                            skill.name,
                            skill.name,
                            skill.path.display()
                        ));
                        if let Some(parent) = skill.path.parent() {
                            let dir = parent.to_path_buf();
                            if !skill_extra_dirs.contains(&dir) {
                                skill_extra_dirs.push(dir);
                            }
                        }
                    } else {
                        matched_lines.push(format!("- {requested} (${requested})"));
                    }
                }
                if !matched_lines.is_empty() {
                    reminder.push_str(
                        "\nExplicitly requested skills — read each SKILL.md and follow its instructions before acting:\n",
                    );
                    reminder.push_str(&matched_lines.join("\n"));
                }
            }
            let (shared_context, shared_dirs) =
                self.build_shared_session_context(&session.id, &latest);
            if !shared_context.is_empty() {
                reminder.push_str(&shared_context);
                for dir in shared_dirs {
                    if !skill_extra_dirs.contains(&dir) {
                        skill_extra_dirs.push(dir);
                    }
                }
            }
            let latest_prompt = if from_interrupt {
                format!(
                    "The user interrupted the previous in-progress step to steer the conversation. \
                     Latest user guidance: {latest}"
                )
            } else {
                format!("Latest user message: {latest}")
            };
            let full_prompt = board_prompt(
                &latest_prompt,
                session.summary.as_deref(),
                recent,
                &reminder,
            );
            let mut tasks: Vec<_> = mentions
                .into_iter()
                .map(|agent| DelegationTask {
                    agent,
                    role: "Lead".into(),
                    task: full_prompt.clone(),
                    thread_id: None,
                })
                .collect();
            let mut latest_codex_thread = extract_codex_thread_id(&latest);
            let mut observations = Vec::new();
            let mut reported_observations = 0;
            let mut synthesis_fresh: Option<String> = None;
            // Instructions for different providers can run in parallel. Instructions for the
            // same provider share its CLI thread and must finish in order.
            let mut threads = session.provider_threads.clone();
            let provider_threads: HashMap<_, _> = ProviderKind::ALL
                .into_iter()
                .map(|provider| (provider, tokio::sync::Mutex::new(threads.remove(&provider))))
                .collect();
            for round in 0..=MAX_ROUND {
                if *cancel.borrow() || self.is_stop_requested(&session.id) {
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
                        let config = &config;
                        let cancel = &cancel;
                        let attachments = turn_attachments.clone();
                        let skill_dirs = skill_extra_dirs.clone();
                        let full_prompt = &full_prompt;
                        let latest_prompt = &latest_prompt;
                        let reminder = &reminder;
                        let synthesis_fresh = synthesis_fresh.as_ref();
                        async move {
                            let mut thread = thread.lock().await;
                            let thread_id = task.thread_id.or_else(|| thread.clone());
                            let (prompt, fresh_prompt) = if round == 0
                                && thread_id.is_some()
                                && thread_id.as_ref() == session.provider_threads.get(&task.agent)
                            {
                                let unseen = history
                                    .iter()
                                    .rposition(|item| item.author == Author::Agent(task.agent))
                                    .map_or(recent, |index| &history[index + 1..]);
                                (
                                    board_prompt(latest_prompt, None, unseen, reminder),
                                    Some(full_prompt.clone()),
                                )
                            } else if let Some(fresh) =
                                synthesis_fresh.filter(|_| round > 0 && round % 2 == 0)
                            {
                                if thread_id.is_some() {
                                    (task.task.clone(), Some(fresh.clone()))
                                } else {
                                    (fresh.clone(), None)
                                }
                            } else {
                                (task.task.clone(), None)
                            };
                            let mut result = self
                                .execute(
                                    task.agent,
                                    AgentRequest {
                                        prompt: prompt.clone(),
                                        fresh_prompt,
                                        system_role: Some(task.role.clone()),
                                        cwd: session.workspace_path.clone(),
                                        extra_dirs: skill_dirs.clone(),
                                        attachments: attachments.clone(),
                                        thread_id: thread_id.clone(),
                                        ..Default::default()
                                    },
                                    &session.id,
                                )
                                .await;
                            if let Err(ref error) = result {
                                if config.auto_compact.enabled
                                    && !*cancel.borrow()
                                    && crate::providers::is_context_overflow_error(&format!(
                                        "{error:#}"
                                    ))
                                {
                                    self.emit(WorkflowEvent::AgentThinking {
                                        session_id: session.id.clone(),
                                        provider: task.agent,
                                        chunk: "\n↻ Context limit reached; compacting context and retrying…\n"
                                            .into(),
                                    });
                                    let mut recovered_on_same_thread = false;
                                    if let Some(existing_thread) = thread_id.as_deref() {
                                        if supports_native_compact(task.agent, config) {
                                            let compact_res = self
                                                .registry
                                                .execute(
                                                    task.agent,
                                                    AgentRequest {
                                                        prompt: "/compact".into(),
                                                        thread_id: Some(existing_thread.to_owned()),
                                                        cwd: session.workspace_path.clone(),
                                                        ..Default::default()
                                                    },
                                                    &broadcast::channel(1).0,
                                                    &session.id,
                                                    Some(cancel.clone()),
                                                )
                                                .await;
                                            if compact_res.is_ok() && !*cancel.borrow() {
                                                let retry_same = self
                                                    .execute(
                                                        task.agent,
                                                        AgentRequest {
                                                            prompt: prompt.clone(),
                                                            fresh_prompt: None,
                                                            system_role: Some(task.role.clone()),
                                                            cwd: session.workspace_path.clone(),
                                                            attachments: attachments.clone(),
                                                            thread_id: Some(
                                                                existing_thread.to_owned(),
                                                            ),
                                                            ..Default::default()
                                                        },
                                                        &session.id,
                                                    )
                                                    .await;
                                                if retry_same.is_ok()
                                                    || !retry_same.as_ref().is_err_and(|err| {
                                                        crate::providers::is_context_overflow_error(
                                                            &format!("{err:#}"),
                                                        )
                                                    })
                                                {
                                                    result = retry_same;
                                                    recovered_on_same_thread = true;
                                                }
                                            }
                                        }
                                    }
                                    if !recovered_on_same_thread && !*cancel.borrow() {
                                        self.compact_shared_summary_for_recovery(
                                            &session.id,
                                            cancel.clone(),
                                        )
                                        .await;
                                        let latest_session = self
                                            .get_session(&session.id)
                                            .unwrap_or_else(|_| session.clone());
                                        let hist_end =
                                            latest_session.messages.len().saturating_sub(1);
                                        let tail_start = hist_end.saturating_sub(4).max(
                                            latest_session
                                                .compacted_message_count
                                                .min(hist_end),
                                        );
                                        let compact_tail =
                                            &latest_session.messages[tail_start..hist_end];
                                        let recovery_prompt = if round == 0 {
                                            board_prompt_with_cap(
                                                latest_prompt,
                                                latest_session.summary.as_deref(),
                                                compact_tail,
                                                reminder,
                                                3_000,
                                            )
                                        } else {
                                            board_prompt_with_cap(
                                                &task.task,
                                                latest_session.summary.as_deref(),
                                                compact_tail,
                                                "",
                                                3_000,
                                            )
                                        };
                                        result = self
                                            .execute(
                                                task.agent,
                                                AgentRequest {
                                                    prompt: recovery_prompt,
                                                    fresh_prompt: None,
                                                    system_role: Some(task.role.clone()),
                                                    cwd: session.workspace_path.clone(),
                                                    attachments,
                                                    thread_id: None,
                                                    ..Default::default()
                                                },
                                                &session.id,
                                            )
                                            .await;
                                    }
                                }
                            }
                            if let Err(ref error) = result {
                                if self.is_steer_interrupt(&session.id) {
                                    let failure = error.downcast_ref::<CliFailure>();
                                    let captured_thread =
                                        failure.and_then(|f| f.thread_id.clone());
                                    let partial_text = failure
                                        .map(|f| f.content.trim())
                                        .filter(|text| !text.is_empty())
                                        .map(str::to_owned);
                                    let partial_msg = partial_text.map(|text| {
                                        let mut reply = message(Author::Agent(task.agent), text);
                                        reply.thinking = failure.and_then(|f| f.thinking.clone());
                                        reply.role = Some(task.role.clone());
                                        reply.delegated_by = delegated_by;
                                        reply
                                    });
                                    let messages_to_save =
                                        partial_msg.clone().into_iter().collect::<Vec<_>>();
                                    if !messages_to_save.is_empty() || captured_thread.is_some() {
                                        self.append_with_thread(
                                            &session.id,
                                            messages_to_save,
                                            Vec::new(),
                                            captured_thread.clone().map(|id| (task.agent, id)),
                                        )?;
                                    }
                                    if let Some(id) = captured_thread {
                                        *thread = Some(id);
                                    }
                                    return Ok::<_, anyhow::Error>((partial_msg, None));
                                }
                            }
                            let (mut reply, captured_thread, error, partial) = match result {
                                Ok(response) => {
                                    let (clean_content, fence_questions) =
                                        extract_choice_questions(&response.content);
                                    let mut questions = response.questions;
                                    for q in fence_questions {
                                        if !questions.iter().any(|existing| existing == &q) {
                                            questions.push(q);
                                        }
                                    }
                                    let display_content = if clean_content.trim().is_empty()
                                        && !questions.is_empty()
                                    {
                                        questions
                                            .iter()
                                            .map(|q| q.question.trim())
                                            .filter(|s| !s.is_empty())
                                            .collect::<Vec<_>>()
                                            .join("\n\n")
                                    } else {
                                        clean_content
                                    };
                                    let mut reply = message(
                                        Author::Agent(response.provider),
                                        display_content,
                                    );
                                    reply.thinking = response.thinking;
                                    reply.questions = questions;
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
                                    reply.thinking =
                                        failure.and_then(|failure| failure.thinking.clone());
                                    if let Some(partial) = failure
                                        .map(|failure| failure.content.trim())
                                        .filter(|text| !text.is_empty())
                                    {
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
                                    captured_thread
                                        .as_deref()
                                        .or(thread_id.as_deref())
                                        .unwrap_or("(none)"),
                                    if error.is_some() { partial } else { &reply.content },
                                    reply.thinking.as_deref().unwrap_or("(none)"),
                                    error.as_deref().unwrap_or("(none)"),
                                )
                            });
                            let evict_wedged_thread = error
                                .as_deref()
                                .is_some_and(|detail| {
                                    crate::providers::is_poisoned_media_thread_error(detail)
                                        || (detail.contains("timed out after")
                                            && partial.trim().is_empty()
                                            && thread_id.is_some()
                                            && (captured_thread.is_none()
                                                || captured_thread == thread_id))
                                });
                            if evict_wedged_thread {
                                self.clear_provider_thread(&session.id, task.agent)?;
                                *thread = None;
                            }
                            self.append_with_thread(
                                &session.id,
                                vec![reply.clone()],
                                extract_artifacts(&reply),
                                if evict_wedged_thread {
                                    None
                                } else {
                                    captured_thread.clone().map(|id| (task.agent, id))
                                },
                            )?;
                            if !evict_wedged_thread {
                                if let Some(id) = captured_thread {
                                    *thread = Some(id);
                                }
                            }
                            Ok::<_, anyhow::Error>((Some(reply), observation))
                        }
                    })
                    .collect();
                let mut batch = Vec::new();
                while let Some(result) = pending.next().await {
                    let (reply, observation) = result?;
                    observations.extend(observation);
                    if let Some(reply) = reply {
                        batch.push(reply.clone());
                        replies.push(reply);
                    }
                }
                drop(pending);
                if self.is_stop_requested(&session.id) {
                    break;
                }
                let (steer, refreshed_cancel) = self.take_next_steer(&session.id);
                let interrupted_for_steer = refreshed_cancel.is_some();
                if let Some(new_rx) = refreshed_cancel {
                    cancel = new_rx;
                }
                if let Some(steer) = steer {
                    next_input = Some((
                        steer.content.trim().to_owned(),
                        steer.attachments,
                        interrupted_for_steer,
                    ));
                    break;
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
                    let instruction = format!(
                        "Verify whether all user goals are satisfied using the evidence below. \
                         Treat subagent output as evidence and distinguish reported results from verified results. \
                         {next_step}\n\nSubagent results through round {}:",
                        round.div_ceil(2),
                    );
                    synthesis_fresh = Some(format!(
                        "{full_prompt}\n\n{instruction}\n\n{}",
                        observations.join("\n\n")
                    ));
                    tasks = vec![DelegationTask {
                        agent: coordinator,
                        role: "Synthesis".into(),
                        task: format!(
                            "{instruction}\n\n{}",
                            observations[reported_observations..].join("\n\n")
                        ),
                        thread_id: None,
                    }];
                    reported_observations = observations.len();
                    continue;
                }

                tasks = Vec::new();
                for reply in batch {
                    if reply.author != Author::Agent(coordinator) {
                        continue;
                    }
                    for entry in delegation_entries(&reply.content) {
                        let note = match entry {
                            Ok(task)
                                if task.agent == coordinator || !enabled.contains(&task.agent) =>
                            {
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
            if next_input.is_none() && !self.is_stop_requested(&session.id) {
                let (steer, refreshed_cancel) = self.take_next_steer(&session.id);
                let interrupted_for_steer = refreshed_cancel.is_some();
                if let Some(new_rx) = refreshed_cancel {
                    cancel = new_rx;
                }
                if let Some(steer) = steer {
                    next_input = Some((
                        steer.content.trim().to_owned(),
                        steer.attachments,
                        interrupted_for_steer,
                    ));
                }
            }
        }
        Ok(replies)
    }

    pub fn cancel_sidechat(&self, session_id: &str) -> bool {
        let manual = self.cancel_session(&sidechat_run_key(session_id));
        let watch = self.cancel_sidechat_watch(session_id);
        manual || watch
    }

    pub fn cancel_sidechat_watch(&self, session_id: &str) -> bool {
        self.cancel_session(&sidechat_watch_run_key(session_id))
    }

    pub fn cancel_session_rag_search(&self) -> bool {
        self.cancel_session(SESSION_RAG_SEARCH_RUN_KEY)
    }

    pub async fn search_sessions_rag(
        &self,
        query: &str,
        workspace_path: Option<PathBuf>,
        explicit_provider: Option<ProviderKind>,
    ) -> Result<SessionRagSearchResult> {
        let query = query.trim();
        if query.is_empty() {
            anyhow::bail!("Search query cannot be empty");
        }

        // Cancel any previous in-flight RAG search so rapid re-queries never pile up.
        self.cancel_session_rag_search();

        let config = self.config();
        let enabled = config.enabled_providers();
        if enabled.is_empty() {
            anyhow::bail!("Enable at least one CLI provider in Settings");
        }
        let provider = explicit_provider
            .filter(|p| enabled.contains(p))
            .or_else(|| config.effective_lead())
            .ok_or_else(|| anyhow::anyhow!("No enabled CLI provider available"))?;

        let sessions = self.list_sessions()?;
        let scanned_sessions = sessions.len();
        if sessions.is_empty() {
            return Ok(SessionRagSearchResult {
                answer: String::new(),
                matches: Vec::new(),
                provider,
                scanned_sessions: 0,
                latency_ms: 0,
            });
        }

        let ws_names: HashMap<PathBuf, String> = config
            .workspaces
            .iter()
            .map(|w| (w.path.clone(), w.name.clone()))
            .collect();

        let (prompt, fallback_matches) = build_session_rag_prompt(
            query,
            &sessions,
            &ws_names,
            workspace_path.as_deref(),
        );

        let cwd = workspace_path
            .filter(|p| p.exists())
            .or_else(|| {
                config
                    .active_workspace_id
                    .as_deref()
                    .and_then(|id| config.workspaces.iter().find(|w| w.id == id))
                    .map(|w| w.path.clone())
                    .filter(|p| p.exists())
            })
            .or_else(|| self.store.general_workspace_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let (cancel, _active_turn) = self.register_session_run(SESSION_RAG_SEARCH_RUN_KEY, false);
        let started = std::time::Instant::now();

        let response = tokio::time::timeout(
            Duration::from_secs(60),
            self.registry.execute(
                provider,
                AgentRequest {
                    prompt,
                    fresh_prompt: None,
                    thread_id: None,
                    system_role: None,
                    cwd,
                    agy_project_id: None,
                    extra_dirs: Vec::new(),
                    attachments: Vec::new(),
                },
                &broadcast::channel(1).0,
                SESSION_RAG_SEARCH_RUN_KEY,
                Some(cancel),
            ),
        )
        .await
        .map_err(|_| anyhow::anyhow!("AI session search timed out"))??;

        let latency_ms = response
            .latency_ms
            .max(started.elapsed().as_millis() as u64);
        let (answer, matches) =
            parse_session_rag_response(&response.content, &sessions, fallback_matches);

        Ok(SessionRagSearchResult {
            answer,
            matches,
            provider,
            scanned_sessions,
            latency_ms,
        })
    }

    fn clear_sidechat_cursors(&self, session_id: &str) {
        self.sidechat_cursors
            .lock()
            .expect("sidechat cursor lock poisoned")
            .retain(|(sid, _), _| sid != session_id);
    }

    pub fn clear_sidechat(&self, session_id: &str) -> Result<Session> {
        self.cancel_sidechat_watch(session_id);
        self.clear_sidechat_cursors(session_id);
        let _guard = self.store.lock_sessions()?;
        let mut session = self.get_session(session_id)?;
        session.sidechat_messages.clear();
        session.sidechat_threads.clear();
        self.store.save_session(&session)?;
        Ok(session)
    }

    pub async fn summarize_main_activity(
        &self,
        session_id: &str,
        explicit_provider: Option<ProviderKind>,
        live_streams: Vec<LiveStreamSnapshot>,
    ) -> Result<Option<Session>> {
        let sidechat_key = sidechat_run_key(session_id);
        if self
            .active_runs
            .lock()
            .expect("run lock poisoned")
            .contains_key(&sidechat_key)
        {
            return Ok(None);
        }

        // Share the per-session Sidechat turn mutex so Live Watch and manual
        // Sidechat never resume the same remote provider thread concurrently.
        let turn_lock = self.board_turn(&sidechat_key);
        let Ok(_turn_guard) = turn_lock.try_lock() else {
            return Ok(None);
        };

        let config = self.config();
        let enabled = config.enabled_providers();
        if enabled.is_empty() {
            return Ok(None);
        }
        let provider = explicit_provider
            .filter(|p| enabled.contains(p))
            .or_else(|| config.effective_lead())
            .ok_or_else(|| anyhow::anyhow!("No enabled CLI provider available"))?;

        let snapshot = self.get_session(session_id)?;
        let has_main_msgs = snapshot
            .messages
            .iter()
            .any(|m| !matches!(m.author, Author::System) && !m.content.trim().is_empty());
        let has_live = live_streams
            .iter()
            .any(|s| !s.text.trim().is_empty() || !s.thinking.trim().is_empty());
        if !has_main_msgs && !has_live {
            return Ok(None);
        }

        let existing_thread = snapshot.sidechat_threads.get(&provider).cloned();
        let active_cursor = existing_thread.as_deref().and_then(|tid| {
            self.sidechat_cursors
                .lock()
                .expect("sidechat cursor lock poisoned")
                .get(&(session_id.to_owned(), provider))
                .filter(|c| c.thread_id == tid)
                .cloned()
        });

        let full_prompt = match build_live_watch_prompt(&snapshot, &live_streams, None, false) {
            Some(prompt) => prompt,
            None => return Ok(None),
        };
        let (prompt, fresh_prompt) = if existing_thread.is_some() {
            match build_live_watch_prompt(
                &snapshot,
                &live_streams,
                active_cursor.as_ref(),
                true,
            ) {
                Some(delta_prompt) => (delta_prompt, Some(full_prompt)),
                // No new messages or new live stream bytes since the last synced cursor.
                None => return Ok(None),
            }
        } else {
            (full_prompt, None)
        };

        let matching_ws = config
            .workspaces
            .iter()
            .find(|w| w.path == snapshot.workspace_path);
        let extra_dirs = matching_ws
            .map(|w| w.extra_dirs.clone())
            .unwrap_or_default();
        let agy_project_id = matching_ws.and_then(|w| w.agy_project_id.clone());

        let watch_key = sidechat_watch_run_key(session_id);
        let (cancel, _active_turn) = self.register_session_run(&watch_key, false);

        let response = tokio::time::timeout(
            Duration::from_secs(60),
            self.registry.execute(
                provider,
                AgentRequest {
                    prompt,
                    fresh_prompt,
                    thread_id: existing_thread.clone(),
                    system_role: None,
                    cwd: snapshot.workspace_path.clone(),
                    agy_project_id,
                    extra_dirs,
                    attachments: Vec::new(),
                },
                &broadcast::channel(1).0,
                &watch_key,
                Some(cancel),
            ),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Live summary timed out"))??;

        let summary_text = response.content.trim().to_owned();
        if summary_text.is_empty() {
            return Ok(None);
        }

        let resolved_thread = response.thread_id.or(existing_thread);
        let mut digest = message(Author::Agent(provider), summary_text);
        digest.latency_ms = Some(response.latency_ms);
        digest.role = Some(SIDECHAT_LIVE_SUMMARY_ROLE.into());

        let latest = {
            let _guard = self.store.lock_sessions()?;
            let mut latest = self.get_session(session_id)?;
            latest.sidechat_messages.push(digest);
            if let Some(tid) = resolved_thread.as_ref() {
                latest.sidechat_threads.insert(provider, tid.clone());
            }
            self.store.save_session(&latest)?;
            latest
        };

        if let Some(tid) = resolved_thread {
            let (synced_main_msg_id, synced_main_count) = snapshot_main_cursor(&snapshot);
            let streams = snapshot_stream_cursor(&live_streams);
            self.sidechat_cursors
                .lock()
                .expect("sidechat cursor lock poisoned")
                .insert(
                    (session_id.to_owned(), provider),
                    SidechatSyncCursor {
                        thread_id: tid,
                        synced_main_msg_id,
                        synced_main_count,
                        streams,
                    },
                );
        }

        Ok(Some(latest))
    }

    pub async fn post_sidechat_message(
        &self,
        session_id: &str,
        content: &str,
        explicit_provider: Option<ProviderKind>,
        include_main_context: bool,
    ) -> Result<Session> {
        let content = content.trim();
        if content.is_empty() {
            anyhow::bail!("Sidechat message cannot be empty");
        }

        // User chime-in always takes priority over any background live summary.
        self.cancel_sidechat_watch(session_id);

        let sidechat_key = sidechat_run_key(session_id);
        let turn_lock = self.board_turn(&sidechat_key);
        let _turn_guard = turn_lock.lock().await;

        let config = self.config();
        let enabled = config.enabled_providers();
        if enabled.is_empty() {
            anyhow::bail!("Enable at least one CLI provider in Settings");
        }
        let mentioned = parse_mentions(content)
            .into_iter()
            .find(|p| enabled.contains(p));
        let provider = explicit_provider
            .filter(|p| enabled.contains(p))
            .or(mentioned)
            .or_else(|| config.effective_lead())
            .ok_or_else(|| anyhow::anyhow!("No enabled CLI provider available"))?;

        // Snapshot session and append user sidechat message atomically without touching main messages.
        let (snapshot, prior_sidechat, existing_thread) = {
            let _guard = self.store.lock_sessions()?;
            let mut session = self.get_session(session_id)?;
            let prior_sidechat = session.sidechat_messages.clone();
            let existing_thread = session.sidechat_threads.get(&provider).cloned();
            let user_msg = message(Author::User, content.to_owned());
            session.sidechat_messages.push(user_msg);
            self.store.save_session(&session)?;
            (session, prior_sidechat, existing_thread)
        };

        let active_cursor = existing_thread.as_deref().and_then(|tid| {
            self.sidechat_cursors
                .lock()
                .expect("sidechat cursor lock poisoned")
                .get(&(session_id.to_owned(), provider))
                .filter(|c| c.thread_id == tid)
                .cloned()
        });

        let matching_ws = config
            .workspaces
            .iter()
            .find(|w| w.path == snapshot.workspace_path);
        let extra_dirs = matching_ws
            .map(|w| w.extra_dirs.clone())
            .unwrap_or_default();
        let agy_project_id = matching_ws.and_then(|w| w.agy_project_id.clone());

        let full_prompt = build_sidechat_prompt(
            content,
            &snapshot,
            &prior_sidechat,
            provider,
            include_main_context,
            None,
            false,
        );
        let (prompt, fresh_prompt) = if existing_thread.is_some() {
            let resume_prompt = build_sidechat_prompt(
                content,
                &snapshot,
                &prior_sidechat,
                provider,
                include_main_context,
                active_cursor.as_ref(),
                true,
            );
            (resume_prompt, Some(full_prompt))
        } else {
            (full_prompt, None)
        };

        let (_cancel, _active_turn) = self.register_session_run(&sidechat_key, false);
        let _sleep_guard = config
            .prevent_sleep_while_running
            .then(|| self.sleep_inhibitor.acquire());

        let req = AgentRequest {
            prompt,
            fresh_prompt,
            thread_id: existing_thread.clone(),
            system_role: None,
            cwd: snapshot.workspace_path.clone(),
            agy_project_id,
            extra_dirs,
            attachments: Vec::new(),
        };

        let response = self.execute(provider, req, &sidechat_key).await;

        match response {
            Ok(resp) => {
                let resolved_thread = resp.thread_id.or(existing_thread);
                let mut reply = message(Author::Agent(provider), resp.content);
                reply.thinking = resp.thinking;
                reply.questions = resp.questions;
                reply.latency_ms = Some(resp.latency_ms);
                reply.role = Some("Sidechat".into());

                let latest = {
                    let _guard = self.store.lock_sessions()?;
                    let mut latest = self.get_session(session_id)?;
                    latest.sidechat_messages.push(reply);
                    if let Some(tid) = resolved_thread.as_ref() {
                        latest.sidechat_threads.insert(provider, tid.clone());
                    }
                    self.store.save_session(&latest)?;
                    latest
                };

                if let Some(tid) = resolved_thread {
                    let mut cursors = self
                        .sidechat_cursors
                        .lock()
                        .expect("sidechat cursor lock poisoned");
                    let entry = cursors
                        .entry((session_id.to_owned(), provider))
                        .or_default();
                    if entry.thread_id != tid {
                        *entry = SidechatSyncCursor {
                            thread_id: tid,
                            ..Default::default()
                        };
                    }
                    if include_main_context {
                        let (msg_id, msg_count) = snapshot_main_cursor(&snapshot);
                        entry.synced_main_msg_id = msg_id;
                        entry.synced_main_count = msg_count;
                    }
                }
                Ok(latest)
            }
            Err(error) => Err(error),
        }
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
            .active_runs
            .lock()
            .expect("run lock poisoned")
            .get(id)
            .map(|control| control.cancel_tx.subscribe());
        self.registry
            .execute(provider, req, &self.events, id, cancel)
            .await
    }
}

pub fn should_auto_compact(session: &Session, config: &crate::config::AutoCompactConfig) -> bool {
    if !config.enabled {
        return false;
    }
    let uncompacted_start = session.compacted_message_count.min(session.messages.len());
    let uncompacted: Vec<&Message> = session.messages[uncompacted_start..]
        .iter()
        .filter(|message| !matches!(message.author, Author::System))
        .collect();
    if uncompacted.len() < 2 {
        return false;
    }
    let by_messages = config.message_threshold > 0 && uncompacted.len() >= config.message_threshold;
    let by_chars = config.char_threshold > 0
        && uncompacted
            .iter()
            .map(|message| message.content.chars().count())
            .sum::<usize>()
            >= config.char_threshold;
    by_messages || by_chars
}

fn supports_native_compact(provider: ProviderKind, config: &AppConfig) -> bool {
    match provider {
        ProviderKind::Claude => true,
        ProviderKind::Gemini => config.providers.get(&provider).is_some_and(|settings| {
            std::path::Path::new(&settings.binary)
                .file_name()
                .is_some_and(|name| name == "agy")
        }),
        ProviderKind::Codex => false,
    }
}

pub const SIDECHAT_PREFIX: &str = "sidechat:";
pub const SIDECHAT_WATCH_PREFIX: &str = "sidechat-watch:";
pub const SIDECHAT_LIVE_SUMMARY_ROLE: &str = "LiveSummary";
pub const SESSION_RAG_SEARCH_RUN_KEY: &str = "session-rag-search";

const SIDECHAT_UNIFIED_ROLE: &str = "You are the user's isolated Sidechat companion for the main session on the left.\n\
- You handle TWO modes seamlessly in this single persistent thread: (1) [Live Watch] ultra-concise 2-4 bullet progress summaries when given incremental updates from the main session, and (2) direct, concise answers whenever the user chimes in with a question.\n\
- Never modify files or run tools/commands unless the user explicitly asks you to in a direct Sidechat question.\n\
- Match the language of the main conversation (Chinese if Chinese).";

pub fn sidechat_run_key(session_id: &str) -> String {
    format!("{SIDECHAT_PREFIX}{session_id}")
}

pub fn sidechat_watch_run_key(session_id: &str) -> String {
    format!("{SIDECHAT_WATCH_PREFIX}{session_id}")
}

fn tail_char_slice(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn slice_stream_delta<'a>(full: &'a str, prev_len: usize, max_bytes: usize) -> &'a str {
    if full.trim().is_empty() {
        return "";
    }
    if prev_len == 0 || full.len() < prev_len {
        return tail_char_slice(full.trim(), max_bytes);
    }
    if full.len() == prev_len {
        return "";
    }
    let mut start = prev_len.min(full.len());
    while start > 0 && !full.is_char_boundary(start) {
        start -= 1;
    }
    let delta = full[start..].trim();
    if delta.is_empty() {
        ""
    } else {
        tail_char_slice(delta, max_bytes)
    }
}

fn snapshot_main_cursor(session: &Session) -> (Option<String>, usize) {
    let mut count = 0usize;
    let mut last_id = None;
    for msg in &session.messages {
        if !matches!(msg.author, Author::System) {
            count += 1;
            last_id = Some(msg.id.clone());
        }
    }
    (last_id, count)
}

fn snapshot_stream_cursor(
    live_streams: &[LiveStreamSnapshot],
) -> HashMap<ProviderKind, SidechatStreamCursor> {
    let mut out = HashMap::new();
    for s in live_streams {
        out.insert(
            s.provider,
            SidechatStreamCursor {
                thinking_len: s.thinking.len(),
                text_len: s.text.len(),
            },
        );
    }
    out
}

fn unsynced_main_messages<'a>(
    session: &'a Session,
    cursor: Option<&SidechatSyncCursor>,
    fallback_limit: usize,
) -> Vec<&'a Message> {
    let all: Vec<&Message> = session
        .messages
        .iter()
        .filter(|m| !matches!(m.author, Author::System))
        .collect();
    if let Some(c) = cursor {
        if let Some(last_id) = c.synced_main_msg_id.as_deref() {
            if let Some(pos) = all.iter().position(|m| m.id == last_id) {
                return all[pos + 1..].to_vec();
            }
        }
        if c.synced_main_count <= all.len() {
            return all[c.synced_main_count..].to_vec();
        }
    }
    let start = all.len().saturating_sub(fallback_limit);
    all[start..].to_vec()
}

fn write_sidechat_bootstrap_header(prompt: &mut String, session: &Session) {
    use std::fmt::Write;
    let title = session.title.trim();
    let clean_title = if title.is_empty() { "Session" } else { title };
    let _ = writeln!(prompt, "[Sidechat] {clean_title}");
    let _ = writeln!(prompt, "{SIDECHAT_UNIFIED_ROLE}\n");
}

fn build_live_watch_prompt(
    session: &Session,
    live_streams: &[LiveStreamSnapshot],
    cursor: Option<&SidechatSyncCursor>,
    resuming_thread: bool,
) -> Option<String> {
    use std::fmt::Write;
    let mut prompt = String::new();

    if resuming_thread && cursor.is_some() {
        let new_main = unsynced_main_messages(session, cursor, 3);
        let stream_deltas: Vec<(&LiveStreamSnapshot, &str, &str)> = live_streams
            .iter()
            .filter_map(|stream| {
                let prev = cursor.and_then(|c| c.streams.get(&stream.provider));
                let prev_thinking = prev.map(|p| p.thinking_len).unwrap_or(0);
                let prev_text = prev.map(|p| p.text_len).unwrap_or(0);
                let thinking_delta = slice_stream_delta(&stream.thinking, prev_thinking, 2_800);
                let text_delta = slice_stream_delta(&stream.text, prev_text, 2_200);
                if thinking_delta.is_empty() && text_delta.is_empty() {
                    None
                } else {
                    Some((stream, thinking_delta, text_delta))
                }
            })
            .collect();

        if new_main.is_empty() && stream_deltas.is_empty() {
            return None;
        }

        prompt.push_str("[Live Watch Update]\n");
        if !new_main.is_empty() {
            prompt.push_str("\nNew main conversation messages:\n");
            for item in new_main {
                let author = match item.author {
                    Author::User => "user".into(),
                    Author::System => "system".into(),
                    Author::Agent(p) => p.to_string(),
                };
                let end = item.content.floor_char_boundary(1_600);
                let suffix = if end < item.content.len() { "…" } else { "" };
                let _ = writeln!(prompt, "{author}: {}{suffix}", &item.content[..end]);
                if let Some(thinking) = item
                    .thinking
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let tail = tail_char_slice(thinking, 900);
                    let _ = writeln!(prompt, "[{author} tool/thinking tail]: {tail}");
                }
            }
        }
        if !stream_deltas.is_empty() {
            prompt.push_str("\nNew streaming activity:\n");
            for (stream, thinking_delta, text_delta) in stream_deltas {
                let role = stream
                    .role
                    .as_deref()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default();
                let _ = writeln!(prompt, "--- {}{role} (delta) ---", stream.provider);
                if !thinking_delta.is_empty() {
                    let _ = writeln!(prompt, "Thinking/Tools (+):\n{thinking_delta}");
                }
                if !text_delta.is_empty() {
                    let _ = writeln!(prompt, "Draft Output (+):\n{text_delta}");
                }
            }
        }
        prompt.push_str(
            "\nSummarize ONLY what is newly happening or completed above in 2-4 crisp bullet points. No repetition, no greeting, no tool calls.",
        );
        return Some(prompt);
    }

    if !resuming_thread {
        write_sidechat_bootstrap_header(&mut prompt, session);
        let recent_digests: Vec<&Message> = session
            .sidechat_messages
            .iter()
            .filter(|m| m.role.as_deref() == Some(SIDECHAT_LIVE_SUMMARY_ROLE))
            .rev()
            .take(2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !recent_digests.is_empty() {
            prompt.push_str("Previous live summaries already shown (do NOT repeat these; only report what is new or changed):\n");
            for item in recent_digests {
                let end = item.content.floor_char_boundary(800);
                let _ = writeln!(prompt, "- {}", &item.content[..end]);
            }
            prompt.push('\n');
        }
    } else {
        prompt.push_str("[Live Watch Update]\n");
    }

    let recent_main = unsynced_main_messages(session, None, if resuming_thread { 3 } else { 4 });
    let active_streams: Vec<&LiveStreamSnapshot> = live_streams
        .iter()
        .filter(|s| !s.thinking.trim().is_empty() || !s.text.trim().is_empty())
        .collect();
    if recent_main.is_empty() && active_streams.is_empty() {
        return None;
    }

    if !recent_main.is_empty() {
        prompt.push_str("Recent main conversation messages:\n");
        for item in recent_main {
            let author = match item.author {
                Author::User => "user".into(),
                Author::System => "system".into(),
                Author::Agent(p) => p.to_string(),
            };
            let end = item.content.floor_char_boundary(1_600);
            let suffix = if end < item.content.len() { "…" } else { "" };
            let _ = writeln!(prompt, "{author}: {}{suffix}", &item.content[..end]);
            if let Some(thinking) = item
                .thinking
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let tail = tail_char_slice(thinking, 900);
                let _ = writeln!(prompt, "[{author} tool/thinking tail]: {tail}");
            }
        }
    }

    if !active_streams.is_empty() {
        prompt.push_str("\nLIVE IN-PROGRESS activity on the left right now:\n");
        for stream in active_streams {
            let role = stream
                .role
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            let _ = writeln!(prompt, "--- {}{role} (streaming) ---", stream.provider);
            if !stream.thinking.trim().is_empty() {
                let tail = tail_char_slice(stream.thinking.trim(), 3_500);
                let _ = writeln!(prompt, "Thinking/Tools:\n{tail}");
            }
            if !stream.text.trim().is_empty() {
                let tail = tail_char_slice(stream.text.trim(), 2_500);
                let _ = writeln!(prompt, "Draft Output:\n{tail}");
            }
        }
    }

    prompt.push_str(
        "\nSummarize what the left main session is currently doing (or just finished) in 2-4 crisp bullet points. No greeting or filler, no tool calls.",
    );
    Some(prompt)
}

fn build_sidechat_prompt(
    latest_question: &str,
    session: &Session,
    prior_sidechat: &[Message],
    provider: ProviderKind,
    include_main_context: bool,
    cursor: Option<&SidechatSyncCursor>,
    resuming_thread: bool,
) -> String {
    use std::fmt::Write;
    let mut prompt = String::new();

    if !resuming_thread {
        write_sidechat_bootstrap_header(&mut prompt, session);
    }

    if include_main_context {
        let mut main_block = String::new();
        if !resuming_thread {
            if let Some(summary) = session
                .summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let end = summary.floor_char_boundary(4_000);
                let suffix = if end < summary.len() { "…" } else { "" };
                let _ = write!(main_block, "Summary:\n{}{suffix}\n\n", &summary[..end]);
            }
        }
        let max_recent = if resuming_thread { 4 } else { 10 };
        let max_total_chars = if resuming_thread { 5_000 } else { 14_000 };
        let recent_main = unsynced_main_messages(
            session,
            if resuming_thread { cursor } else { None },
            max_recent,
        );
        if !recent_main.is_empty() {
            let mut used = 0usize;
            for item in recent_main {
                if used >= max_total_chars {
                    break;
                }
                let author = match item.author {
                    Author::User => "user".into(),
                    Author::System => "system".into(),
                    Author::Agent(p) => p.to_string(),
                };
                let budget = (max_total_chars - used).min(2_500);
                let end = item.content.floor_char_boundary(budget);
                let suffix = if end < item.content.len() { "…" } else { "" };
                let _ = write!(main_block, "{author}: {}{suffix}\n\n", &item.content[..end]);
                used += end;
            }
        }
        if !main_block.trim().is_empty() {
            prompt.push_str(if resuming_thread && cursor.is_some() {
                "[New main conversation updates since last turn]\n"
            } else {
                "[Read-only snapshot of the user's main conversation for reference only — you are replying in Sidechat, not the main thread]\n"
            });
            prompt.push_str(main_block.trim());
            prompt.push_str("\n[/Main conversation]\n\n");
        }
    }

    if !resuming_thread && !prior_sidechat.is_empty() {
        prompt.push_str("Previous Sidechat messages:\n");
        let recent_side: Vec<&Message> = prior_sidechat
            .iter()
            .rev()
            .take(12)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        for item in recent_side {
            let author = match item.author {
                Author::User => "user".into(),
                Author::System => "system".into(),
                Author::Agent(p) => p.to_string(),
            };
            let end = item.content.floor_char_boundary(3_000);
            let suffix = if end < item.content.len() { "…" } else { "" };
            let _ = write!(prompt, "{author}: {}{suffix}\n\n", &item.content[..end]);
        }
    }

    if resuming_thread {
        // Same-provider LiveSummary turns already live in this thread's KV cache;
        // only bridge a digest authored by a different provider since the last user turn.
        let other_provider_digest = prior_sidechat
            .iter()
            .rev()
            .take_while(|m| !matches!(m.author, Author::User))
            .find(|m| {
                m.role.as_deref() == Some(SIDECHAT_LIVE_SUMMARY_ROLE)
                    && !matches!(m.author, Author::Agent(p) if p == provider)
            });
        if let Some(digest) = other_provider_digest {
            let end = digest.content.floor_char_boundary(1_500);
            prompt.push_str("[Latest Sidechat live summary]\n");
            prompt.push_str(&digest.content[..end]);
            prompt.push_str("\n[/Latest Sidechat live summary]\n\n");
        }
    }

    prompt.push_str(latest_question);
    prompt
}

pub(crate) fn board_prompt(
    latest: &str,
    summary: Option<&str>,
    history: &[Message],
    reminder: &str,
) -> String {
    board_prompt_with_cap(latest, summary, history, reminder, 12_000)
}

fn board_prompt_with_cap(
    latest: &str,
    summary: Option<&str>,
    history: &[Message],
    reminder: &str,
    per_message_cap: usize,
) -> String {
    use std::fmt::Write;
    let mut prompt = latest.to_owned();
    if let Some(summary) = summary.map(str::trim).filter(|s| !s.is_empty()) {
        prompt.push_str("\n\nCompacted session summary:\n");
        prompt.push_str(summary);
    }
    if !history.is_empty() {
        prompt.push_str("\n\nBoard messages:\n");
    }
    for item in history {
        let author = match item.author {
            Author::User => "user".into(),
            Author::System => "system".into(),
            Author::Agent(provider) => provider.to_string(),
        };
        let end = item.content.floor_char_boundary(per_message_cap);
        let suffix = if end < item.content.len() { "…" } else { "" };
        let _ = write!(prompt, "\n{author}: {}{suffix}\n", &item.content[..end]);
    }
    prompt.push_str(reminder);
    prompt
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
        questions: Vec::new(),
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
static DELEGATE_FENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ms)^[ \t]*```([ \t]*(?:(?i:json)[ \t]+)?(?i:delegate)[ \t]*)\r?\n(.*?)(^[ \t]*```[^\r\n]*$|\z)",
    )
    .unwrap()
});
static CHOICES_FENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ms)^[ \t]*```([ \t]*(?:(?i:json)[ \t]+)?(?i:choices)[ \t]*)\r?\n(.*?)(^[ \t]*```[^\r\n]*$|\z)",
    )
    .unwrap()
});

pub(crate) fn ends_with_complete_fence(content: &str) -> bool {
    let content = content.trim_end();
    if content.ends_with("```")
        && FENCE.captures_iter(content).last().is_some_and(|capture| {
            capture
                .get(3)
                .is_some_and(|closing| !closing.is_empty() && closing.end() == content.len())
        })
    {
        return true;
    }
    DELEGATE_FENCE
        .captures_iter(content)
        .last()
        .is_some_and(|capture| {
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

fn is_choices_label(label: &str) -> bool {
    let mut words = label.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(tag), None, None) => tag.eq_ignore_ascii_case("choices"),
        (Some(format), Some(tag), None) => {
            format.eq_ignore_ascii_case("json") && tag.eq_ignore_ascii_case("choices")
        }
        _ => false,
    }
}

pub fn extract_choice_questions(content: &str) -> (String, Vec<ChoiceQuestion>) {
    let mut questions = Vec::new();
    let cleaned = CHOICES_FENCE.replace_all(content, |capture: &regex::Captures<'_>| {
        let raw = capture[2].trim();
        let parsed_val = serde_json::from_str::<serde_json::Value>(raw).or_else(|_| {
            let p1 = repair_delegation_json_pass1(raw);
            serde_json::from_str::<serde_json::Value>(&p1).or_else(|_| {
                let p2 = repair_delegation_json_pass2(&p1);
                serde_json::from_str::<serde_json::Value>(&p2)
            })
        });
        if let Ok(val) = parsed_val {
            let parsed = crate::providers::parse_native_questions(&val);
            if !parsed.is_empty() {
                for q in parsed {
                    if !questions.iter().any(|existing| existing == &q) {
                        questions.push(q);
                    }
                }
                return String::new();
            }
        }
        capture[0].to_owned()
    });
    (cleaned.trim().to_owned(), questions)
}

fn extract_artifacts(reply: &Message) -> Vec<Artifact> {
    if !matches!(reply.author, Author::Agent(_)) {
        return Vec::new();
    }
    let mut artifacts = FENCE
        .captures_iter(&reply.content)
        .filter(|captures| {
            !captures[3].is_empty()
                && !is_delegation_label(&captures[1])
                && !is_choices_label(&captures[1])
        })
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
            if is_delegation_label(&captures[1]) || is_choices_label(&captures[1]) {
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

fn repair_delegation_json_pass1(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len() + 16);
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if !in_string {
            if ch == '"' {
                in_string = true;
                out.push(ch);
            } else if ch == ',' {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < chars.len() && matches!(chars[j], '}' | ']') {
                    // Drop trailing comma before closing delimiter.
                } else {
                    out.push(ch);
                }
            } else {
                out.push(ch);
            }
            i += 1;
            continue;
        }
        match ch {
            '"' => {
                in_string = false;
                out.push(ch);
                i += 1;
            }
            '\\' => {
                if let Some(&next) = chars.get(i + 1) {
                    let valid_u = next == 'u'
                        && chars
                            .get(i + 2..i + 6)
                            .is_some_and(|hex| hex.iter().all(char::is_ascii_hexdigit));
                    if matches!(next, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') || valid_u {
                        out.push('\\');
                        out.push(next);
                    } else {
                        out.push_str("\\\\");
                        match next {
                            '\n' => out.push_str("\\n"),
                            '\r' => out.push_str("\\r"),
                            '\t' => out.push_str("\\t"),
                            c if (c as u32) < 0x20 => out.push(' '),
                            c => out.push(c),
                        }
                    }
                    i += 2;
                } else {
                    out.push_str("\\\\");
                    i += 1;
                }
            }
            '\n' => {
                out.push_str("\\n");
                i += 1;
            }
            '\r' => {
                out.push_str("\\r");
                i += 1;
            }
            '\t' => {
                out.push_str("\\t");
                i += 1;
            }
            c if (c as u32) < 0x20 => {
                out.push(' ');
                i += 1;
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

fn repair_delegation_json_pass2(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len() + 16);
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if !in_string {
            if ch == '"' {
                in_string = true;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '\\' {
            out.push('\\');
            if let Some(&next) = chars.get(i + 1) {
                out.push(next);
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if ch == '"' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let closes_value = if j >= chars.len() || matches!(chars[j], ':' | '}' | ']') {
                true
            } else if chars[j] == ',' {
                let mut k = j + 1;
                while k < chars.len() && chars[k].is_whitespace() {
                    k += 1;
                }
                k >= chars.len() || matches!(chars[k], '"' | '{' | '}' | ']')
            } else {
                false
            };
            if closes_value {
                in_string = false;
                out.push('"');
            } else {
                out.push_str("\\\"");
            }
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn parse_delegation_json(json: &str) -> Vec<Result<DelegationTask>> {
    let parsed_value = serde_json::from_str::<serde_json::Value>(json).or_else(|first_err| {
        let pass1 = repair_delegation_json_pass1(json);
        serde_json::from_str::<serde_json::Value>(&pass1).or_else(|_| {
            let pass2 = repair_delegation_json_pass2(&pass1);
            serde_json::from_str::<serde_json::Value>(&pass2).map_err(|_| first_err)
        })
    });
    let entries = match parsed_value {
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
    let mut blocks = DELEGATE_FENCE.captures_iter(content).peekable();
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
                let parsed = parse_delegation_json(capture[2].trim());
                if !parsed.is_empty() && parsed.iter().all(Result::is_ok) {
                    parsed
                } else {
                    vec![Err(anyhow::anyhow!("missing closing fence"))]
                }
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

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
    )
}

fn is_cjk_stop_char(ch: char) -> bool {
    matches!(
        ch,
        '的' | '了' | '和' | '在' | '是' | '我' | '你' | '要' | '找' | '个' | '这' | '那' | '吗'
            | '呢' | '把' | '给' | '让' | '与' | '及' | '之' | '么' | '啥' | '啊' | '吧'
    )
}

pub fn tokenize_rag_query(query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |term: String| {
        let trimmed = term.trim().to_owned();
        if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
            terms.push(trimmed);
        }
    };

    let mut latin_buf = String::new();
    let mut cjk_buf: Vec<char> = Vec::new();

    let flush_latin = |buf: &mut String, push: &mut dyn FnMut(String)| {
        if !buf.is_empty() {
            let tok = std::mem::take(buf).to_ascii_lowercase();
            if tok.len() >= 2 || tok.chars().all(|c| c.is_ascii_digit()) {
                push(tok);
            }
        }
    };
    let flush_cjk = |buf: &mut Vec<char>, push: &mut dyn FnMut(String)| {
        if buf.is_empty() {
            return;
        }
        let chars = std::mem::take(buf);
        if chars.len() >= 2 {
            let whole: String = chars.iter().collect();
            push(whole);
            for window in chars.windows(2) {
                let bigram: String = window.iter().collect();
                push(bigram);
            }
        } else if chars.len() == 1 && !is_cjk_stop_char(chars[0]) {
            push(chars[0].to_string());
        }
    };

    for ch in query.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            flush_cjk(&mut cjk_buf, &mut push);
            if ch == '-' || ch == '_' || ch == '.' {
                flush_latin(&mut latin_buf, &mut push);
            } else {
                latin_buf.push(ch);
            }
        } else if is_cjk_char(ch) {
            flush_latin(&mut latin_buf, &mut push);
            if is_cjk_stop_char(ch) {
                flush_cjk(&mut cjk_buf, &mut push);
            } else {
                cjk_buf.push(ch);
            }
        } else {
            flush_latin(&mut latin_buf, &mut push);
            flush_cjk(&mut cjk_buf, &mut push);
        }
    }
    flush_latin(&mut latin_buf, &mut push);
    flush_cjk(&mut cjk_buf, &mut push);

    terms
}

fn collapse_and_truncate(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut last_ws = false;
    let mut count = 0usize;
    for ch in text.trim().chars() {
        if ch.is_whitespace() {
            if !last_ws && count > 0 {
                out.push(' ');
                count += 1;
                last_ws = true;
            }
        } else {
            out.push(ch);
            count += 1;
            last_ws = false;
        }
        if count >= max_chars {
            out.push('…');
            break;
        }
    }
    out
}

fn snippet_around_terms(text: &str, terms: &[String], max_chars: usize) -> String {
    let collapsed = collapse_and_truncate(text, 8_000);
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let lower = collapsed.to_lowercase();
    let mut best_byte: Option<usize> = None;
    for term in terms {
        if let Some(pos) = lower.find(term.as_str()) {
            best_byte = Some(best_byte.map_or(pos, |cur| cur.min(pos)));
        }
    }
    let Some(hit_byte) = best_byte else {
        return collapse_and_truncate(&collapsed, max_chars);
    };
    let chars: Vec<(usize, char)> = collapsed.char_indices().collect();
    let hit_char_idx = chars
        .binary_search_by_key(&hit_byte, |(idx, _)| *idx)
        .unwrap_or_else(|i| i.saturating_sub(1));
    let lead = max_chars / 3;
    let start_char = hit_char_idx.saturating_sub(lead);
    let end_char = (start_char + max_chars).min(chars.len());
    let start_byte = chars.get(start_char).map(|(b, _)| *b).unwrap_or(0);
    let end_byte = chars
        .get(end_char)
        .map(|(b, _)| *b)
        .unwrap_or(collapsed.len());
    let mut snippet = String::new();
    if start_char > 0 {
        snippet.push('…');
    }
    snippet.push_str(collapsed[start_byte..end_byte].trim());
    if end_char < chars.len() {
        snippet.push('…');
    }
    snippet
}

struct ScoredRagCandidate<'a> {
    session: &'a Session,
    project_name: String,
    score: f64,
    best_msg: Option<(&'a Message, String)>,
}

fn score_text_against_terms(text: &str, terms: &[String], full_lower: &str) -> (f64, usize) {
    if text.trim().is_empty() {
        return (0.0, 0);
    }
    let lower = text.to_lowercase();
    let mut score = 0.0;
    let mut matched = 0usize;
    if full_lower.chars().count() >= 2 && lower.contains(full_lower) {
        score += 12.0;
    }
    for term in terms {
        if lower.contains(term.as_str()) {
            matched += 1;
            let len_bonus = (term.chars().count().min(6) as f64) * 0.6;
            score += 1.0 + len_bonus;
        }
    }
    (score, matched)
}

fn build_session_rag_prompt(
    query: &str,
    sessions: &[Session],
    ws_names: &HashMap<PathBuf, String>,
    active_workspace: Option<&std::path::Path>,
) -> (String, Vec<RagSessionMatch>) {
    use std::fmt::Write;
    let terms = tokenize_rag_query(query);
    let full_lower = query.trim().to_lowercase();

    let scored: Vec<ScoredRagCandidate<'_>> = sessions
        .iter()
        .map(|session| {
            let project_name = ws_names
                .get(&session.workspace_path)
                .cloned()
                .or_else(|| {
                    session
                        .workspace_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "All Projects".into());

            let mut total = 0.0;
            let (title_s, _) = score_text_against_terms(&session.title, &terms, &full_lower);
            total += title_s * 5.0;

            let (proj_s, _) = score_text_against_terms(&project_name, &terms, &full_lower);
            total += proj_s * 2.6;

            if let Some(summary) = session.summary.as_deref() {
                let (sum_s, _) = score_text_against_terms(summary, &terms, &full_lower);
                total += sum_s * 3.2;
            }

            for msg in &session.sidechat_messages {
                let (sc_s, _) = score_text_against_terms(&msg.content, &terms, &full_lower);
                if sc_s > 0.0 {
                    total += sc_s * 2.8;
                }
            }

            for art in &session.artifacts {
                let (at_s, _) = score_text_against_terms(&art.title, &terms, &full_lower);
                let (ac_s, _) = score_text_against_terms(&art.content, &terms, &full_lower);
                total += at_s * 2.5 + ac_s * 0.8;
            }

            let mut best_msg: Option<(&Message, f64)> = None;
            let mut msg_total = 0.0;
            for msg in &session.messages {
                if matches!(msg.author, Author::System) {
                    continue;
                }
                let (ms, _) = score_text_against_terms(&msg.content, &terms, &full_lower);
                let att_s: f64 = msg
                    .attachments
                    .iter()
                    .map(|a| score_text_against_terms(&a.name, &terms, &full_lower).0 * 2.2)
                    .sum();
                let combined = ms + att_s;
                if combined > 0.0 {
                    msg_total += combined;
                    if best_msg.as_ref().is_none_or(|(_, prev)| combined > *prev) {
                        best_msg = Some((msg, combined));
                    }
                }
            }
            total += msg_total.min(40.0) * 1.4;

            if active_workspace.is_some_and(|w| w == session.workspace_path) && total > 0.0 {
                total += 1.5;
            }

            let best_msg_snippet = best_msg.map(|(m, _)| {
                let snippet = snippet_around_terms(&m.content, &terms, 240);
                (m, snippet)
            });

            ScoredRagCandidate {
                session,
                project_name,
                score: total,
                best_msg: best_msg_snippet,
            }
        })
        .collect();

    // Build lexical fallback matches (top 5 with positive score) in case LLM output is non-JSON.
    let mut by_score_indices: Vec<usize> = (0..scored.len()).collect();
    by_score_indices.sort_by(|&a, &b| {
        scored[b]
            .score
            .partial_cmp(&scored[a].score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let fallback_matches: Vec<RagSessionMatch> = by_score_indices
        .iter()
        .copied()
        .filter(|&i| scored[i].score > 0.0)
        .take(5)
        .map(|i| {
            let item = &scored[i];
            RagSessionMatch {
                session_id: item.session.id.clone(),
                relevance: if item.score >= 12.0 {
                    "high".into()
                } else {
                    "medium".into()
                },
                reason: format!("Matched keywords in {} ({})", item.session.title, item.project_name),
                matched_excerpt: item.best_msg.as_ref().map(|(_, s)| s.clone()),
                message_id: item.best_msg.as_ref().map(|(m, _)| m.id.clone()),
            }
        })
        .collect();

    // Hybrid candidate pool: top 26 lexical hits + most recent sessions up to 40 total,
    // so zero-keyword-overlap semantic matches are still evaluated by the LLM.
    const MAX_CANDIDATES: usize = 40;
    let mut selected_indices = Vec::new();
    let mut picked = HashSet::new();
    for &idx in by_score_indices.iter().take(26) {
        if scored[idx].score > 0.0 && picked.insert(idx) {
            selected_indices.push(idx);
        }
    }
    for idx in 0..scored.len() {
        if selected_indices.len() >= MAX_CANDIDATES {
            break;
        }
        if picked.insert(idx) {
            selected_indices.push(idx);
        }
    }

    let mut prompt = String::new();
    let _ = writeln!(prompt, "[Session Search] {query}");
    prompt.push_str(
        "You are a semantic RAG search & retrieval engine for the user's AgentDance chat sessions.\n\
         Task: Given the user's search query and the candidate session index below, identify the most relevant sessions by semantic meaning, synonyms, abbreviations, and project context (e.g., \"缺失功能汇总\" matches \"未实现清单 / 缺口 / Gap / 待补齐\", \"v5\" matches project names containing V5).\n\
         Rules:\n\
         - Do NOT run tools, shell commands, or read external files. Use ONLY the candidate index below.\n\
         - Return ONLY a single valid JSON object (no surrounding prose) with this exact schema:\n\
         {\n\
           \"answer\": \"2-3 concise sentences summarizing what was found across the matching sessions (match the query language, Chinese if Chinese). If nothing matches, briefly say so.\",\n\
           \"matches\": [\n\
             {\n\
               \"session_id\": \"exact UUID from the candidate list\",\n\
               \"relevance\": \"high\" | \"medium\",\n\
               \"reason\": \"1 concise sentence explaining why this session is relevant\",\n\
               \"matched_excerpt\": \"short relevant phrase or topic from that session\",\n\
               \"message_id\": \"exact msg_id from that session if a specific message matched, else null\"\n\
             }\n\
           ]\n\
         }\n\
         - Return at most 6 matches sorted from most relevant to least relevant. Omit clearly unrelated sessions.\n\
         - NEVER invent a session_id or message_id that does not appear verbatim below.\n\n\
         Candidate sessions:\n",
    );

    const MAX_INDEX_BYTES: usize = 28_000;
    for &idx in &selected_indices {
        if prompt.len() >= MAX_INDEX_BYTES {
            break;
        }
        let item = &scored[idx];
        let s = item.session;
        let updated = s.last_activity_at().format("%Y-%m-%d");
        let _ = writeln!(
            prompt,
            "- id: {} | project: {} | updated: {} | title: {}",
            s.id, item.project_name, updated, s.title
        );
        if let Some(summary) = s.summary.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            let _ = writeln!(prompt, "  summary: {}", collapse_and_truncate(summary, 240));
        }
        let sidechat_highlights: Vec<String> = s
            .sidechat_messages
            .iter()
            .filter(|m| !matches!(m.author, Author::System) && !m.content.trim().is_empty())
            .rev()
            .take(2)
            .map(|m| collapse_and_truncate(&m.content, 160))
            .collect();
        if !sidechat_highlights.is_empty() {
            let _ = writeln!(prompt, "  sidechat: {}", sidechat_highlights.join(" | "));
        }
        if !s.artifacts.is_empty() {
            let titles: Vec<&str> = s.artifacts.iter().take(4).map(|a| a.title.as_str()).collect();
            let _ = writeln!(prompt, "  artifacts: {}", titles.join(", "));
        }
        if let Some((msg, snippet)) = &item.best_msg {
            let _ = writeln!(prompt, "  hit[msg_id={}]: {}", msg.id, snippet);
        }
        let non_sys: Vec<&Message> = s
            .messages
            .iter()
            .filter(|m| !matches!(m.author, Author::System) && !m.content.trim().is_empty())
            .collect();
        if let Some(first) = non_sys.first() {
            if item
                .best_msg
                .as_ref()
                .is_none_or(|(hit, _)| hit.id != first.id)
            {
                let _ = writeln!(
                    prompt,
                    "  first[msg_id={}]: {}",
                    first.id,
                    collapse_and_truncate(&first.content, 160)
                );
            }
        }
        if let Some(last) = non_sys.last() {
            let already_shown = non_sys.first().is_some_and(|f| f.id == last.id)
                || item
                    .best_msg
                    .as_ref()
                    .is_some_and(|(hit, _)| hit.id == last.id);
            if !already_shown {
                let _ = writeln!(
                    prompt,
                    "  latest[msg_id={}]: {}",
                    last.id,
                    collapse_and_truncate(&last.content, 160)
                );
            }
        }
    }

    // Consume `scored` cleanly so compiler knows nothing dangles.
    drop(scored);
    (prompt, fallback_matches)
}

fn extract_json_object_balanced(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    // Prefer ```json ... ``` fenced block if present.
    if let Some(fence_start) = trimmed.find("```") {
        let after_fence = &trimmed[fence_start + 3..];
        let body_start = after_fence.find('\n').map(|i| i + 1).unwrap_or(0);
        let body = &after_fence[body_start..];
        if let Some(fence_end) = body.find("```") {
            let inner = body[..fence_end].trim();
            if let Some(obj) = scan_first_json_object(inner) {
                return Some(obj);
            }
        }
    }
    scan_first_json_object(trimmed)
}

fn scan_first_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (offset, ch) in text[start..].char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..start + offset + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

#[derive(serde::Deserialize)]
struct RawRagResponse {
    #[serde(default)]
    answer: String,
    #[serde(default)]
    matches: Vec<RawRagMatch>,
}

#[derive(serde::Deserialize)]
struct RawRagMatch {
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    relevance: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    matched_excerpt: Option<String>,
    #[serde(default)]
    message_id: Option<String>,
}

pub fn parse_session_rag_response(
    raw: &str,
    sessions: &[Session],
    fallback_matches: Vec<RagSessionMatch>,
) -> (String, Vec<RagSessionMatch>) {
    let by_id: HashMap<&str, &Session> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();

    let parsed = extract_json_object_balanced(raw)
        .and_then(|json| serde_json::from_str::<RawRagResponse>(json).ok());

    let Some(parsed) = parsed else {
        return (collapse_and_truncate(raw, 600), fallback_matches);
    };

    let mut seen = HashSet::new();
    let mut verified = Vec::new();
    for item in parsed.matches {
        let raw_id = item.session_id.trim();
        if raw_id.is_empty() {
            continue;
        }
        let resolved = by_id.get(raw_id).copied().or_else(|| {
            if raw_id.len() >= 8 {
                let mut hits = sessions.iter().filter(|s| s.id.starts_with(raw_id));
                let first = hits.next()?;
                if hits.next().is_none() {
                    Some(first)
                } else {
                    None
                }
            } else {
                None
            }
        });
        let Some(session) = resolved else {
            continue;
        };
        if !seen.insert(session.id.clone()) {
            continue;
        }
        let relevance = match item.relevance.trim().to_ascii_lowercase().as_str() {
            "high" => "high".into(),
            "low" => "low".into(),
            _ => "medium".into(),
        };
        let reason = item.reason.trim().to_owned();
        let matched_excerpt = item
            .matched_excerpt
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let message_id = item
            .message_id
            .map(|s| s.trim().to_owned())
            .filter(|mid| {
                !mid.is_empty()
                    && (session.messages.iter().any(|m| m.id == *mid)
                        || session.sidechat_messages.iter().any(|m| m.id == *mid))
            });
        verified.push(RagSessionMatch {
            session_id: session.id.clone(),
            relevance,
            reason,
            matched_excerpt,
            message_id,
        });
        if verified.len() >= 6 {
            break;
        }
    }

    (parsed.answer.trim().to_owned(), verified)
}
