use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::backend::Backend;
use crate::db::Inventory;
use crate::error::{ApiError, AppResult};

use super::constructed::{self, ConstructedConfig, ConstructedPreview};
use super::model::InventoryData;
use super::service::{self, constructed_input_data};

pub(crate) const INVENTORY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CACHE_ENTRIES: usize = 64;
const MAX_STATIC_CACHE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct InventoryKey {
    input_ids: Vec<String>,
    input_versions: Vec<String>,
    config_hash: u64,
}

pub(crate) fn key(
    input_ids: &[String],
    input_versions: &[String],
    config_body: &str,
) -> InventoryKey {
    InventoryKey {
        input_ids: input_ids.to_vec(),
        input_versions: input_versions.to_vec(),
        config_hash: hash_text(config_body),
    }
}

fn hash_text(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A revision of the stored input inventory. The hash covers every field the
/// evaluation reads, so a body, source, or variable change is a cache miss.
pub(crate) fn inventory_version(c: &dyn Backend, input: &Inventory) -> AppResult<String> {
    let mut hasher = DefaultHasher::new();
    input.last_sync_at.hash(&mut hasher);
    let sources = c.list_inventory_sources(&input.id)?;
    if sources.is_empty() {
        input.body.hash(&mut hasher);
        input.vars_json.hash(&mut hasher);
    }
    for source in sources {
        source.body.hash(&mut hasher);
        source.vars_json.hash(&mut hasher);
        source.kind.hash(&mut hasher);
    }
    Ok(format!("{}:{:x}", input.last_sync_at, hasher.finish()))
}

pub(crate) fn input_versions(c: &dyn Backend, input_ids: &[String]) -> AppResult<Vec<String>> {
    let mut versions = Vec::with_capacity(input_ids.len());
    for input_id in input_ids {
        let Some(input) = c.inventory(input_id)? else {
            versions.push(format!("{input_id}:missing"));
            continue;
        };
        versions.push(inventory_version(c, &input)?);
    }
    Ok(versions)
}

pub(crate) fn constructed_key(
    c: &dyn Backend,
    input_ids: &[String],
    config_body: &str,
) -> AppResult<InventoryKey> {
    Ok(key(input_ids, &input_versions(c, input_ids)?, config_body))
}

#[derive(Default)]
pub(crate) struct ConstructedCache {
    data: Mutex<HashMap<InventoryKey, Arc<InventoryData>>>,
    previews: Mutex<HashMap<InventoryKey, Arc<ConstructedPreview>>>,
    counts: Mutex<HashMap<InventoryKey, (usize, usize)>>,
    evaluations: Mutex<HashMap<InventoryKey, Arc<Mutex<()>>>>,
}

impl ConstructedCache {
    fn data(&self, key: &InventoryKey) -> AppResult<Option<Arc<InventoryData>>> {
        self.data
            .lock()
            .map(|entries| entries.get(key).cloned())
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))
    }

    fn insert_data(&self, key: InventoryKey, data: Arc<InventoryData>) -> AppResult<()> {
        let mut entries = self
            .data
            .lock()
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
        if entries.len() >= MAX_CACHE_ENTRIES {
            entries.clear();
        }
        entries.insert(key, data);
        Ok(())
    }

    fn preview(&self, key: &InventoryKey) -> AppResult<Option<Arc<ConstructedPreview>>> {
        self.previews
            .lock()
            .map(|entries| entries.get(key).cloned())
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))
    }

    fn insert_preview(&self, key: InventoryKey, preview: Arc<ConstructedPreview>) -> AppResult<()> {
        let mut entries = self
            .previews
            .lock()
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
        if entries.len() >= MAX_CACHE_ENTRIES {
            entries.clear();
        }
        entries.insert(key, preview);
        Ok(())
    }

    fn counts(&self, key: &InventoryKey) -> AppResult<Option<(usize, usize)>> {
        self.counts
            .lock()
            .map(|entries| entries.get(key).copied())
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))
    }

    fn insert_counts(&self, key: InventoryKey, hosts: usize, groups: usize) -> AppResult<()> {
        let mut entries = self
            .counts
            .lock()
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
        if entries.len() >= MAX_CACHE_ENTRIES {
            entries.clear();
        }
        entries.insert(key, (hosts, groups));
        Ok(())
    }

    fn key_lock(&self, key: &InventoryKey) -> AppResult<Arc<Mutex<()>>> {
        let mut entries = self
            .evaluations
            .lock()
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
        if let Some(lock) = entries.get(key) {
            return Ok(lock.clone());
        }
        entries.retain(|_, lock| Arc::strong_count(lock) > 1);
        if entries.len() >= MAX_CACHE_ENTRIES {
            entries.clear();
        }
        let lock = Arc::new(Mutex::new(()));
        entries.insert(key.clone(), lock.clone());
        Ok(lock)
    }
}

pub(crate) fn constructed_data(
    c: &dyn Backend,
    cache: &ConstructedCache,
    item: &Inventory,
) -> AppResult<Arc<InventoryData>> {
    let config = constructed::parse_config(&item.body)?;
    let input_ids = c.constructed_inputs(&item.id)?;
    if input_ids.iter().any(|id| id == &item.id) {
        return Err(ApiError::bad_vars(
            "constructed_inventory_input_is_the_inventory_itself",
            [("field", "input_ids".to_string())],
        ));
    }
    let key = constructed_key(c, &input_ids, &item.body)?;
    if let Some(data) = cache.data(&key)? {
        return Ok(data);
    }
    let gate = cache.key_lock(&key)?;
    let _guard = gate
        .lock()
        .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
    if let Some(data) = cache.data(&key)? {
        return Ok(data);
    }
    let data = evaluate(c, &item.team_id, &input_ids, &config)?;
    let data = Arc::new(data);
    cache.insert_data(key.clone(), data.clone())?;
    cache.insert_counts(key, data.hosts.len(), data.groups.len())?;
    Ok(data)
}

pub(crate) fn constructed_counts(
    c: &dyn Backend,
    cache: &ConstructedCache,
    item: &Inventory,
) -> AppResult<Option<(usize, usize)>> {
    let input_ids = c.constructed_inputs(&item.id)?;
    let key = constructed_key(c, &input_ids, &item.body)?;
    cache.counts(&key)
}

pub(crate) fn static_key(c: &dyn Backend, item: &Inventory) -> AppResult<InventoryKey> {
    let input_ids = [item.id.clone()];
    let version = inventory_version(c, item)?;
    Ok(key(&input_ids, &[version], ""))
}

pub(crate) struct StaticEntry {
    data: Arc<InventoryData>,
    source_hosts: Vec<usize>,
    hosts: usize,
    groups: usize,
}

impl StaticEntry {
    pub(crate) fn source_hosts(&self) -> &[usize] {
        &self.source_hosts
    }
}

#[derive(Default)]
pub(crate) struct StaticCache {
    entries: Mutex<HashMap<InventoryKey, (Arc<StaticEntry>, usize)>>,
    gates: Mutex<HashMap<InventoryKey, Arc<Mutex<()>>>>,
}

impl StaticCache {
    fn entry(&self, key: &InventoryKey) -> AppResult<Option<Arc<StaticEntry>>> {
        self.entries
            .lock()
            .map(|entries| entries.get(key).map(|(entry, _)| entry.clone()))
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))
    }

    fn insert_entry(&self, key: InventoryKey, entry: Arc<StaticEntry>) -> AppResult<()> {
        let weight = data_bytes(&entry.data);
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
        let used: usize = entries.values().map(|(_, weight)| *weight).sum();
        if entries.len() >= MAX_CACHE_ENTRIES
            || used.saturating_add(weight) > MAX_STATIC_CACHE_BYTES
        {
            entries.clear();
        }
        if weight <= MAX_STATIC_CACHE_BYTES {
            entries.insert(key, (entry, weight));
        }
        Ok(())
    }

    fn key_lock(&self, key: &InventoryKey) -> AppResult<Arc<Mutex<()>>> {
        let mut entries = self
            .gates
            .lock()
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
        if let Some(lock) = entries.get(key) {
            return Ok(lock.clone());
        }
        entries.retain(|_, lock| Arc::strong_count(lock) > 1);
        if entries.len() >= MAX_CACHE_ENTRIES {
            entries.clear();
        }
        let lock = Arc::new(Mutex::new(()));
        entries.insert(key.clone(), lock.clone());
        Ok(lock)
    }

    #[cfg(feature = "test-helpers")]
    pub(crate) fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
        if let Ok(mut entries) = self.gates.lock() {
            entries.clear();
        }
    }
}

fn data_bytes(data: &InventoryData) -> usize {
    let hosts: usize = data
        .hosts
        .iter()
        .map(|host| {
            host.name.len()
                + host.groups.iter().map(String::len).sum::<usize>()
                + host
                    .vars
                    .iter()
                    .map(|(key, value)| key.len() + value.len())
                    .sum::<usize>()
                + host.unsafe_vars.iter().map(String::len).sum::<usize>()
                + host.masked.iter().map(String::len).sum::<usize>()
        })
        .sum();
    let groups: usize = data
        .groups
        .iter()
        .map(|group| {
            group.name.len()
                + group.children.iter().map(String::len).sum::<usize>()
                + group
                    .vars
                    .iter()
                    .map(|(key, value)| key.len() + value.len())
                    .sum::<usize>()
                + group.unsafe_vars.iter().map(String::len).sum::<usize>()
                + group.masked.iter().map(String::len).sum::<usize>()
        })
        .sum();
    hosts + groups
}

pub(crate) fn static_entry(
    c: &dyn Backend,
    cache: &StaticCache,
    item: &Inventory,
) -> AppResult<Arc<StaticEntry>> {
    let key = static_key(c, item)?;
    if let Some(entry) = cache.entry(&key)? {
        return Ok(entry);
    }
    let gate = cache.key_lock(&key)?;
    let _guard = gate
        .lock()
        .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
    if let Some(entry) = cache.entry(&key)? {
        return Ok(entry);
    }
    let parsed = service::static_inventory(c, item)?;
    let data = Arc::new(parsed.data);
    let entry = Arc::new(StaticEntry {
        hosts: data.hosts.len(),
        groups: service::group_count(&data),
        source_hosts: parsed.source_hosts,
        data,
    });
    cache.insert_entry(key, entry.clone())?;
    Ok(entry)
}

pub(crate) fn static_data(
    c: &dyn Backend,
    cache: &StaticCache,
    item: &Inventory,
) -> AppResult<Arc<InventoryData>> {
    Ok(static_entry(c, cache, item)?.data.clone())
}

#[derive(Default)]
pub(crate) struct InventoryCache {
    constructed: ConstructedCache,
    statics: StaticCache,
}

pub(crate) struct InventoryCounts {
    pub hosts: usize,
    pub groups: usize,
    pub source_hosts: Vec<usize>,
}

impl InventoryCache {
    pub(crate) fn constructed(&self) -> &ConstructedCache {
        &self.constructed
    }

    #[cfg(feature = "test-helpers")]
    pub(crate) fn clear_static(&self) {
        self.statics.clear();
    }

    pub(crate) fn data(&self, c: &dyn Backend, item: &Inventory) -> AppResult<Arc<InventoryData>> {
        if item.source_kind == "constructed" {
            constructed_data(c, &self.constructed, item)
        } else {
            static_data(c, &self.statics, item)
        }
    }

    pub(crate) fn counts(&self, c: &dyn Backend, item: &Inventory) -> AppResult<InventoryCounts> {
        if item.source_kind == "constructed" {
            let (hosts, groups) = match constructed_counts(c, &self.constructed, item)? {
                Some(counts) => counts,
                None => {
                    let data = constructed_data(c, &self.constructed, item)?;
                    (data.hosts.len(), service::group_count(&data))
                }
            };
            return Ok(InventoryCounts {
                hosts,
                groups,
                source_hosts: Vec::new(),
            });
        }
        let entry = static_entry(c, &self.statics, item)?;
        Ok(InventoryCounts {
            hosts: entry.hosts,
            groups: entry.groups,
            source_hosts: entry.source_hosts().to_vec(),
        })
    }
}

pub(crate) fn constructed_preview(
    c: &dyn Backend,
    cache: &ConstructedCache,
    team_id: &str,
    input_ids: &[String],
    config_body: &str,
) -> AppResult<Arc<ConstructedPreview>> {
    let config = constructed::parse_config(config_body)?;
    let key = constructed_key(c, input_ids, config_body)?;
    if let Some(preview) = cache.preview(&key)? {
        return Ok(preview);
    }
    let gate = cache.key_lock(&key)?;
    let _guard = gate
        .lock()
        .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))?;
    if let Some(preview) = cache.preview(&key)? {
        return Ok(preview);
    }
    let inputs = constructed_input_data(c, team_id, input_ids)?;
    let preview = Arc::new(constructed::preview(inputs, &config)?);
    cache.insert_preview(key.clone(), preview.clone())?;
    cache.insert_counts(key, preview.data.hosts.len(), preview.data.groups.len())?;
    Ok(preview)
}

fn evaluate(
    c: &dyn Backend,
    team_id: &str,
    input_ids: &[String],
    config: &ConstructedConfig,
) -> AppResult<InventoryData> {
    let inputs = constructed_input_data(c, team_id, input_ids)?;
    constructed::apply(inputs, config)
}

pub(crate) async fn run_blocking<T, F>(state: &crate::Shared, work: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce(crate::Shared) -> AppResult<T> + Send + 'static,
{
    let state = state.clone();
    run_work(Some(INVENTORY_TIMEOUT), move || work(state)).await
}

pub(crate) async fn run_blocking_unbounded<T, F>(state: &crate::Shared, work: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce(crate::Shared) -> AppResult<T> + Send + 'static,
{
    let state = state.clone();
    run_work(None, move || work(state)).await
}

async fn run_work<T, F>(deadline: Option<Duration>, work: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> AppResult<T> + Send + 'static,
{
    let task = tokio::task::spawn_blocking(work);
    let joined = match deadline {
        Some(limit) => match tokio::time::timeout(limit, task).await {
            Ok(result) => result,
            Err(_) => return Err(ApiError::unavailable("inventory_evaluation_timed_out")),
        },
        None => task.await,
    };
    joined.map_err(|error| ApiError::Internal(format!("the inventory task failed: {error}")))?
}

pub(crate) async fn inventory_data(
    state: &crate::Shared,
    item: Inventory,
) -> AppResult<Arc<InventoryData>> {
    run_blocking(state, move |state| {
        state.inventory_cache.data(state.store(), &item)
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::{key, run_work, ConstructedCache, InventoryKey};

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    fn base() -> InventoryKey {
        key(&ids(&["one"]), &ids(&["one:10"]), "plugin: constructed\n")
    }

    #[test]
    fn the_cache_key_changes_when_an_input_changes() {
        let other = key(
            &ids(&["one", "two"]),
            &ids(&["one:10", "two:10"]),
            "plugin: constructed\n",
        );
        assert_ne!(base(), other);
    }

    #[test]
    fn the_cache_key_changes_when_an_input_is_updated() {
        let other = key(&ids(&["one"]), &ids(&["one:11"]), "plugin: constructed\n");
        assert_ne!(base(), other);
    }

    #[test]
    fn the_cache_key_changes_when_the_config_changes() {
        let other = key(
            &ids(&["one"]),
            &ids(&["one:10"]),
            "plugin: constructed\nstrict: true\n",
        );
        assert_ne!(base(), other);
    }

    #[test]
    fn the_cache_key_is_stable_for_the_same_inputs() {
        assert_eq!(base(), base());
        assert_eq!(base().input_ids, ids(&["one"]));
        assert_eq!(base().input_versions, ids(&["one:10"]));
        assert_eq!(base().config_hash, base().config_hash);
    }

    #[test]
    fn evaluations_with_different_keys_do_not_share_a_lock() {
        let cache = ConstructedCache::default();
        let first = cache.key_lock(&base()).unwrap();
        let same = cache.key_lock(&base()).unwrap();
        assert!(Arc::ptr_eq(&first, &same));
        let other = cache
            .key_lock(&key(
                &ids(&["two"]),
                &ids(&["two:10"]),
                "plugin: constructed\n",
            ))
            .unwrap();
        let _held = first.lock().unwrap();
        assert!(other.try_lock().is_ok());
        assert!(same.try_lock().is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unbounded_work_ignores_the_preview_deadline() {
        let finished = run_work(None, || {
            std::thread::sleep(Duration::from_millis(30));
            Ok(7)
        })
        .await;
        assert_eq!(finished.unwrap(), 7);
        let started = Instant::now();
        let timed = run_work(Some(Duration::from_millis(50)), || {
            std::thread::sleep(Duration::from_millis(500));
            Ok(7)
        })
        .await;
        assert!(timed.is_err());
        assert!(started.elapsed() < Duration::from_millis(400));
    }
}
