use crate::models::ProviderKind;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, path::PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub binary: String,
    pub args: Vec<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub service_tier: Option<String>,
    /// Inactivity timeout in seconds; zero disables the watchdog.
    pub timeout_secs: u64,
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub auto_approve: bool,
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Sandbox,
    AutoReview,
    FullAccess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LanguageMode {
    #[default]
    System,
    Zh,
    En,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectWorkspace {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    #[serde(default)]
    pub agy_project_id: Option<String>,
    #[serde(default)]
    pub codex_project_id: Option<String>,
    #[serde(default)]
    pub extra_dirs: Vec<PathBuf>,
}

pub const CURRENT_CONFIG_VERSION: u32 = 2;
pub const LEGACY_DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD: usize = 20;
pub const LEGACY_DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD: usize = 30_000;
pub const DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD: usize = 120;
pub const DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD: usize = 500_000;

fn legacy_config_version() -> u32 {
    0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AutoCompactConfig {
    pub enabled: bool,
    pub message_threshold: usize,
    pub char_threshold: usize,
}
impl Default for AutoCompactConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            message_threshold: DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD,
            char_threshold: DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default = "legacy_config_version")]
    pub config_version: u32,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub lead_provider: Option<ProviderKind>,
    pub providers: HashMap<ProviderKind, ProviderConfig>,
    pub default_workspace: PathBuf,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub language: LanguageMode,
    #[serde(default)]
    pub workspaces: Vec<ProjectWorkspace>,
    #[serde(default)]
    pub active_workspace_id: Option<String>,
    #[serde(default)]
    pub auto_compact: AutoCompactConfig,
    #[serde(default = "default_true")]
    pub prevent_sleep_while_running: bool,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub file_open_apps: HashMap<String, String>,
}
impl Default for AppConfig {
    fn default() -> Self {
        let providers = ProviderKind::ALL
            .into_iter()
            .map(|kind| {
                let args = match kind {
                    ProviderKind::Codex => vec!["exec", "--skip-git-repo-check", "{prompt}"],
                    _ => vec!["-p", "{prompt}"],
                };
                let binary = match kind {
                    ProviderKind::Gemini
                        if which::which("gemini").is_err() && which::which("agy").is_ok() =>
                    {
                        "agy".to_owned()
                    }
                    _ => kind.to_string(),
                };
                (
                    kind,
                    ProviderConfig {
                        binary,
                        args: args.into_iter().map(String::from).collect(),
                        model: None,
                        reasoning_effort: None,
                        service_tier: None,
                        timeout_secs: 900,
                        enabled: true,
                        auto_approve: true,
                    },
                )
            })
            .collect();
        let mut config = Self {
            config_version: CURRENT_CONFIG_VERSION,
            proxy_url: None,
            providers,
            lead_provider: None,
            default_workspace: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            theme: ThemeMode::default(),
            language: LanguageMode::default(),
            workspaces: Vec::new(),
            active_workspace_id: None,
            auto_compact: AutoCompactConfig::default(),
            prevent_sleep_while_running: true,
            permission_mode: None,
            file_open_apps: HashMap::new(),
        };
        config.ensure_default_workspace();
        config
    }
}
impl AppConfig {
    /// One-time migration for persisted config files written with the old 30k / 20 defaults.
    /// Preserves any customized thresholds and never overwrites values once `config_version >= 2`.
    pub fn migrate_legacy_defaults(&mut self) -> bool {
        if self.config_version >= CURRENT_CONFIG_VERSION {
            return false;
        }
        if self.auto_compact.char_threshold == LEGACY_DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD {
            self.auto_compact.char_threshold = DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD;
            if self.auto_compact.message_threshold == LEGACY_DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD
            {
                self.auto_compact.message_threshold = DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD;
            }
        }
        self.config_version = CURRENT_CONFIG_VERSION;
        true
    }

    pub fn enabled_providers(&self) -> Vec<ProviderKind> {
        ProviderKind::ALL
            .into_iter()
            .filter(|p| self.providers.get(p).is_some_and(|c| c.enabled))
            .collect()
    }
    pub fn effective_lead(&self) -> Option<ProviderKind> {
        let enabled = self.enabled_providers();
        self.lead_provider
            .filter(|p| enabled.contains(p))
            .or_else(|| enabled.first().copied())
    }
    pub fn ensure_default_workspace(&mut self) {
        if self.workspaces.is_empty() {
            let path = self.default_workspace.clone();
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned();
            let id = "default".to_owned();
            self.active_workspace_id = Some(id.clone());
            self.workspaces.push(ProjectWorkspace {
                id,
                name,
                path,
                agy_project_id: None,
                codex_project_id: None,
                extra_dirs: Vec::new(),
            });
        }
    }

    pub fn gemini_cli_presets() -> [CliPreset; 2] {
        ["gemini", "agy"].map(|binary| CliPreset {
            binary,
            args: ["-p", "{prompt}"],
        })
    }

    pub fn mcp_snippets(binary_path: &str) -> McpSnippets {
        let json = json!({"mcpServers": {"agentdance": {"command": binary_path, "args": ["mcp"]}}});
        let json = serde_json::to_string_pretty(&json).expect("JSON value is serializable");
        let command = binary_path
            .chars()
            .map(|ch| match ch {
                '"' => "\\\"".to_owned(),
                '\\' => "\\\\".to_owned(),
                ch if ch.is_control() => format!("\\u{:04X}", u32::from(ch)),
                ch => ch.to_string(),
            })
            .collect::<String>();
        McpSnippets {
            claude_code: json.clone(),
            gemini_cli: json,
            codex_cli: format!(
                "[mcp_servers.agentdance]\ncommand = \"{command}\"\nargs = [\"mcp\"]\n"
            ),
        }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct CliPreset {
    pub binary: &'static str,
    pub args: [&'static str; 2],
}

#[derive(Debug, Clone, Serialize)]
pub struct McpSnippets {
    pub claude_code: String,
    pub codex_cli: String,
    pub gemini_cli: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_seeds_workspace_from_saved_path() {
        let mut config: AppConfig =
            serde_json::from_value(json!({"default_workspace": "/tmp/legacy-project"})).unwrap();
        assert_eq!(config.theme, ThemeMode::System);
        assert_eq!(config.language, LanguageMode::System);
        assert_eq!(config.auto_compact, AutoCompactConfig::default());
        assert_eq!(
            config.auto_compact.char_threshold,
            DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD
        );
        assert_eq!(
            config.auto_compact.message_threshold,
            DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD
        );
        assert!(config.prevent_sleep_while_running);
        config.ensure_default_workspace();
        config.ensure_default_workspace();
        let [workspace] = config.workspaces.as_slice() else {
            panic!("expected one seeded workspace");
        };
        assert_eq!(workspace.name, "legacy-project");
        assert_eq!(workspace.path, config.default_workspace);
        assert_eq!(config.active_workspace_id.as_ref(), Some(&workspace.id));
    }

    #[test]
    fn migrates_untouched_legacy_30k_default_to_500k_once() {
        let mut config: AppConfig = serde_json::from_value(json!({
            "default_workspace": "/tmp/project",
            "auto_compact": {
                "enabled": true,
                "message_threshold": 20,
                "char_threshold": 30000
            }
        }))
        .unwrap();
        assert_eq!(config.config_version, 0);
        assert!(config.migrate_legacy_defaults());
        assert_eq!(config.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(config.auto_compact.char_threshold, 500_000);
        assert_eq!(config.auto_compact.message_threshold, 120);
        // Second call is a no-op even if the user later chooses 30_000 intentionally.
        config.auto_compact.char_threshold = 30_000;
        config.auto_compact.message_threshold = 20;
        assert!(!config.migrate_legacy_defaults());
        assert_eq!(config.auto_compact.char_threshold, 30_000);
        assert_eq!(config.auto_compact.message_threshold, 20);
    }

    #[test]
    fn migration_preserves_custom_auto_compact_thresholds() {
        let mut config: AppConfig = serde_json::from_value(json!({
            "default_workspace": "/tmp/project",
            "auto_compact": {
                "enabled": false,
                "message_threshold": 40,
                "char_threshold": 80000
            }
        }))
        .unwrap();
        assert!(config.migrate_legacy_defaults());
        assert_eq!(config.config_version, CURRENT_CONFIG_VERSION);
        assert!(!config.auto_compact.enabled);
        assert_eq!(config.auto_compact.message_threshold, 40);
        assert_eq!(config.auto_compact.char_threshold, 80_000);
    }
}
