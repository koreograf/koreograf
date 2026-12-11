use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;

const MAX_WALK_DEPTH: usize = 128;
const MAX_WALK_ENTRIES: usize = 200_000;

/// The disposable parts of the team cache. OpenTofu state and anything else
/// under `data/cache/<team>/` stays.
pub const CLEARABLE: [&str; 3] = ["collections", "roles", "tofu"];

#[derive(Debug, Serialize)]
pub struct CacheEntry {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Serialize)]
pub struct CacheReport {
    pub collections_bytes: u64,
    pub roles_bytes: u64,
    pub tofu_bytes: u64,
    pub collections: Vec<CacheEntry>,
    pub roles: Vec<CacheEntry>,
}

pub fn team_cache(data_dir: &Path, team_id: &str) -> CacheReport {
    let root = data_dir.join("cache").join(team_id);
    let collections_root = root.join("collections");
    CacheReport {
        collections_bytes: dir_size(&collections_root),
        roles_bytes: dir_size(&root.join("roles")),
        tofu_bytes: dir_size(&root.join("tofu")),
        collections: list_collections(&collections_root),
        roles: list_roles(&root.join("roles")),
    }
}

/// Removes the three disposable cache directories of one team. A missing
/// directory is fine, and a symlink is left alone rather than followed.
/// OpenTofu state and every unrecognised entry stay.
pub fn clear_team_cache(data_dir: &Path, team_id: &str) -> io::Result<()> {
    let cache_root = data_dir.join("cache");
    let Ok(cache_meta) = fs::symlink_metadata(&cache_root) else {
        return Ok(());
    };
    if cache_meta.file_type().is_symlink() || !cache_meta.is_dir() {
        return Ok(());
    }
    let root = cache_root.join(team_id);
    let Ok(root_meta) = fs::symlink_metadata(&root) else {
        return Ok(());
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Ok(());
    }
    for name in CLEARABLE {
        let path = root.join(name);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        // `remove_dir_all` removes a nested symlink instead of its target.
        match fs::remove_dir_all(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut seen = 0usize;
    let mut pending = vec![(path.to_path_buf(), 0usize)];
    while let Some((path, depth)) = pending.pop() {
        if depth > MAX_WALK_DEPTH {
            tracing::warn!(
                depth,
                limit = MAX_WALK_DEPTH,
                "The cache directory is too deep; its size is incomplete."
            );
            continue;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_WALK_ENTRIES {
                tracing::warn!(
                    limit = MAX_WALK_ENTRIES,
                    "The cache directory has too many entries; its size is incomplete."
                );
                return total;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push((entry.path(), depth + 1));
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

fn list_collections(collections_root: &Path) -> Vec<CacheEntry> {
    let root = collections_root.join("ansible_collections");
    let Ok(namespaces) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for namespace in namespaces.flatten() {
        if !namespace.file_type().map(|k| k.is_dir()).unwrap_or(false) {
            continue;
        }
        let Ok(names) = fs::read_dir(namespace.path()) else {
            continue;
        };
        for name in names.flatten() {
            if !name.file_type().map(|k| k.is_dir()).unwrap_or(false) {
                continue;
            }
            let full = format!(
                "{}.{}",
                namespace.file_name().to_string_lossy(),
                name.file_name().to_string_lossy()
            );
            let version = read_version(&name.path()).unwrap_or_default();
            out.push(CacheEntry {
                name: full,
                version,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn list_roles(root: &Path) -> Vec<CacheEntry> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().map(|k| k.is_dir()).unwrap_or(false) {
            out.push(CacheEntry {
                name: entry.file_name().to_string_lossy().to_string(),
                version: String::new(),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn read_version(dir: &Path) -> Option<String> {
    for name in ["galaxy.yml", "GALAXY.yml", "MANIFEST.json"] {
        let Some(text) = fs::read_to_string(dir.join(name)).ok() else {
            continue;
        };
        if name.ends_with(".json") {
            if let Some(version) = json_version(&text) {
                return Some(version);
            }
        } else if let Some(version) = yaml_version(&text) {
            return Some(version);
        }
    }
    None
}

fn yaml_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("version:") else {
            continue;
        };
        let version = rest.trim().trim_matches(['"', '\'']).to_string();
        if !version.is_empty() {
            return Some(version);
        }
    }
    None
}

fn json_version(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    value
        .get("collection_info")
        .and_then(|info| info.get("version"))
        .and_then(|v| v.as_str())
        .or_else(|| value.get("version").and_then(|v| v.as_str()))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "test modules use fixed fixture paths"
    )]
    use std::fs;

    use super::dir_size;

    #[test]
    fn a_deep_branch_does_not_hide_a_shallow_file() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-cache-size-{nanos}"));
        let shallow = root.join("shallow");
        fs::create_dir_all(&shallow).unwrap();
        fs::write(shallow.join("file"), b"12345").unwrap();
        let mut deep = root.join("deep");
        fs::create_dir_all(&deep).unwrap();
        for _ in 0..140 {
            deep.push("d");
            fs::create_dir(&deep).unwrap();
        }
        assert_eq!(dir_size(&root), 5);
        let _ = fs::remove_dir_all(&root);
    }
}
