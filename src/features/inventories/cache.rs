use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::backend::Backend;
use crate::db::Inventory;
use crate::error::{ApiError, AppResult};

use super::constructed::{self, ConstructedConfig, ConstructedPreview};
use super::model::InventoryData;
use super::service::{self, constructed_input_data};

pub(crate) const INVENTORY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CACHE_ENTRIES: usize = 64;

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
pub(crate) fn input_versions(c: &dyn Backend, input_ids: &[String]) -> AppResult<Vec<String>> {
    let mut versions = Vec::with_capacity(input_ids.len());
    for input_id in input_ids {
        let Some(input) = c.inventory(input_id)? else {
            versions.push(format!("{input_id}:missing"));
            continue;
        };
        let mut hasher = DefaultHasher::new();
        input.body.hash(&mut hasher);
        input.vars_json.hash(&mut hasher);
        input.last_sync_at.hash(&mut hasher);
        for source in c.list_inventory_sources(input_id)? {
            source.body.hash(&mut hasher);
            source.vars_json.hash(&mut hasher);
            source.kind.hash(&mut hasher);
        }
        versions.push(format!("{}:{:x}", input.last_sync_at, hasher.finish()));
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
    evaluation: Mutex<()>,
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

    fn evaluation(&self) -> AppResult<MutexGuard<'_, ()>> {
        self.evaluation
            .lock()
            .map_err(|_| ApiError::Internal("inventory cache lock is damaged".into()))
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
    let _guard = cache.evaluation()?;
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
    let _guard = cache.evaluation()?;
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
    match tokio::time::timeout(
        INVENTORY_TIMEOUT,
        tokio::task::spawn_blocking(move || work(state)),
    )
    .await
    {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(ApiError::Internal(format!(
            "the inventory task failed: {error}"
        ))),
        Err(_) => Err(ApiError::unavailable("inventory_evaluation_timed_out")),
    }
}

pub(crate) async fn inventory_data(
    state: &crate::Shared,
    item: Inventory,
) -> AppResult<Arc<InventoryData>> {
    run_blocking(state, move |state| {
        if item.source_kind == "constructed" {
            let cache = &state.constructed_cache;
            constructed_data(state.store(), cache, &item)
        } else {
            service::inventory_data(state.store(), &item).map(Arc::new)
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::{key, InventoryKey};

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
}
