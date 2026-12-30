use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fmt, path::PathBuf, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Gemini,
    Codex,
    Claude,
}

impl ProviderKind {
    pub const ALL: [Self; 3] = [Self::Gemini, Self::Codex, Self::Claude];
}
impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gemini => "gemini",
            Self::Codex => "codex",
            Self::Claude => "claude",
        })
    }
}
impl FromStr for ProviderKind {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "gemini" => Ok(Self::Gemini),
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            _ => anyhow::bail!("unknown provider {value:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    User,
    Agent(ProviderKind),
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub is_image: bool,
}

impl Attachment {
    pub fn from_path(id: String, name: String, path: PathBuf, mime_type: &str) -> Self {
        let inferred = match std::path::Path::new(&name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "svg" => "image/svg+xml",
            "bmp" => "image/bmp",
            "tif" | "tiff" => "image/tiff",
            "ico" => "image/x-icon",
            "avif" => "image/avif",
            "heic" => "image/heic",
            "heif" => "image/heif",
            "pdf" => "application/pdf",
            "json" => "application/json",
            "zip" => "application/zip",
            "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "csv" => "text/csv",
            "md" => "text/markdown",
            "txt" => "text/plain",
            _ => "application/octet-stream",
        };
        Self {
            id,
            name,
            path,
            mime_type: if mime_type.is_empty() {
                inferred
            } else {
                mime_type
            }
            .into(),
            is_image: mime_type.starts_with("image/") || inferred.starts_with("image/"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChoiceQuestion {
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub multi_select: bool,
    pub options: Vec<QuestionOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub delegated_by: Option<ProviderKind>,
    pub id: String,
    pub author: Author,
    pub content: String,
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<ChoiceQuestion>,
    pub mentions: Vec<ProviderKind>,
    pub latency_ms: Option<u64>,
    pub created_at: DateTime<Utc>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub content: String,
    pub created_by: Author,
    pub created_at: DateTime<Utc>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleSource {
    #[default]
    Default,
    Heuristic,
    Ai,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub title_source: TitleSource,
    pub workspace_path: PathBuf,
    pub messages: Vec<Message>,
    pub artifacts: Vec<Artifact>,
    #[serde(default)]
    pub provider_threads: HashMap<ProviderKind, String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub compacted_message_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sidechat_messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub sidechat_threads: HashMap<ProviderKind, String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Session {
    /// Latest timestamp of a real conversation message (user or agent), ignoring
    /// system maintenance notices (e.g. auto-compaction). Falls back to `created_at`
    /// for freshly created empty sessions.
    pub fn last_activity_at(&self) -> DateTime<Utc> {
        self.messages
            .iter()
            .filter(|message| !matches!(message.author, Author::System))
            .map(|message| message.created_at)
            .max()
            .unwrap_or(self.created_at)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatus {
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderHealth {
    pub provider: ProviderKind,
    pub binary: String,
    pub resolved_path: Option<String>,
    pub version: Option<String>,
    pub status: ProviderStatus,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageBucket {
    pub label: String,
    pub remaining_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub buckets: Vec<UsageBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageCredits {
    pub unlimited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderUsageStatus {
    Ok,
    NotLoggedIn,
    Unavailable,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderUsage {
    pub provider: ProviderKind,
    pub status: ProviderUsageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default)]
    pub groups: Vec<UsageGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<UsageCredits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub checked_at: DateTime<Utc>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveStreamSnapshot {
    pub provider: ProviderKind,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub thinking: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingSteer {
    pub id: String,
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SteerResult {
    Queued { id: String },
    NotRunning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkflowEvent {
    SessionUpdated {
        session_id: String,
        title: String,
    },
    MessageAdded {
        session_id: String,
        message: Message,
    },
    SteerQueueUpdated {
        session_id: String,
        pending: Vec<PendingSteer>,
    },
    AgentStarted {
        session_id: String,
        provider: ProviderKind,
        role: Option<String>,
    },
    AgentChunk {
        session_id: String,
        provider: ProviderKind,
        chunk: String,
    },
    AgentThinking {
        session_id: String,
        provider: ProviderKind,
        chunk: String,
    },
    AgentStreamReset {
        session_id: String,
        provider: ProviderKind,
    },
    AgentFinished {
        session_id: String,
        provider: ProviderKind,
        latency_ms: u64,
    },
    ArtifactAdded {
        session_id: String,
        artifact: Artifact,
    },
    PipelineStarted {
        run_id: String,
        preset_id: String,
        goal: String,
    },
    StageStarted {
        run_id: String,
        stage_id: String,
        stage_name: String,
    },
    StepCompleted {
        run_id: String,
        stage_id: String,
        step_id: String,
        provider: ProviderKind,
        role: String,
        output: String,
        latency_ms: u64,
    },
    PipelineCompleted {
        run_id: String,
        summary: String,
    },
    PipelineFailed {
        run_id: String,
        error: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RagSessionMatch {
    pub session_id: String,
    pub relevance: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRagSearchResult {
    pub answer: String,
    pub matches: Vec<RagSessionMatch>,
    pub provider: ProviderKind,
    pub scanned_sessions: usize,
    pub latency_ms: u64,
}
