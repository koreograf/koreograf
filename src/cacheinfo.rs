use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

const MAX_WALK_DEPTH: usize = 128;
const MAX_WALK_ENTRIES: usize = 200_000;
const REPORT_TTL: Duration = Duration::from_secs(60);
const FIRST_LOOKUP: Duration = Duration::from_millis(20);
const STORED_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

/// The disposable parts of the team cache. OpenTofu state and anything else
/// under `data/cache/<team>/` stays.
pub const CLEARABLE: [&str; 3] = ["collections", "roles", "tofu"];

#[derive(Clone, Debug, Serialize)]
pub struct CacheEntry {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CacheItem {
    pub kind: &'static str,
    pub name: String,
    pub version: String,
    pub commit: String,
    pub path: String,
    pub size: u64,
    pub modified_at: String,
}

#[derive(Clone, Debug, Default)]
pub struct CacheDetails {
    pub entries: Vec<CacheItem>,
    pub ready: bool,
}

#[derive(Debug)]
pub enum RemoveCacheError {
    Invalid,
    NotFound,
    Io(io::Error),
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CacheReport {
    pub collections_bytes: u64,
    pub roles_bytes: u64,
    pub tofu_bytes: u64,
    pub collections: Vec<CacheEntry>,
    pub roles: Vec<CacheEntry>,
}

#[derive(Clone, Debug, Default)]
pub struct CacheTotals {
    pub collections_bytes: u64,
    pub roles_bytes: u64,
    pub tofu_bytes: u64,
}

#[derive(Clone, Debug, Default)]
pub struct CacheSummary {
    pub collections: usize,
    pub roles: usize,
    pub tofu_bytes: u64,
}

#[derive(Default)]
pub struct CacheProbe {
    totals: Slots<CacheTotals>,
    summaries: Slots<CacheSummary>,
    reports: Slots<CacheReport>,
    details: Slots<CacheDetails>,
}

type Slot<T> = Arc<tokio::sync::Mutex<CacheSlot<T>>>;
type Slots<T> = Mutex<HashMap<String, Slot<T>>>;

struct CacheSlot<T> {
    generation: u64,
    value: Option<CacheMoment<T>>,
    changed: Arc<tokio::sync::Notify>,
}

impl<T> Default for CacheSlot<T> {
    fn default() -> Self {
        Self {
            generation: 0,
            value: None,
            changed: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

struct CacheMoment<T> {
    value: Option<T>,
    at: Instant,
    refreshing: bool,
}

impl CacheProbe {
    pub async fn totals(&self, data_dir: &Path, team_id: &str) -> CacheTotals {
        let slot = slot(&self.totals, team_id);
        let dir = data_dir.to_path_buf();
        let id = team_id.to_string();
        load(
            slot,
            move || team_cache_totals(&dir, &id),
            Some(FIRST_LOOKUP),
        )
        .await
    }

    pub async fn summary(&self, data_dir: &Path, team_id: &str) -> CacheSummary {
        let slot = slot(&self.summaries, team_id);
        let dir = data_dir.to_path_buf();
        let id = team_id.to_string();
        load(
            slot,
            move || team_cache_summary(&dir, &id),
            Some(FIRST_LOOKUP),
        )
        .await
    }

    pub async fn report(&self, data_dir: &Path, team_id: &str) -> CacheReport {
        let slot = slot(&self.reports, team_id);
        let dir = data_dir.to_path_buf();
        let id = team_id.to_string();
        load(slot, move || team_cache(&dir, &id), None).await
    }

    pub async fn details(&self, data_dir: &Path, team_id: &str) -> CacheDetails {
        let slot = slot(&self.details, team_id);
        let dir = data_dir.to_path_buf();
        let id = team_id.to_string();
        load(
            slot,
            move || team_cache_details(&dir, &id),
            Some(FIRST_LOOKUP),
        )
        .await
    }

    pub async fn invalidate(&self, team_id: &str) {
        clear_slot(&self.totals, team_id).await;
        clear_slot(&self.summaries, team_id).await;
        clear_slot(&self.reports, team_id).await;
        clear_slot(&self.details, team_id).await;
    }
}

fn slot<T>(slots: &Slots<T>, team_id: &str) -> Slot<T> {
    let Ok(mut map) = slots.lock() else {
        return Arc::new(tokio::sync::Mutex::new(CacheSlot::default()));
    };
    map.entry(team_id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(CacheSlot::default())))
        .clone()
}

async fn clear_slot<T>(slots: &Slots<T>, team_id: &str) {
    let slot = slot(slots, team_id);
    let mut guard = slot.lock().await;
    guard.generation = guard.generation.wrapping_add(1);
    guard.value = None;
    guard.changed.notify_waiters();
}

async fn load<T, F>(slot: Slot<T>, compute: F, wait: Option<Duration>) -> T
where
    T: Clone + Default + Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let mut guard = slot.lock().await;
    if let Some(entry) = guard.value.as_ref() {
        if let Some(value) = entry.value.as_ref() {
            if entry.at.elapsed() < REPORT_TTL {
                return value.clone();
            }
            let stale = value.clone();
            let start = !entry.refreshing;
            let generation = guard.generation;
            if let Some(entry) = guard.value.as_mut() {
                entry.refreshing = true;
            }
            drop(guard);
            if start {
                drop(start_refresh(slot, generation, compute));
            }
            return stale;
        }
        let refreshing = entry.refreshing;
        if refreshing {
            if wait.is_some() {
                return T::default();
            }
            drop(guard);
            return wait_for_value(slot).await.unwrap_or_default();
        }
    }
    guard.value = Some(CacheMoment {
        value: None,
        at: Instant::now(),
        refreshing: true,
    });
    let generation = guard.generation;
    drop(guard);
    let refresh = start_refresh(slot, generation, compute);
    match wait {
        Some(limit) => tokio::time::timeout(limit, refresh)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => refresh.await.unwrap_or_default(),
    }
}

async fn wait_for_value<T>(slot: Slot<T>) -> Option<T>
where
    T: Clone,
{
    loop {
        let changed = {
            let guard = slot.lock().await;
            let entry = guard.value.as_ref()?;
            if let Some(value) = entry.value.as_ref() {
                return Some(value.clone());
            }
            if !entry.refreshing {
                return None;
            }
            guard.changed.clone()
        };
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let guard = slot.lock().await;
            let entry = guard.value.as_ref()?;
            if let Some(value) = entry.value.as_ref() {
                return Some(value.clone());
            }
            if !entry.refreshing {
                return None;
            }
        }
        notified.await;
    }
}

fn start_refresh<T, F>(slot: Slot<T>, generation: u64, compute: F) -> tokio::task::JoinHandle<T>
where
    T: Clone + Default + Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::spawn(async move {
        let fresh = tokio::task::spawn_blocking(compute).await;
        let mut guard = slot.lock().await;
        if guard.generation != generation {
            return T::default();
        }
        match fresh {
            Ok(value) => {
                guard.value = Some(CacheMoment {
                    value: Some(value.clone()),
                    at: Instant::now(),
                    refreshing: false,
                });
                guard.changed.notify_waiters();
                value
            }
            Err(_) => {
                if let Some(entry) = guard.value.as_mut() {
                    entry.refreshing = false;
                }
                guard.changed.notify_waiters();
                T::default()
            }
        }
    })
}

pub fn team_cache(data_dir: &Path, team_id: &str) -> CacheReport {
    note_walk(team_id);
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

pub fn team_cache_totals(data_dir: &Path, team_id: &str) -> CacheTotals {
    note_walk(team_id);
    let root = data_dir.join("cache").join(team_id);
    CacheTotals {
        collections_bytes: dir_size(&root.join("collections")),
        roles_bytes: dir_size(&root.join("roles")),
        tofu_bytes: dir_size(&root.join("tofu")),
    }
}

pub fn team_cache_summary(data_dir: &Path, team_id: &str) -> CacheSummary {
    note_walk(team_id);
    let root = data_dir.join("cache").join(team_id);
    CacheSummary {
        collections: list_collections(&root.join("collections")).len(),
        roles: list_roles(&root.join("roles")).len(),
        tofu_bytes: dir_size(&root.join("tofu")),
    }
}

pub fn team_cache_details(data_dir: &Path, team_id: &str) -> CacheDetails {
    note_walk(team_id);
    let root = data_dir.join("cache").join(team_id);
    let mut entries = Vec::new();
    collect_collection_items(&root, &mut entries);
    collect_role_items(&root, &mut entries);
    collect_provider_items(&root, &mut entries);
    entries.sort_by(|a, b| {
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.version.cmp(&b.version))
            .then_with(|| a.path.cmp(&b.path))
    });
    CacheDetails {
        entries,
        ready: true,
    }
}

fn kind_rank(kind: &str) -> u8 {
    match kind {
        "collection" => 0,
        "role" => 1,
        "provider" => 2,
        _ => 3,
    }
}

fn make_cache_item(
    root: &Path,
    kind: &'static str,
    name: String,
    version: String,
    commit: String,
    path: &Path,
) -> Option<CacheItem> {
    let relative = path.strip_prefix(root).ok()?.to_str()?.replace('\\', "/");
    let (size, modified) = item_stats(path);
    Some(CacheItem {
        kind,
        name,
        version,
        commit,
        path: relative,
        size,
        modified_at: modified.map(stored_time).unwrap_or_default(),
    })
}

fn stored_time(time: SystemTime) -> String {
    jiff::Timestamp::try_from(time)
        .map(|stamp| stamp.strftime(STORED_FORMAT).to_string())
        .unwrap_or_default()
}

fn item_stats(path: &Path) -> (u64, Option<SystemTime>) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, None);
    };
    let modified = meta.modified().ok();
    if meta.is_dir() {
        let (size, latest) = measure_tree(path);
        return (size, latest.or(modified));
    }
    if meta.file_type().is_symlink() {
        return (0, modified);
    }
    (meta.len(), modified)
}

fn measure_tree(path: &Path) -> (u64, Option<SystemTime>) {
    let mut total = 0;
    let mut latest = None;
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
                return (total, latest);
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if let Ok(time) = meta.modified() {
                latest = Some(latest.map_or(time, |current: SystemTime| current.max(time)));
            }
            if kind.is_dir() {
                pending.push((entry.path(), depth + 1));
            } else {
                total += meta.len();
            }
        }
    }
    (total, latest)
}

fn collect_collection_items(root: &Path, out: &mut Vec<CacheItem>) {
    let collections_root = root.join("collections");
    let mut collections = vec![collections_root.join("ansible_collections")];
    if let Ok(entries) = fs::read_dir(collections_root.join("sets")) {
        for entry in entries.flatten() {
            if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                collections.push(entry.path().join("ansible_collections"));
            }
        }
    }
    for collection_root in collections {
        collect_collection_root(root, &collection_root, out);
    }
}

fn collect_collection_root(root: &Path, collections: &Path, out: &mut Vec<CacheItem>) {
    let Ok(namespaces) = fs::read_dir(collections) else {
        return;
    };
    for namespace in namespaces.flatten() {
        if !namespace
            .file_type()
            .map(|kind| kind.is_dir())
            .unwrap_or(false)
        {
            continue;
        }
        let Ok(names) = fs::read_dir(namespace.path()) else {
            continue;
        };
        for name in names.flatten() {
            if !name.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let full = format!(
                "{}.{}",
                namespace.file_name().to_string_lossy(),
                name.file_name().to_string_lossy()
            );
            let version = read_version(&name.path()).unwrap_or_default();
            let item = make_cache_item(
                root,
                "collection",
                full,
                version,
                String::new(),
                &name.path(),
            );
            if let Some(item) = item {
                out.push(item);
            }
        }
    }
}

fn collect_role_items(root: &Path, out: &mut Vec<CacheItem>) {
    let roles_root = root.join("roles");
    collect_role_root(root, &roles_root, out);
    if let Ok(entries) = fs::read_dir(roles_root.join("sets")) {
        for entry in entries.flatten() {
            if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                collect_role_root(root, &entry.path(), out);
            }
        }
    }
}

fn collect_role_root(root: &Path, roles: &Path, out: &mut Vec<CacheItem>) {
    let Ok(entries) = fs::read_dir(roles) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "sets" {
            continue;
        }
        let version = read_role_version(&entry.path()).unwrap_or_default();
        let commit = fs::read_to_string(entry.path().join(".koreograf_commit"))
            .map(|text| text.trim().to_string())
            .unwrap_or_default();
        let item = make_cache_item(root, "role", name, version, commit, &entry.path());
        if let Some(item) = item {
            out.push(item);
        }
    }
}

fn collect_provider_items(root: &Path, out: &mut Vec<CacheItem>) {
    let mut pending = vec![(root.join("tofu"), 0usize, Vec::<String>::new())];
    let mut seen = 0usize;
    while let Some((dir, depth, parts)) = pending.pop() {
        if depth >= 4 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_WALK_ENTRIES {
                return;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let mut next = parts.clone();
            next.push(entry.file_name().to_string_lossy().to_string());
            if kind.is_dir() && depth == 3 {
                add_provider_item(root, out, &entry.path(), &next);
            } else if kind.is_dir() {
                pending.push((entry.path(), depth + 1, next));
            } else if kind.is_file() && depth >= 1 {
                add_provider_item(root, out, &entry.path(), &next);
            }
        }
    }
}

fn add_provider_item(root: &Path, out: &mut Vec<CacheItem>, path: &Path, parts: &[String]) {
    let (name, version) = match parts.split_last() {
        Some((last, rest)) if rest.len() == 3 => (rest.join("/"), last.clone()),
        _ => (parts.join("/"), String::new()),
    };
    let item = make_cache_item(root, "provider", name, version, String::new(), path);
    if let Some(item) = item {
        out.push(item);
    }
}

fn validate_cache_item_path(relative: &str) -> Result<Vec<&str>, RemoveCacheError> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative.chars().any(char::is_control)
    {
        return Err(RemoveCacheError::Invalid);
    }
    let parts: Vec<&str> = relative.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == ".." || part.contains(':'))
    {
        return Err(RemoveCacheError::Invalid);
    }
    match parts.as_slice() {
        ["collections", "ansible_collections", _, _] => {}
        ["collections", "sets", _, "ansible_collections", _, _] => {}
        ["roles", name] if *name != "sets" => {}
        ["roles", "sets", _, _] => {}
        ["tofu", _, _, ..] => {}
        _ => return Err(RemoveCacheError::Invalid),
    }
    Ok(parts)
}

fn ensure_real_dir(path: &Path) -> Result<(), RemoveCacheError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(RemoveCacheError::Invalid),
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(RemoveCacheError::Invalid),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Err(RemoveCacheError::NotFound),
        Err(err) => Err(RemoveCacheError::Io(err)),
    }
}

fn io_remove_error(err: io::Error) -> RemoveCacheError {
    if err.kind() == io::ErrorKind::NotFound {
        RemoveCacheError::NotFound
    } else {
        RemoveCacheError::Io(err)
    }
}

pub fn remove_team_cache_item(
    data_dir: &Path,
    team_id: &str,
    relative: &str,
) -> Result<(), RemoveCacheError> {
    let parts = validate_cache_item_path(relative)?;
    let cache_root = data_dir.join("cache");
    ensure_real_dir(&cache_root)?;
    let root = cache_root.join(team_id);
    ensure_real_dir(&root)?;
    let mut target = root;
    let last = parts.len().saturating_sub(1);
    let mut final_meta = None;
    for (index, part) in parts.iter().enumerate() {
        target.push(part);
        let meta = fs::symlink_metadata(&target).map_err(io_remove_error)?;
        if meta.file_type().is_symlink() {
            return Err(RemoveCacheError::Invalid);
        }
        if index < last && !meta.is_dir() {
            return Err(RemoveCacheError::Invalid);
        }
        final_meta = Some(meta);
    }
    let meta = final_meta.ok_or(RemoveCacheError::Invalid)?;
    if meta.is_dir() {
        fs::remove_dir_all(&target).map_err(io_remove_error)
    } else if meta.is_file() {
        fs::remove_file(&target).map_err(io_remove_error)
    } else {
        Err(RemoveCacheError::Invalid)
    }
}

#[cfg(any(test, feature = "test-helpers"))]
static WALKS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

fn note_walk(_team_id: &str) {
    #[cfg(any(test, feature = "test-helpers"))]
    if let Ok(mut walks) = WALKS.lock() {
        let counts = walks.get_or_insert_with(HashMap::new);
        *counts.entry(_team_id.to_string()).or_insert(0) += 1;
    }
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn walk_count(team_id: &str) -> usize {
    WALKS
        .lock()
        .ok()
        .and_then(|walks| {
            walks
                .as_ref()
                .and_then(|counts| counts.get(team_id).copied())
        })
        .unwrap_or(0)
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn reset_walks(team_id: &str) {
    if let Ok(mut walks) = WALKS.lock() {
        if let Some(counts) = walks.as_mut() {
            counts.remove(team_id);
        }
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
    measure_tree(path).0
}

fn list_collections(collections_root: &Path) -> Vec<CacheEntry> {
    let mut roots = vec![collections_root.join("ansible_collections")];
    if let Ok(entries) = fs::read_dir(collections_root.join("sets")) {
        for entry in entries.flatten() {
            if entry.file_type().map(|k| k.is_dir()).unwrap_or(false) {
                roots.push(entry.path().join("ansible_collections"));
            }
        }
    }
    let mut out = Vec::new();
    for root in roots {
        collect_collections(&root, &mut out);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
    out.dedup_by(|a, b| a.name == b.name && a.version == b.version);
    out
}

fn collect_collections(root: &Path, out: &mut Vec<CacheEntry>) {
    let Ok(namespaces) = fs::read_dir(root) else {
        return;
    };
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
}

fn list_roles(root: &Path) -> Vec<CacheEntry> {
    let mut out = Vec::new();
    collect_roles(root, &mut out);
    if let Ok(entries) = fs::read_dir(root.join("sets")) {
        for entry in entries.flatten() {
            if entry.file_type().map(|k| k.is_dir()).unwrap_or(false) {
                collect_roles(&entry.path(), &mut out);
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
    out.dedup_by(|a, b| a.name == b.name && a.version == b.version);
    out
}

fn collect_roles(root: &Path, out: &mut Vec<CacheEntry>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().map(|k| k.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "sets" {
            continue;
        }
        let version = read_role_version(&entry.path()).unwrap_or_default();
        out.push(CacheEntry { name, version });
    }
}

fn read_role_version(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("meta/.galaxy_install_info")).ok()?;
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
        if let Some(version) = value.get("version").and_then(|v| v.as_str()) {
            return Some(version.to_string());
        }
    }
    yaml_version(&text)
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
    use std::sync::Arc;
    use std::time::Duration;

    use super::{dir_size, load, CacheSlot};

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

    #[tokio::test]
    async fn two_full_lookups_share_one_slow_walk() {
        let slot = Arc::new(tokio::sync::Mutex::new(CacheSlot::default()));
        let first = load(
            slot.clone(),
            || {
                std::thread::sleep(Duration::from_millis(50));
                7_u64
            },
            None,
        );
        let second = load(slot.clone(), || 9_u64, None);
        let (first, second) = tokio::join!(first, second);
        assert_eq!(first, 7);
        assert_eq!(second, 7);
    }

    #[tokio::test]
    async fn an_invalidated_refresh_does_not_write_back() {
        let slot = Arc::new(tokio::sync::Mutex::new(CacheSlot::default()));
        let value = load(
            slot.clone(),
            || {
                std::thread::sleep(Duration::from_millis(50));
                7_u64
            },
            Some(Duration::ZERO),
        )
        .await;
        assert_eq!(value, 0);
        {
            let mut guard = slot.lock().await;
            guard.generation = guard.generation.wrapping_add(1);
            guard.value = None;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(slot.lock().await.value.is_none());
    }
}
