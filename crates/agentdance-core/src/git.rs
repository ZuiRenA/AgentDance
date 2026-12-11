use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

const MAX_DIFF_BYTES: usize = 128 * 1024;
const MAX_UNTRACKED_BYTES: u64 = 512 * 1024;
const MAX_WORKSPACE_FILES: usize = 8_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub abs_path: PathBuf,
    pub status: String,
    pub staged: bool,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct WorkspaceChanges {
    pub is_git_repo: bool,
    pub branch: Option<String>,
    pub files: Vec<ChangedFile>,
    pub total_additions: usize,
    pub total_deletions: usize,
}

fn git_output(dir: &Path, args: &[&str]) -> Result<std::process::Output> {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .with_context(|| format!("running git {:?}", args))
}

fn repo_root(workspace: &Path) -> Option<PathBuf> {
    let output = git_output(workspace, &["rev-parse", "--show-toplevel"]).ok()?;
    if !output.status.success() {
        return None;
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!root.is_empty()).then(|| PathBuf::from(root))
}

fn parse_numstat(stdout: &str, stats: &mut HashMap<String, (usize, usize)>) {
    for line in stdout.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let add = add.parse::<usize>().unwrap_or(0);
        let del = del.parse::<usize>().unwrap_or(0);
        let normalized = normalize_rename_path(path);
        let entry = stats.entry(normalized).or_insert((0, 0));
        entry.0 += add;
        entry.1 += del;
    }
}

fn normalize_rename_path(raw: &str) -> String {
    if let Some((_, rhs)) = raw.split_once(" => ") {
        // Handles both `old => new` and `dir/{old => new}/file`.
        if let (Some(open), Some(close)) = (raw.find('{'), raw.find('}')) {
            if open < close {
                let prefix = &raw[..open];
                let suffix = &raw[close + 1..];
                let inner = &raw[open + 1..close];
                if let Some((_, new_part)) = inner.split_once(" => ") {
                    return format!("{prefix}{new_part}{suffix}");
                }
            }
        }
        return rhs.to_owned();
    }
    raw.to_owned()
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        serde_json::from_str::<String>(trimmed)
            .unwrap_or_else(|_| trimmed[1..trimmed.len() - 1].to_owned())
    } else {
        trimmed.to_owned()
    }
}

fn count_text_lines(path: &Path) -> usize {
    let Ok(meta) = fs::metadata(path) else {
        return 0;
    };
    if !meta.is_file() || meta.len() > MAX_UNTRACKED_BYTES {
        return 0;
    }
    let Ok(bytes) = fs::read(path) else {
        return 0;
    };
    if bytes.contains(&0) {
        return 0;
    }
    String::from_utf8_lossy(&bytes).lines().count()
}

pub fn inspect_workspace_changes(workspace: &Path) -> Result<WorkspaceChanges> {
    let Some(root) = repo_root(workspace) else {
        return Ok(WorkspaceChanges::default());
    };
    let branch = git_output(&root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|b| !b.is_empty());

    let mut numstat = HashMap::new();
    let has_head = git_output(&root, &["diff", "HEAD", "--numstat"])
        .ok()
        .filter(|out| out.status.success())
        .map(|out| {
            parse_numstat(&String::from_utf8_lossy(&out.stdout), &mut numstat);
        })
        .is_some();
    if !has_head {
        if let Ok(out) = git_output(&root, &["diff", "--numstat"]) {
            if out.status.success() {
                parse_numstat(&String::from_utf8_lossy(&out.stdout), &mut numstat);
            }
        }
        if let Ok(out) = git_output(&root, &["diff", "--cached", "--numstat"]) {
            if out.status.success() {
                parse_numstat(&String::from_utf8_lossy(&out.stdout), &mut numstat);
            }
        }
    }

    let status_out = git_output(&root, &["status", "--porcelain=v1", "-uall"])?;
    let mut files = Vec::new();
    let mut total_additions = 0;
    let mut total_deletions = 0;

    for line in String::from_utf8_lossy(&status_out.stdout).lines() {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let raw_path = &line[3..];
        let path = if (x == 'R' || x == 'C' || y == 'R' || y == 'C') && raw_path.contains(" -> ") {
            raw_path
                .split_once(" -> ")
                .map(|(_, new_p)| unquote_git_path(new_p))
                .unwrap_or_else(|| unquote_git_path(raw_path))
        } else {
            unquote_git_path(raw_path)
        };
        let status = if x == '?' && y == '?' {
            "?".to_owned()
        } else if x == 'D' || y == 'D' {
            "D".to_owned()
        } else if x == 'R' || y == 'R' {
            "R".to_owned()
        } else if x == 'A' || y == 'A' {
            "A".to_owned()
        } else {
            "M".to_owned()
        };
        let staged = x != ' ' && x != '?';
        let abs_path = root.join(&path);
        let (additions, deletions) = if status == "?" {
            (count_text_lines(&abs_path), 0)
        } else {
            numstat.get(&path).copied().unwrap_or((0, 0))
        };
        total_additions += additions;
        total_deletions += deletions;
        files.push(ChangedFile {
            path,
            abs_path,
            status,
            staged,
            additions,
            deletions,
        });
    }

    Ok(WorkspaceChanges {
        is_git_repo: true,
        branch,
        files,
        total_additions,
        total_deletions,
    })
}

fn validate_relative_path(relative_path: &str) -> Result<&Path> {
    let path = Path::new(relative_path);
    anyhow::ensure!(
        !relative_path.is_empty() && !path.is_absolute(),
        "invalid relative path"
    );
    for component in path.components() {
        anyhow::ensure!(
            matches!(component, Component::Normal(_) | Component::CurDir),
            "path traversal is not allowed"
        );
    }
    Ok(path)
}

fn truncate_diff(mut text: String) -> String {
    if text.len() > MAX_DIFF_BYTES {
        let cut = text.floor_char_boundary(MAX_DIFF_BYTES);
        text.truncate(cut);
        text.push_str("\n... (diff truncated)");
    }
    text
}

pub fn get_file_diff(workspace: &Path, relative_path: &str) -> Result<String> {
    let rel = validate_relative_path(relative_path)?;
    let root = repo_root(workspace).context("workspace is not a git repository")?;

    if let Ok(out) = git_output(&root, &["diff", "HEAD", "--", relative_path]) {
        if out.status.success() {
            let diff = String::from_utf8_lossy(&out.stdout).into_owned();
            if !diff.trim().is_empty() {
                return Ok(truncate_diff(diff));
            }
        }
    }

    let mut combined = String::new();
    for args in [
        &["diff", "--cached", "--", relative_path][..],
        &["diff", "--", relative_path][..],
    ] {
        if let Ok(out) = git_output(&root, args) {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                if !text.trim().is_empty() {
                    if !combined.is_empty() {
                        combined.push('\n');
                    }
                    combined.push_str(&text);
                }
            }
        }
    }
    if !combined.trim().is_empty() {
        return Ok(truncate_diff(combined));
    }

    let abs = root.join(rel);
    if abs.is_file() {
        let meta = fs::metadata(&abs)?;
        if meta.len() > MAX_UNTRACKED_BYTES {
            return Ok(format!(
                "--- /dev/null\n+++ b/{relative_path}\n@@ -0,0 +1 @@\n+(file too large to preview: {} bytes)",
                meta.len()
            ));
        }
        let bytes = fs::read(&abs)?;
        if bytes.contains(&0) {
            return Ok(format!("Binary file {relative_path} differs"));
        }
        let content = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = content.lines().collect();
        let mut synthetic = format!(
            "--- /dev/null\n+++ b/{relative_path}\n@@ -0,0 +1,{} @@\n",
            lines.len().max(1)
        );
        for line in lines {
            synthetic.push('+');
            synthetic.push_str(line);
            synthetic.push('\n');
        }
        return Ok(truncate_diff(synthetic));
    }

    Ok(String::new())
}

const IGNORED_WALK_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".gradle",
    ".idea",
    ".venv",
    "venv",
    "__pycache__",
    "Pods",
    "DerivedData",
    ".turbo",
    ".cache",
];

fn walk_workspace_files(workspace: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(PathBuf::new());

    while let Some(rel_dir) = queue.pop_front() {
        if files.len() >= MAX_WORKSPACE_FILES {
            break;
        }
        let abs_dir = if rel_dir.as_os_str().is_empty() {
            workspace.to_path_buf()
        } else {
            workspace.join(&rel_dir)
        };
        let Ok(entries) = fs::read_dir(&abs_dir) else {
            continue;
        };
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == ".DS_Store" {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let next_rel = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };
            if file_type.is_dir() {
                if !IGNORED_WALK_DIRS.contains(&name_str.as_ref()) {
                    queue.push_back(next_rel);
                }
            } else if file_type.is_file() {
                let normalized = next_rel.to_string_lossy().replace('\\', "/");
                files.push(normalized);
                if files.len() >= MAX_WORKSPACE_FILES {
                    break;
                }
            }
        }
    }
    files.sort();
    files
}

pub fn list_workspace_files(workspace: &Path) -> Result<Vec<String>> {
    if !workspace.is_dir() {
        return Ok(Vec::new());
    }
    if let Ok(output) = git_output(
        workspace,
        &["ls-files", "--cached", "--others", "--exclude-standard", "-z"],
    ) {
        if output.status.success() {
            let deleted: HashSet<String> = git_output(workspace, &["ls-files", "--deleted", "-z"])
                .ok()
                .filter(|out| out.status.success())
                .map(|out| {
                    out.stdout
                        .split(|&b| b == 0)
                        .filter(|entry| !entry.is_empty())
                        .map(|entry| String::from_utf8_lossy(entry).replace('\\', "/"))
                        .collect()
                })
                .unwrap_or_default();

            let mut seen = HashSet::new();
            let mut files = Vec::new();
            for raw in output.stdout.split(|&b| b == 0) {
                if raw.is_empty() {
                    continue;
                }
                let path = String::from_utf8_lossy(raw).replace('\\', "/");
                if deleted.contains(&path) || !seen.insert(path.clone()) {
                    continue;
                }
                files.push(path);
                if files.len() >= MAX_WORKSPACE_FILES {
                    break;
                }
            }
            files.sort();
            return Ok(files);
        }
    }
    Ok(walk_workspace_files(workspace))
}
