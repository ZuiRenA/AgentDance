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
        let mut config: AppConfig = read_json(&self.root.join("config.json"))?.unwrap_or_default();
        config.ensure_default_workspace();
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
