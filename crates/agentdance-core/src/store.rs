use crate::{
    config::AppConfig,
    models::{Attachment, Session},
};
use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn from_env() -> Result<Self> {
        let root = std::env::var_os("AGENTDANCE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".agentdance"))
            })
            .context("set AGENTDANCE_HOME or HOME")?;
        Ok(Self::new(root))
    }

    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Dedicated scratch directory for projectless ("All Projects") sessions so they
    /// have a valid CLI working directory without being attributed to any configured project.
    pub fn general_workspace_dir(&self) -> Result<PathBuf> {
        let dir = self.root.join("general");
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    pub(crate) fn lock_sessions(&self) -> Result<File> {
        fs::create_dir_all(&self.root)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("sessions.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    pub fn load_config(&self) -> Result<AppConfig> {
        let config_path = self.root.join("config.json");
        let existing: Option<AppConfig> = read_json(&config_path)?;
        let existed = existing.is_some();
        let mut config = existing.unwrap_or_default();
        let migrated = config.migrate_legacy_defaults();
        config.ensure_default_workspace();
        if existed && migrated {
            let _ = self.save_config(&config);
        }
        Ok(config)
    }
    pub fn save_config(&self, config: &AppConfig) -> Result<()> {
        write_json(&self.root.join("config.json"), config)
    }
    pub(crate) fn session_path(&self, id: &str) -> Result<PathBuf> {
        let id = Uuid::parse_str(id).context("invalid session ID")?;
        Ok(self.root.join("sessions").join(format!("{id}.json")))
    }
    pub fn save_attachment(
        &self,
        session_id: &str,
        name: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<Attachment> {
        let session_id = Uuid::parse_str(session_id).context("invalid session ID")?;
        let directory = self.root.join("attachments").join(session_id.to_string());
        fs::create_dir_all(&directory)?;
        let directory = directory.canonicalize()?;
        let safe_name: String = name
            .chars()
            .map(|ch| {
                if ch.is_control() || "/\\:*?\"<>|".contains(ch) {
                    '_'
                } else {
                    ch
                }
            })
            .scan(0, |length, ch| {
                *length += ch.len_utf8();
                (*length <= 200).then_some(ch)
            })
            .collect();
        let safe_name = safe_name.trim_matches([' ', '.']);
        let id = Uuid::new_v4().to_string();
        let path = directory.join(format!(
            "{id}-{}",
            if safe_name.is_empty() {
                "attachment"
            } else {
                safe_name
            }
        ));
        let mut file = tempfile::NamedTempFile::new_in(&directory)?;
        file.write_all(bytes)?;
        file.persist_noclobber(&path)?;
        Ok(Attachment::from_path(id, name.into(), path, mime_type))
    }
    pub fn load_session(&self, id: &str) -> Result<Session> {
        read_json(&self.session_path(id)?)?.with_context(|| format!("session {id} does not exist"))
    }
    pub fn save_session(&self, session: &Session) -> Result<()> {
        write_json(&self.session_path(&session.id)?, session)
    }
    pub fn delete_session(&self, id: &str) -> Result<()> {
        let path = self.session_path(id)?;
        let directory = self
            .root
            .join("attachments")
            .join(Uuid::parse_str(id)?.to_string());
        match fs::remove_dir_all(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(fs::remove_file(path)?)
    }
    pub fn list_sessions(&self) -> Result<Vec<Session>> {
        let entries = match fs::read_dir(self.root.join("sessions")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut sessions: Vec<Session> = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                sessions.extend(read_json::<Session>(&path)?);
            }
        }
        sessions.sort_by(|a, b| {
            b.last_activity_at()
                .cmp(&a.last_activity_at())
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(sessions)
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match File::open(path) {
        Ok(file) => Ok(Some(
            serde_json::from_reader(io::BufReader::new(file))
                .with_context(|| format!("reading {}", path.display()))?,
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("opening {}", path.display())),
    }
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let directory = path.parent().context("missing storage directory")?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(file.as_file_mut(), value)?;
    file.as_file().sync_all()?;
    file.persist(path)
        .with_context(|| format!("saving {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        CURRENT_CONFIG_VERSION, DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD,
        DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD,
    };

    #[test]
    fn load_config_migrates_legacy_30k_config_on_disk_and_respects_later_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());

        // Missing config.json returns new defaults without writing to disk.
        let fresh = store.load_config().unwrap();
        assert_eq!(
            fresh.auto_compact.char_threshold,
            DEFAULT_AUTO_COMPACT_CHAR_THRESHOLD
        );
        assert_eq!(
            fresh.auto_compact.message_threshold,
            DEFAULT_AUTO_COMPACT_MESSAGE_THRESHOLD
        );
        assert!(!dir.path().join("config.json").exists());

        // Write a legacy v0 config with untouched 30k / 20 defaults.
        fs::write(
            dir.path().join("config.json"),
            r#"{
                "default_workspace": "/tmp/demo",
                "auto_compact": {
                    "enabled": true,
                    "message_threshold": 20,
                    "char_threshold": 30000
                }
            }"#,
        )
        .unwrap();

        let migrated = store.load_config().unwrap();
        assert_eq!(migrated.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(migrated.auto_compact.char_threshold, 500_000);
        assert_eq!(migrated.auto_compact.message_threshold, 120);

        // If user explicitly saves 30_000 / 20 after migration, reload must preserve it.
        let mut custom = migrated;
        custom.auto_compact.char_threshold = 30_000;
        custom.auto_compact.message_threshold = 20;
        store.save_config(&custom).unwrap();

        let reloaded = store.load_config().unwrap();
        assert_eq!(reloaded.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(reloaded.auto_compact.char_threshold, 30_000);
        assert_eq!(reloaded.auto_compact.message_threshold, 20);
    }
}
