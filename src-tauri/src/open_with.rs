use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct OpenWithApp {
    pub name: String,
    pub path: String,
    pub is_default: bool,
    pub is_system_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FileOpenWithInfo {
    pub resolved_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configured_app: Option<String>,
    pub apps: Vec<OpenWithApp>,
}

pub(crate) fn file_extension_key(path: &Path) -> String {
    if path.is_dir() {
        return "folder".into();
    }
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "*".into())
}

pub(crate) fn configured_app_for_path<'a>(
    file_open_apps: &'a HashMap<String, String>,
    path: &Path,
) -> Option<&'a str> {
    let key = file_extension_key(path);
    file_open_apps
        .get(&key)
        .or_else(|| {
            if key != "folder" {
                file_open_apps.get("*")
            } else {
                None
            }
        })
        .map(String::as_str)
        .filter(|app| !app.trim().is_empty() && Path::new(app).exists())
}

#[derive(Deserialize)]
struct RawAppEntry {
    name: String,
    path: String,
}

#[derive(Deserialize)]
struct RawMacPayload {
    default_app: Option<String>,
    #[serde(default)]
    apps: Vec<RawAppEntry>,
}

#[cfg(target_os = "macos")]
fn query_macos_apps(path: &Path) -> Option<RawMacPayload> {
    use std::ffi::{c_char, CStr, CString};

    extern "C" {
        fn agy_list_apps_for_file(path: *const c_char) -> *mut c_char;
        fn agy_free_string(ptr: *mut c_char);
    }

    let c_path = CString::new(path.to_string_lossy().as_bytes()).ok()?;
    let raw_ptr = unsafe { agy_list_apps_for_file(c_path.as_ptr()) };
    if raw_ptr.is_null() {
        return None;
    }
    let json = unsafe { CStr::from_ptr(raw_ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { agy_free_string(raw_ptr) };
    serde_json::from_str::<RawMacPayload>(&json).ok()
}

#[cfg(not(target_os = "macos"))]
fn query_macos_apps(_path: &Path) -> Option<RawMacPayload> {
    None
}

fn app_display_name(app_path: &str) -> String {
    Path::new(app_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(app_path)
        .to_owned()
}

pub(crate) fn list_apps_for_file(
    resolved_path: &Path,
    file_open_apps: &HashMap<String, String>,
) -> FileOpenWithInfo {
    let ext_key = file_extension_key(resolved_path);
    let extension = (ext_key != "*" && ext_key != "folder").then_some(ext_key.clone());
    let configured_app = file_open_apps
        .get(&ext_key)
        .filter(|app| !app.trim().is_empty() && Path::new(app).exists())
        .cloned();

    let raw = query_macos_apps(resolved_path);
    let system_default = raw.as_ref().and_then(|r| r.default_app.clone());
    let mut seen = HashSet::<String>::new();
    let mut entries: Vec<RawAppEntry> = Vec::new();

    if let Some(ref cfg_app) = configured_app {
        if seen.insert(cfg_app.clone()) {
            entries.push(RawAppEntry {
                name: app_display_name(cfg_app),
                path: cfg_app.clone(),
            });
        }
    }

    if let Some(payload) = raw {
        for app in payload.apps {
            if seen.insert(app.path.clone()) {
                entries.push(app);
            }
        }
    }

    // Include popular installed code/markdown/browser apps on macOS so editors
    // that did not register an exotic extension remain one click away.
    #[cfg(target_os = "macos")]
    {
        const COMMON_APPS: &[&str] = &[
            "/Applications/Antigravity.app",
            "/Applications/Cursor.app",
            "/Applications/Visual Studio Code.app",
            "/Applications/Zed.app",
            "/Applications/Windsurf.app",
            "/Applications/Typora.app",
            "/Applications/Android Studio.app",
            "/Applications/Xcode.app",
            "/Applications/Sublime Text.app",
            "/Applications/Google Chrome.app",
        ];
        for &candidate in COMMON_APPS {
            if Path::new(candidate).exists() && seen.insert(candidate.to_owned()) {
                entries.push(RawAppEntry {
                    name: app_display_name(candidate),
                    path: candidate.to_owned(),
                });
            }
        }
    }

    let mut apps: Vec<OpenWithApp> = entries
        .into_iter()
        .map(|entry| {
            let is_system_default = system_default
                .as_deref()
                .is_some_and(|def| def == entry.path);
            let is_default = configured_app
                .as_deref()
                .map_or(is_system_default, |cfg| cfg == entry.path);
            OpenWithApp {
                name: entry.name,
                path: entry.path,
                is_default,
                is_system_default,
            }
        })
        .collect();

    apps.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| b.is_system_default.cmp(&a.is_system_default))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    FileOpenWithInfo {
        resolved_path: resolved_path.to_string_lossy().into_owned(),
        extension,
        configured_app,
        apps,
    }
}

pub(crate) fn open_path_with_app(path: &Path, app_path: Option<&str>) -> Result<(), String> {
    let mut cmd = std::process::Command::new("/usr/bin/open");
    if let Some(app) = app_path.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.arg("-a").arg(app);
    }
    let output = cmd.arg(path).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "Unable to open file: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("agy-open-with-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn file_extension_key_normalizes_case_and_folders() {
        let dir = TestDir::new();
        assert_eq!(file_extension_key(dir.path()), "folder");
        assert_eq!(file_extension_key(Path::new("/tmp/README.MD")), "md");
        assert_eq!(file_extension_key(Path::new("/tmp/Makefile")), "*");
    }

    #[test]
    fn configured_app_for_path_resolves_extension_and_fallback() {
        let dir = TestDir::new();
        let fake_app = dir.path().join("MyEditor.app");
        std::fs::create_dir(&fake_app).unwrap();
        let app_str = fake_app.to_string_lossy().into_owned();

        let mut map = HashMap::new();
        map.insert("md".into(), app_str.clone());
        assert_eq!(
            configured_app_for_path(&map, Path::new("/tmp/notes.md")),
            Some(app_str.as_str())
        );
        assert_eq!(
            configured_app_for_path(&map, Path::new("/tmp/main.rs")),
            None
        );

        map.insert("*".into(), app_str.clone());
        assert_eq!(
            configured_app_for_path(&map, Path::new("/tmp/main.rs")),
            Some(app_str.as_str())
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn list_apps_for_file_returns_macos_candidates_and_marks_configured_default() {
        let dir = TestDir::new();
        let sample = dir.path().join("sample.md");
        std::fs::write(&sample, "# hello\n").unwrap();
        let fake_app = dir.path().join("CustomNotes.app");
        std::fs::create_dir(&fake_app).unwrap();
        let app_str = fake_app.to_string_lossy().into_owned();

        let mut map = HashMap::new();
        map.insert("md".into(), app_str.clone());
        let info = list_apps_for_file(&sample, &map);
        assert_eq!(info.extension.as_deref(), Some("md"));
        assert_eq!(info.configured_app.as_deref(), Some(app_str.as_str()));
        assert!(!info.apps.is_empty());
        assert_eq!(info.apps[0].path, app_str);
        assert!(info.apps[0].is_default);
    }
}
