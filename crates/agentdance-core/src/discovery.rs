//! Read-only desktop project discovery and workspace mapping.
use crate::{
    config::{AppConfig, ProjectWorkspace},
    models::ProviderKind,
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

const DEFAULT_AGY_CLI_PROJECT: &str = "default-cli-project";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredProject {
    pub name: String,
    pub path: PathBuf,
    pub agy_project_id: Option<String>,
    pub codex_project_id: Option<String>,
    pub extra_dirs: Vec<PathBuf>,
}

pub fn normalized_path(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| path.components().collect())
}
fn basename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub fn parse_codex_projects(json: &str) -> Result<Vec<DiscoveredProject>> {
    let value: serde_json::Value = serde_json::from_str(json)?;
    let mut projects = Vec::new();
    if let Some(entries) = value.get("local-projects").and_then(|v| v.as_object()) {
        for (id, entry) in entries {
            let roots: Vec<PathBuf> = entry
                .get("rootPaths")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
            if let Some(path) = roots.first() {
                projects.push(DiscoveredProject {
                    name: entry
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| basename(path)),
                    path: path.clone(),
                    codex_project_id: Some(id.clone()),
                    agy_project_id: None,
                    extra_dirs: roots[1..].to_vec(),
                });
            }
        }
    }
    Ok(projects)
}
fn decode_uri(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    // Only local absolute file URIs are workspace directories.
    let raw = raw.strip_prefix("localhost").unwrap_or(raw);
    if !raw.starts_with('/') {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut decoded = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    if path.contains('\0') {
        return None;
    }
    Some(PathBuf::from(path))
}
pub fn parse_agy_projects(json: &str) -> Result<Vec<DiscoveredProject>> {
    #[derive(Deserialize)]
    struct Row {
        project_id: String,
        workspace_uris: String,
    }
    let rows: Vec<Row> = serde_json::from_str(json)?;
    let mut projects = Vec::new();
    for row in rows {
        if matches!(
            row.project_id.as_str(),
            "" | "outside-of-project" | DEFAULT_AGY_CLI_PROJECT
        ) {
            continue;
        }
        let Ok(uris) = serde_json::from_str::<Vec<String>>(&row.workspace_uris) else {
            continue;
        };
        let paths: Vec<_> = uris
            .iter()
            .filter_map(|uri| decode_uri(uri))
            .filter(|path| {
                !path
                    .components()
                    .zip(path.components().skip(1))
                    .any(|(parent, child)| {
                        parent.as_os_str() == ".agentdance" && child.as_os_str() == "attachments"
                    })
            })
            .collect();
        if let Some(path) = paths.first() {
            projects.push(DiscoveredProject {
                name: basename(path),
                path: path.clone(),
                agy_project_id: Some(row.project_id),
                codex_project_id: None,
                extra_dirs: paths[1..].to_vec(),
            });
        }
    }
    Ok(projects)
}
fn merge_dirs(target: &mut Vec<PathBuf>, source: &[PathBuf], primary: &Path) {
    let primary = normalized_path(primary);
    for path in source {
        let key = normalized_path(path);
        if key != primary && !target.iter().any(|p| normalized_path(p) == key) {
            target.push(path.clone());
        }
    }
}
pub fn merge_projects(
    projects: impl IntoIterator<Item = DiscoveredProject>,
) -> Vec<DiscoveredProject> {
    let mut merged: Vec<DiscoveredProject> = Vec::new();
    for mut project in projects {
        let dirs = std::mem::take(&mut project.extra_dirs);
        merge_dirs(&mut project.extra_dirs, &dirs, &project.path);
        if let Some(existing) = merged
            .iter_mut()
            .find(|p| normalized_path(&p.path) == normalized_path(&project.path))
        {
            if project.codex_project_id.is_some() && project.name != basename(&project.path) {
                existing.name = project.name.clone();
            }
            // AGY rows arrive in preference order. Keep the first binding.
            if existing.agy_project_id.is_none() {
                existing.agy_project_id = project.agy_project_id;
            }
            if project.codex_project_id.is_some() {
                existing.codex_project_id = project.codex_project_id;
            }
            merge_dirs(
                &mut existing.extra_dirs,
                &project.extra_dirs,
                &existing.path,
            );
        } else {
            merged.push(project);
        }
    }
    merged
}
pub fn merge_discovered_into_config(
    config: &mut AppConfig,
    discovered: &[DiscoveredProject],
    import_new: bool,
) -> bool {
    let before = config.workspaces.clone();
    for workspace in &mut config.workspaces {
        if workspace.agy_project_id.as_deref() == Some(DEFAULT_AGY_CLI_PROJECT) {
            workspace.agy_project_id = None;
        }
    }
    let discovered = discovered.iter().cloned().map(|mut project| {
        if project.agy_project_id.as_deref() == Some(DEFAULT_AGY_CLI_PROJECT) {
            project.agy_project_id = None;
        }
        project
    });
    for project in merge_projects(discovered) {
        if let Some(workspace) = config
            .workspaces
            .iter_mut()
            .find(|p| normalized_path(&p.path) == normalized_path(&project.path))
        {
            if project.agy_project_id.is_some() {
                workspace.agy_project_id = project.agy_project_id;
            }
            if project.codex_project_id.is_some() {
                workspace.codex_project_id = project.codex_project_id;
            }
            merge_dirs(
                &mut workspace.extra_dirs,
                &project.extra_dirs,
                &workspace.path,
            );
        } else if import_new && project.path.exists() {
            config.workspaces.push(ProjectWorkspace {
                id: uuid::Uuid::new_v4().to_string(),
                name: project.name,
                path: project.path,
                agy_project_id: project.agy_project_id,
                codex_project_id: project.codex_project_id,
                extra_dirs: project.extra_dirs,
            });
        }
    }
    config.workspaces != before
}
pub fn discover_projects() -> Result<Vec<DiscoveredProject>> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(Vec::new());
    };
    discover_projects_at(&home)
}

const AGY_PROJECTS_SQL: &str =
    "SELECT project_id, workspace_uris FROM conversation_summaries
     WHERE project_id NOT IN ('', 'outside-of-project', 'default-cli-project')
       AND workspace_uris != ''
     ORDER BY CASE WHEN source = '' THEN 0 ELSE 1 END, last_modified_time DESC;";

fn sqlite_immutable_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut encoded = String::with_capacity(raw.len() + 32);
    encoded.push_str("file:");
    for ch in raw.chars() {
        match ch {
            '%' => encoded.push_str("%25"),
            '?' => encoded.push_str("%3F"),
            '#' => encoded.push_str("%23"),
            other => encoded.push(other),
        }
    }
    encoded.push_str("?mode=ro&immutable=1");
    encoded
}

fn copy_sqlite_with_sidecars(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::copy(src, dst)?;
    for suffix in ["-wal", "-shm"] {
        let mut src_sidecar = src.as_os_str().to_os_string();
        src_sidecar.push(suffix);
        let src_sidecar = PathBuf::from(src_sidecar);
        if src_sidecar.is_file() {
            let mut dst_sidecar = dst.as_os_str().to_os_string();
            dst_sidecar.push(suffix);
            let _ = std::fs::copy(&src_sidecar, PathBuf::from(dst_sidecar));
        }
    }
    Ok(())
}

fn run_sqlite_query(
    db_arg: &std::ffi::OsStr,
    readonly: bool,
    cwd: &Path,
) -> Result<std::process::Output> {
    let mut cmd = Command::new("/usr/bin/sqlite3");
    if readonly {
        cmd.arg("-readonly");
    }
    cmd.args(["-json", "-cmd", ".timeout 2000"])
        .arg(db_arg)
        .arg(AGY_PROJECTS_SQL)
        .current_dir(cwd)
        .output()
        .context("reading AGY projects")
}

fn query_agy_projects_json(agy: &Path) -> Result<String> {
    let temp_root = std::env::temp_dir();

    // Fast path: direct read-only query with busy timeout.
    let direct = run_sqlite_query(agy.as_os_str(), true, &temp_root)?;
    if direct.status.success() {
        return Ok(String::from_utf8(direct.stdout)?);
    }
    let direct_err = String::from_utf8_lossy(&direct.stderr).trim().to_owned();

    // Fallback 1: snapshot DB + optional WAL/SHM sidecars into a writable temp dir.
    // WAL-mode SQLite databases opened with -readonly fail with SQLITE_CANTOPEN (14)
    // whenever -shm is absent, locked, or cannot be created in the source directory.
    if let Ok(snapshot_dir) = tempfile::tempdir() {
        let snapshot_db = snapshot_dir.path().join("conversation_summaries.db");
        if copy_sqlite_with_sidecars(agy, &snapshot_db).is_ok() {
            if let Ok(snap_out) =
                run_sqlite_query(snapshot_db.as_os_str(), false, snapshot_dir.path())
            {
                if snap_out.status.success() {
                    return Ok(String::from_utf8(snap_out.stdout)?);
                }
            }
            // Fallback 2: read main snapshot DB in immutable mode (ignoring any mid-rotation WAL).
            let uri = sqlite_immutable_uri(&snapshot_db);
            if let Ok(imm_out) =
                run_sqlite_query(std::ffi::OsStr::new(&uri), false, snapshot_dir.path())
            {
                if imm_out.status.success() {
                    return Ok(String::from_utf8(imm_out.stdout)?);
                }
            }
        }
    }

    // Fallback 3: immutable URI directly on the source file.
    let uri = sqlite_immutable_uri(agy);
    if let Ok(imm_out) = run_sqlite_query(std::ffi::OsStr::new(&uri), false, &temp_root) {
        if imm_out.status.success() {
            return Ok(String::from_utf8(imm_out.stdout)?);
        }
    }

    anyhow::bail!("AGY project query failed: {direct_err}");
}

pub fn discover_projects_at(home: &Path) -> Result<Vec<DiscoveredProject>> {
    let mut projects = Vec::new();
    let codex = home.join(".codex/.codex-global-state.json");
    if codex.exists() {
        projects.extend(parse_codex_projects(&std::fs::read_to_string(codex)?)?);
    }
    let agy = home.join(".gemini/antigravity/conversation_summaries.db");
    if agy.exists() {
        let stdout = query_agy_projects_json(&agy)?;
        if !stdout.trim().is_empty() {
            projects.extend(parse_agy_projects(&stdout)?);
        }
    }
    Ok(merge_projects(projects))
}

#[derive(Debug, Clone, serde::Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelOption {
    #[serde(default)]
    pub label: Option<String>,
    pub id: String,
    pub efforts: Vec<String>,
}
#[derive(Debug, Clone, serde::Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderModelCatalog {
    pub models: Vec<ModelOption>,
    pub default_efforts: Vec<String>,
}
fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| (*s).to_owned()).collect()
}
pub fn parse_codex_model_options(json: &str) -> Result<Vec<ModelOption>> {
    let value: serde_json::Value = serde_json::from_str(json)?;
    let mut models: Vec<ModelOption> = Vec::new();
    for entry in value
        .get("models")
        .unwrap_or(&value)
        .as_array()
        .into_iter()
        .flatten()
    {
        let id = entry
            .get("slug")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                entry
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        if let Some(id) = id {
            let mut efforts = Vec::new();
            for level in entry["supported_reasoning_levels"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if let Some(effort) = level
                    .as_str()
                    .or_else(|| level["effort"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !efforts.iter().any(|s| s == effort) {
                        efforts.push(effort.to_owned());
                    }
                }
            }
            if efforts.is_empty() {
                efforts = strings(&["low", "medium", "high", "xhigh", "max"]);
            }
            if !models.iter().any(|m| m.id == id) {
                models.push(ModelOption {
                    id: id.into(),
                    label: None,
                    efforts,
                });
            }
        }
    }
    Ok(models)
}
pub fn parse_codex_models(json: &str) -> Result<Vec<String>> {
    Ok(parse_codex_model_options(json)?
        .into_iter()
        .map(|m| m.id)
        .collect())
}
fn include_model(catalog: &mut ProviderModelCatalog, id: &str, first: bool) {
    let id = id.trim();
    if !id.is_empty()
        && !catalog
            .models
            .iter()
            .any(|m| m.id == id || m.label.as_deref() == Some(id))
    {
        let option = ModelOption {
            id: id.into(),
            label: None,
            efforts: catalog.default_efforts.clone(),
        };
        if first {
            catalog.models.insert(0, option);
        } else {
            catalog.models.push(option);
        }
    }
}
pub fn discover_provider_models(
    config: &AppConfig,
) -> std::collections::HashMap<crate::models::ProviderKind, ProviderModelCatalog> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    discover_provider_models_at(config, &home)
}
/// Explicit home directory keeps discovery fixtures isolated from the process environment.
pub fn discover_provider_models_at(
    config: &AppConfig,
    home: &Path,
) -> std::collections::HashMap<crate::models::ProviderKind, ProviderModelCatalog> {
    use crate::models::ProviderKind::{Claude, Codex, Gemini};
    let agy = config
        .providers
        .get(&Gemini)
        .is_some_and(|p| Path::new(&p.binary).file_name().is_some_and(|n| n == "agy"));
    let mut catalogs = std::collections::HashMap::new();
    for (kind, defaults, base) in [
        (
            Codex,
            strings(&["low", "medium", "high", "xhigh", "max", "ultra"]),
            vec![],
        ),
        (
            Gemini,
            strings(&["low", "medium", "high", "xhigh", "max"]),
            strings(&[
                "gemini-3.1-pro",
                "gemini-3.1-flash",
                "gemini-3-pro",
                "gemini-3-flash",
                "gemini-2.5-pro",
                "gemini-2.5-flash",
            ]),
        ),
        (
            Claude,
            strings(&["low", "medium", "high", "max"]),
            strings(&[
                "opus",
                "sonnet",
                "haiku",
                "claude-opus-4-6",
                "claude-sonnet-4-6",
                "claude-opus-4-5",
                "claude-sonnet-4-5",
                "claude-haiku-4-5",
            ]),
        ),
    ] {
        let mut catalog = ProviderModelCatalog {
            models: vec![],
            default_efforts: defaults,
        };
        if kind == Codex {
            catalog.models = std::fs::read_to_string(home.join(".codex/models_cache.json"))
                .ok()
                .and_then(|s| parse_codex_model_options(&s).ok())
                .unwrap_or_default();
            if let Ok(text) = std::fs::read_to_string(home.join(".codex/config.toml")) {
                if let Ok(value) = toml::from_str::<toml::Table>(&text) {
                    if let Some(model) = value.get("model").and_then(|v| v.as_str()) {
                        include_model(&mut catalog, model, true);
                    }
                }
            }
        }
        if kind == Gemini && agy {
            let cached = std::fs::read_to_string(home.join(".agentdance/agy_models_cache.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<Vec<ModelOption>>(&s).ok())
                .filter(|models| !models.is_empty());
            if let Some(models) = cached {
                catalog.models = models;
            } else {
                for model in [
                    "Gemini 4 Neon (High)",
                    "Gemini 4 Neon (Medium)",
                    "Gemini 4 Neon (Low)",
                ] {
                    include_model(&mut catalog, model, false);
                }
                for model in base {
                    include_model(&mut catalog, &model, false);
                }
            }
        } else {
            for model in base {
                include_model(&mut catalog, &model, false);
            }
        }
        let settings = match kind {
            Gemini => Some(".gemini/antigravity-cli/settings.json"),
            Claude => Some(".claude/settings.json"),
            _ => None,
        };
        if let Some(path) = settings {
            if let Some(model) = std::fs::read_to_string(home.join(path))
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| v["model"].as_str().map(str::to_owned))
            {
                // Active local setting belongs at the front, retaining model metadata.
                if let Some(index) = catalog
                    .models
                    .iter()
                    .position(|m| m.id == model || m.label.as_deref() == Some(model.as_str()))
                {
                    let option = catalog.models.remove(index);
                    catalog.models.insert(0, option);
                } else {
                    include_model(&mut catalog, &model, true);
                }
            }
        }
        if let Some(model) = config.providers.get(&kind).and_then(|p| p.model.as_deref()) {
            include_model(&mut catalog, model, true);
        }
        catalogs.insert(kind, catalog);
    }
    catalogs
}
pub async fn refresh_provider_models(
    config: &AppConfig,
) -> std::collections::HashMap<crate::models::ProviderKind, ProviderModelCatalog> {
    use crate::models::ProviderKind::Gemini;
    let mut catalogs = discover_provider_models(config);
    if let Some(provider) = config
        .providers
        .get(&Gemini)
        .filter(|p| p.enabled && Path::new(&p.binary).file_name().is_some_and(|n| n == "agy"))
    {
        let mut command = tokio::process::Command::new(&provider.binary);
        command
            .arg("models")
            .kill_on_drop(true)
            .env("PATH", crate::providers::execution_path())
            .envs(crate::proxy::proxy_env_for_config(config));
        if let Ok(Ok(output)) =
            tokio::time::timeout(std::time::Duration::from_secs(25), command.output()).await
        {
            if output.status.success() {
                let models = parse_agy_models_output(&String::from_utf8_lossy(&output.stdout));
                if !models.is_empty() {
                    if let Some(cache_path) = std::env::var_os("AGENTDANCE_HOME")
                        .map(PathBuf::from)
                        .or_else(|| {
                            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".agentdance"))
                        })
                        .map(|root| root.join("agy_models_cache.json"))
                    {
                        if let Some(parent) = cache_path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        if let Ok(bytes) = serde_json::to_vec_pretty(&models) {
                            let _ = std::fs::write(&cache_path, bytes);
                        }
                    }
                    let catalog = catalogs.get_mut(&Gemini).unwrap();
                    catalog.models = models;
                    if let Some(model) = provider.model.as_deref() {
                        include_model(catalog, model, false);
                    }
                }
            }
        }
    }
    catalogs
}

pub fn parse_agy_models_output(stdout: &str) -> Vec<ModelOption> {
    let ansi = regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap();
    let mut models: Vec<ModelOption> = Vec::new();
    for line in stdout.lines() {
        let clean = ansi.replace_all(line, "");
        let line = clean.trim().trim_start_matches(['*', '•', '-', '✓']).trim();
        let (id, label) = line.split_once('\t').map_or((line, None), |(id, label)| {
            (
                id.trim(),
                Some(label.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            )
        });
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c))
        {
            continue;
        }
        if !id.contains('-') || id.eq_ignore_ascii_case("error:") {
            continue;
        }
        if let Some(existing) = models.iter_mut().find(|m| m.id == id) {
            if label.is_some() {
                existing.label = label;
            }
        } else {
            models.push(ModelOption {
                id: id.to_owned(),
                label,
                efforts: vec![],
            });
        }
    }
    models
}

#[derive(Debug, Clone, serde::Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredSkill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub providers: Vec<ProviderKind>,
    pub scope: String,
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return trimmed[1..trimmed.len() - 1].trim().to_owned();
    }
    trimmed.to_owned()
}

pub(crate) fn parse_skill_frontmatter(content: &str, fallback_name: &str) -> (String, String) {
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut lines = content.lines();
    if lines.next().is_some_and(|line| line.trim() == "---") {
        let mut active_multiline: Option<String> = None;
        let mut multiline_parts: Vec<String> = Vec::new();
        for line in lines {
            if line.trim() == "---" {
                break;
            }
            if let Some(ref field) = active_multiline {
                if line.starts_with(' ') || line.starts_with('\t') || line.trim().is_empty() {
                    let piece = line.trim();
                    if !piece.is_empty() {
                        multiline_parts.push(piece.to_owned());
                    }
                    continue;
                }
                if field == "description" && !multiline_parts.is_empty() {
                    description = Some(multiline_parts.join(" "));
                }
                active_multiline = None;
                multiline_parts.clear();
            }
            let Some((key, val)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let val = val.trim();
            if key == "name" && !val.is_empty() {
                name = Some(unquote_yaml_scalar(val));
            } else if key == "description" {
                if matches!(val, ">" | "|" | ">-" | "|-") {
                    active_multiline = Some("description".into());
                    multiline_parts.clear();
                } else if !val.is_empty() {
                    description = Some(unquote_yaml_scalar(val));
                }
            }
        }
        if active_multiline.as_deref() == Some("description") && !multiline_parts.is_empty() {
            description = Some(multiline_parts.join(" "));
        }
    }
    let final_name = name
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_name.to_owned());
    let final_desc = description.unwrap_or_default();
    (final_name, final_desc)
}

fn scan_skill_root(
    root: &Path,
    providers: &[ProviderKind],
    scope: &str,
    skills: &mut HashMap<String, DiscoveredSkill>,
) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for entry_path in dirs {
        let Some(dir_name) = entry_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if dir_name.starts_with('.') {
            continue;
        }
        let skill_md = entry_path.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        let (name, description) = parse_skill_frontmatter(&raw, dir_name);
        let key = name.to_ascii_lowercase();
        let resolved_path = std::fs::canonicalize(&skill_md).unwrap_or(skill_md);
        if let Some(existing) = skills.get_mut(&key) {
            for &provider in providers {
                if !existing.providers.contains(&provider) {
                    existing.providers.push(provider);
                }
            }
            if existing.description.is_empty() && !description.is_empty() {
                existing.description = description;
            }
        } else {
            skills.insert(
                key,
                DiscoveredSkill {
                    name,
                    description,
                    path: resolved_path,
                    providers: providers.to_vec(),
                    scope: scope.to_owned(),
                },
            );
        }
    }
}

pub fn discover_skills(workspace: &Path) -> Vec<DiscoveredSkill> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    discover_skills_at(&home, workspace)
}

pub fn discover_skills_at(home: &Path, workspace: &Path) -> Vec<DiscoveredSkill> {
    let mut map: HashMap<String, DiscoveredSkill> = HashMap::new();
    let both = [ProviderKind::Gemini, ProviderKind::Codex];
    let gemini_only = [ProviderKind::Gemini];
    let codex_only = [ProviderKind::Codex];

    // Highest priority: workspace-local skills
    if workspace.is_dir() {
        scan_skill_root(&workspace.join(".agents/skills"), &both, "workspace", &mut map);
        scan_skill_root(&workspace.join(".gemini/skills"), &gemini_only, "workspace", &mut map);
        scan_skill_root(&workspace.join(".codex/skills"), &codex_only, "workspace", &mut map);
    }

    // User global skills
    if !home.as_os_str().is_empty() {
        scan_skill_root(&home.join(".agents/skills"), &both, "global", &mut map);
        scan_skill_root(&home.join(".codex/skills"), &codex_only, "global", &mut map);
        scan_skill_root(&home.join(".codex/skills/.system"), &codex_only, "builtin", &mut map);
        scan_skill_root(&home.join(".gemini/skills"), &gemini_only, "global", &mut map);
        scan_skill_root(
            &home.join(".gemini/antigravity/skills"),
            &gemini_only,
            "global",
            &mut map,
        );
        scan_skill_root(
            &home.join(".gemini/antigravity-cli/skills"),
            &gemini_only,
            "global",
            &mut map,
        );
        scan_skill_root(
            &home.join(".gemini/antigravity/builtin/skills"),
            &gemini_only,
            "builtin",
            &mut map,
        );
        scan_skill_root(
            &home.join(".gemini/antigravity-cli/builtin/skills"),
            &gemini_only,
            "builtin",
            &mut map,
        );
    }

    let mut list: Vec<DiscoveredSkill> = map.into_values().collect();
    list.sort_by(|a, b| {
        let rank = |scope: &str| match scope {
            "workspace" => 0,
            "global" => 1,
            _ => 2,
        };
        rank(&a.scope)
            .cmp(&rank(&b.scope))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    list
}
