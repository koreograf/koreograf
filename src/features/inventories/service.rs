use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
#[cfg(feature = "test-helpers")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use url::{Host, Url};

use crate::backend::Backend;
use crate::db::Inventory;
use crate::error::{ApiError, AppResult};

use super::constructed::{apply, parse_config};

use super::model::{
    EffectiveVar, FoundInventory, InventoryData, InventoryGroup, InventoryHost, InventoryVarFile,
    NetboxPreview, NetboxResult, NetboxSource, ProjectContents, DEFAULT_MAX_HOSTS, MASKED_VALUE,
    MAX_HOSTS_LIMIT, MAX_STATIC_BYTES, MAX_STATIC_GROUPS, MAX_STATIC_HOSTS,
};

const PAGE_SIZE: usize = 100;

#[cfg(feature = "test-helpers")]
static PARSE_CALLS: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "test-helpers")]
pub(crate) fn parse_calls() -> usize {
    PARSE_CALLS.load(Ordering::Relaxed)
}

#[cfg(feature = "test-helpers")]
pub(crate) fn reset_parse_calls() {
    PARSE_CALLS.store(0, Ordering::Relaxed);
}

/// At most this many `group_vars` and `host_vars` files are read per inventory.
pub const MAX_VAR_FILES: usize = 200;
/// At most this many bytes of `group_vars` and `host_vars` text are stored.
pub const MAX_VAR_BYTES: usize = 1_000_000;
const MAX_VAR_FILE_BYTES: u64 = 256 * 1024;

/// Combine hosts and groups from several inventory texts. The same host keeps
/// every group. Variables from a later text replace earlier ones.
#[cfg(test)]
pub fn merge_inventory(bodies: &[&str]) -> InventoryData {
    let mut data = InventoryData::default();
    for body in bodies {
        merge_data(&mut data, parse_inventory(body));
    }
    data
}

/// Merge parsed hosts and groups into an existing inventory result. Later data
/// wins on a conflicting variable key and keeps every group of the same host.
pub fn merge_data(data: &mut InventoryData, parsed: InventoryData) {
    let mut host_index: HashMap<String, usize> = HashMap::new();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    for (index, host) in data.hosts.iter().enumerate() {
        host_index.insert(host.name.clone(), index);
    }
    for (index, group) in data.groups.iter().enumerate() {
        group_index.insert(group.name.clone(), index);
    }
    for host in parsed.hosts {
        if let Some(existing) = host_index
            .get(&host.name)
            .and_then(|index| data.hosts.get_mut(*index))
        {
            for group in host.groups {
                if !existing.groups.iter().any(|item| item == &group) {
                    existing.groups.push(group);
                }
            }
            existing.vars.extend(host.vars);
            existing.unsafe_vars.extend(host.unsafe_vars);
            for path in host.masked {
                if !existing.masked.iter().any(|item| item == &path) {
                    existing.masked.push(path);
                }
            }
        } else {
            host_index.insert(host.name.clone(), data.hosts.len());
            data.hosts.push(host);
        }
    }
    for group in parsed.groups {
        if let Some(existing) = group_index
            .get(&group.name)
            .and_then(|index| data.groups.get_mut(*index))
        {
            for child in group.children {
                if !existing.children.iter().any(|item| item == &child) {
                    existing.children.push(child);
                }
            }
            existing.vars.extend(group.vars);
            existing.unsafe_vars.extend(group.unsafe_vars);
            for path in group.masked {
                if !existing.masked.iter().any(|item| item == &path) {
                    existing.masked.push(path);
                }
            }
        } else {
            group_index.insert(group.name.clone(), data.groups.len());
            data.groups.push(group);
        }
    }
}

/// Read the current hosts and groups of an inventory. A constructed inventory
/// is evaluated from its inputs on every read, so a stored copy cannot become
/// stale.
pub fn inventory_data(c: &dyn Backend, item: &Inventory) -> AppResult<InventoryData> {
    if item.source_kind == "constructed" {
        return constructed_data(c, item);
    }
    Ok(static_inventory(c, item)?.data)
}

pub(crate) struct StaticInventory {
    pub data: InventoryData,
    pub source_hosts: Vec<usize>,
}

pub(crate) fn static_inventory(c: &dyn Backend, item: &Inventory) -> AppResult<StaticInventory> {
    let sources = c.list_inventory_sources(&item.id)?;
    if sources.is_empty() {
        let parsed = parse_inventory(&item.body);
        let source_hosts = vec![parsed.hosts.len()];
        let mut data = InventoryData::default();
        merge_data(&mut data, parsed);
        apply_inventory_vars(&mut data, &decode_inventory_vars(&item.vars_json));
        return Ok(StaticInventory { data, source_hosts });
    }
    let mut parsed = Vec::with_capacity(sources.len());
    let mut source_hosts = Vec::with_capacity(sources.len());
    for source in &sources {
        let data = parse_inventory(&source.body);
        source_hosts.push(data.hosts.len());
        parsed.push(data);
    }
    let mut data = InventoryData::default();
    for item in parsed {
        merge_data(&mut data, item);
    }
    for source in &sources {
        let vars = decode_inventory_vars(&source.vars_json);
        apply_inventory_vars(&mut data, &vars);
    }
    Ok(StaticInventory { data, source_hosts })
}

fn constructed_data(c: &dyn Backend, item: &Inventory) -> AppResult<InventoryData> {
    let config = parse_config(&item.body)?;
    let input_ids = c.constructed_inputs(&item.id)?;
    if input_ids.iter().any(|id| id == &item.id) {
        return Err(ApiError::bad_vars(
            "constructed_inventory_input_is_the_inventory_itself",
            [("field", "input_ids".to_string())],
        ));
    }
    let data = constructed_input_data(c, &item.team_id, &input_ids)?;
    apply(data, &config)
}

pub fn constructed_input_data(
    c: &dyn Backend,
    team_id: &str,
    input_ids: &[String],
) -> AppResult<InventoryData> {
    if input_ids.is_empty() {
        return Err(ApiError::bad_vars(
            "constructed_inventory_needs_an_input",
            [("field", "input_ids".to_string())],
        ));
    }
    let mut data = InventoryData::default();
    for input_id in input_ids {
        let input = c.inventory(input_id)?.ok_or_else(|| {
            ApiError::bad_vars(
                "constructed_inventory_input_is_missing",
                [("id", input_id.clone()), ("field", "input_ids".to_string())],
            )
        })?;
        if input.team_id != team_id {
            return Err(ApiError::bad_vars(
                "constructed_inventory_input_is_missing",
                [("id", input_id.clone()), ("field", "input_ids".to_string())],
            ));
        }
        if input.source_kind == "constructed" {
            return Err(ApiError::bad_vars(
                "constructed_inventory_input_is_constructed",
                [("name", input.name), ("field", "input_ids".to_string())],
            ));
        }
        merge_data(&mut data, inventory_data(c, &input)?);
    }
    Ok(data)
}

/// Merge inventory texts and apply the adjacent `group_vars` and `host_vars`
/// files in source order. Directory variables override inline inventory
/// variables of the same name, and a later source overrides an earlier one.
#[cfg(test)]
pub fn merge_inventory_with_vars(bodies: &[&str], var_files: &[InventoryVarFile]) -> InventoryData {
    let mut data = merge_inventory(bodies);
    apply_inventory_vars(&mut data, var_files);
    data
}

/// Apply parsed `group_vars` and `host_vars` files to one parsed inventory.
///
/// A file applies only to a group or host that the inventory already defines,
/// except that `group_vars/all` creates the implicit `all` group. A vaulted
/// file contributes a masked placeholder instead of variables; its text is
/// never decrypted here.
pub fn apply_inventory_vars(data: &mut InventoryData, var_files: &[InventoryVarFile]) {
    for file in var_files {
        let Some((scope, rest)) = file.path.split_once('/') else {
            continue;
        };
        let Some(entity) = vars_entity(rest) else {
            continue;
        };
        let vaulted = file.body.trim_start().starts_with("$ANSIBLE_VAULT;");
        match scope {
            "group_vars" => {
                if entity == "all" {
                    ensure_group(&mut data.groups, "all");
                }
                let Some(group) = data.groups.iter_mut().find(|group| group.name == entity) else {
                    continue;
                };
                if vaulted {
                    push_unique(&mut group.masked, &file.path);
                } else {
                    let (vars, unsafe_vars) = parse_vars_document_with_unsafe(&file.body);
                    group.vars.extend(vars);
                    group.unsafe_vars.extend(unsafe_vars);
                }
            }
            "host_vars" => {
                let Some(host) = data.hosts.iter_mut().find(|host| host.name == entity) else {
                    continue;
                };
                if vaulted {
                    push_unique(&mut host.masked, &file.path);
                } else {
                    let (vars, unsafe_vars) = parse_vars_document_with_unsafe(&file.body);
                    host.vars.extend(vars);
                    host.unsafe_vars.extend(unsafe_vars);
                }
            }
            _ => {}
        }
    }
}

fn push_unique(items: &mut Vec<String>, value: &str) {
    if !items.iter().any(|item| item == value) {
        items.push(value.to_string());
    }
}

/// The group or host name in `all/accounts.yml` or `all.yml`.
fn vars_entity(rest: &str) -> Option<&str> {
    let mut parts = rest.split('/');
    let first = parts.next()?;
    if first.is_empty() || first.starts_with('.') {
        return None;
    }
    if parts.next().is_some() {
        return Some(first);
    }
    first
        .rsplit_once('.')
        .map(|(name, _)| name)
        .filter(|name| !name.is_empty())
}

/// Read `group_vars/` and `host_vars/` next to a project inventory file.
///
/// The result is bounded by file count and bytes. Symlinks, hidden files,
/// backup files, directories below a group or host directory, and files with
/// another extension are skipped. Ordering is deterministic by path.
pub fn read_inventory_vars(root: &Path, inventory_path: &str) -> Vec<InventoryVarFile> {
    let Ok(root) = root.canonicalize() else {
        return Vec::new();
    };
    let base = match inventory_path.rsplit_once('/') {
        Some((dir, _)) => root.join(dir),
        None => root.clone(),
    };
    let Ok(base) = base.canonicalize() else {
        return Vec::new();
    };
    if !base.starts_with(&root) {
        return Vec::new();
    }
    let mut files = Vec::new();
    let mut bytes = 0usize;
    for scope in ["group_vars", "host_vars"] {
        collect_var_scope(&base, scope, &mut files, &mut bytes);
    }
    files
}

fn collect_var_scope(
    base: &Path,
    scope: &str,
    files: &mut Vec<InventoryVarFile>,
    bytes: &mut usize,
) {
    let dir = base.join(scope);
    let Ok(meta) = fs::symlink_metadata(&dir) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    let dir_names: Vec<String> = entries
        .iter()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if ignored_var_name(&name) {
                return None;
            }
            entry
                .file_type()
                .ok()
                .filter(|kind| kind.is_dir())
                .map(|_| name)
        })
        .collect();
    for entry in entries {
        if files.len() >= MAX_VAR_FILES {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if ignored_var_name(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            collect_var_entity_dir(&entry.path(), scope, &name, files, bytes);
        } else if kind.is_file() && var_extension(&name).is_some() {
            let stem = name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(&name);
            if dir_names.iter().any(|dir| dir == stem) {
                continue;
            }
            let path = format!("{scope}/{name}");
            collect_var_file(&entry.path(), &path, files, bytes);
        }
    }
}

fn collect_var_entity_dir(
    dir: &Path,
    scope: &str,
    entity: &str,
    files: &mut Vec<InventoryVarFile>,
    bytes: &mut usize,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if files.len() >= MAX_VAR_FILES {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if ignored_var_name(&name) || var_extension(&name).is_none() {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_file() {
            continue;
        }
        let path = format!("{scope}/{entity}/{name}");
        collect_var_file(&entry.path(), &path, files, bytes);
    }
}

fn collect_var_file(
    path: &Path,
    stored: &str,
    files: &mut Vec<InventoryVarFile>,
    bytes: &mut usize,
) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if !meta.file_type().is_file() || meta.len() > MAX_VAR_FILE_BYTES {
        return;
    }
    let Ok(body) = fs::read_to_string(path) else {
        return;
    };
    let size = body.len();
    if bytes.saturating_add(size) > MAX_VAR_BYTES {
        return;
    }
    *bytes += size;
    files.push(InventoryVarFile {
        path: stored.to_string(),
        body,
    });
}

fn ignored_var_name(name: &str) -> bool {
    name.starts_with('.') || name.ends_with('~')
}

fn var_extension(name: &str) -> Option<&str> {
    let (_, ext) = name.rsplit_once('.')?;
    match ext {
        "yml" | "yaml" | "json" => Some(ext),
        _ => None,
    }
}

/// JSON encoded `group_vars` and `host_vars` files stored with a source.
pub fn encode_inventory_vars(files: &[InventoryVarFile]) -> String {
    serde_json::to_string(files).unwrap_or_else(|_| "[]".to_string())
}

/// Decode the stored JSON array. A malformed value is treated as no files.
pub fn decode_inventory_vars(raw: &str) -> Vec<InventoryVarFile> {
    let files: Vec<InventoryVarFile> = serde_json::from_str(raw).unwrap_or_default();
    without_shadowed_var_files(files)
}

/// Ansible uses `group_vars/<name>/` and ignores `group_vars/<name>.yml` when
/// both exist. Drop the file form so the stored data matches that lookup.
fn without_shadowed_var_files(files: Vec<InventoryVarFile>) -> Vec<InventoryVarFile> {
    let mut directories: Vec<(String, String)> = Vec::new();
    for file in &files {
        let mut parts = file.path.split('/');
        let (Some(scope), Some(entity)) = (parts.next(), parts.next()) else {
            continue;
        };
        if !matches!(scope, "group_vars" | "host_vars") || entity.is_empty() {
            continue;
        }
        if parts.next().is_some() {
            directories.push((scope.to_string(), entity.to_string()));
        }
    }
    files
        .into_iter()
        .filter(|file| {
            let mut parts = file.path.split('/');
            let (Some(scope), Some(rest)) = (parts.next(), parts.next()) else {
                return true;
            };
            if !matches!(scope, "group_vars" | "host_vars") || parts.next().is_some() {
                return true;
            }
            let Some((entity, _)) = rest.rsplit_once('.') else {
                return true;
            };
            !directories
                .iter()
                .any(|(dir_scope, dir_entity)| dir_scope == scope && dir_entity == entity)
        })
        .collect()
}

/// Read host names, groups and variables from an INI inventory or a simple YAML inventory.
///
/// Lines under `[group:vars]` and `[group:children]` are not hosts. A NetBox plugin
/// file has no static hosts until a sync replaces it with INI.
pub fn parse_hosts(body: &str) -> Vec<InventoryHost> {
    parse_inventory(body).hosts
}

/// Read hosts and their groups, including group variables and child groups.
pub fn parse_inventory(body: &str) -> InventoryData {
    #[cfg(feature = "test-helpers")]
    PARSE_CALLS.fetch_add(1, Ordering::Relaxed);
    if is_plugin_file(body) {
        return InventoryData::default();
    }
    if is_yaml_inventory(body) {
        return parse_yaml_inventory(body);
    }
    parse_ini(body)
}

pub fn validate_static_inventory(body: &str) -> AppResult<()> {
    if body.len() > MAX_STATIC_BYTES {
        return Err(ApiError::bad_vars(
            "inventory_body_is_too_large",
            [("max_bytes", MAX_STATIC_BYTES.to_string())],
        ));
    }
    if is_plugin_file(body) {
        return Ok(());
    }
    if looks_like_yaml_inventory(body) {
        if let Some(line) = find_yaml_error(body) {
            return Err(ApiError::bad_vars(
                "inventory_yaml_is_invalid",
                [("line", line.to_string())],
            ));
        }
        let data = parse_yaml_inventory(body);
        return check_static_data(&data);
    }
    let scan = scan_ini(body);
    if let Some(line) = scan.error {
        return Err(ApiError::bad_vars(
            "inventory_ini_is_invalid",
            [("line", line.to_string())],
        ));
    }
    let data = parse_ini(body);
    if let Some(group) = first_cycle_group(&data) {
        return Err(ApiError::bad_vars(
            "inventory_group_cycle",
            [("group", group)],
        ));
    }
    check_static_counts(scan.hosts, scan.groups)
}

fn check_static_data(data: &InventoryData) -> AppResult<()> {
    if let Some(group) = first_cycle_group(data) {
        return Err(ApiError::bad_vars(
            "inventory_group_cycle",
            [("group", group)],
        ));
    }
    check_static_counts(data.hosts.len(), data.groups.len())
}

pub(crate) fn first_cycle_group(data: &InventoryData) -> Option<String> {
    let parents = parent_map(data);
    let children = children_map(data);
    let mut names: BTreeSet<String> = data.groups.iter().map(|group| group.name.clone()).collect();
    names.extend(parents.keys().cloned());
    names.extend(children.keys().cloned());
    let components = group_components(&names, &children, &parents);
    let mut sizes: BTreeMap<usize, usize> = BTreeMap::new();
    for component in components.values() {
        let size = sizes.entry(*component).or_insert(0);
        *size = size.saturating_add(1);
    }
    for (name, component) in &components {
        if sizes.get(component).copied().unwrap_or(0) > 1 {
            return Some(name.clone());
        }
        if parents
            .get(name)
            .is_some_and(|items| items.iter().any(|parent| parent == name))
        {
            return Some(name.clone());
        }
    }
    None
}

/// Find the first line of a YAML inventory that cannot be parsed.
///
/// Returns the 1-based line number. Only a body that starts like a YAML
/// mapping is checked, so INI text keeps its own scanner.
pub fn find_yaml_error(body: &str) -> Option<usize> {
    if !looks_like_yaml_inventory(body) {
        return None;
    }
    match yaml_serde::from_str::<yaml_serde::Value>(body) {
        Ok(_) => None,
        Err(error) => {
            let line = error
                .location()
                .map(|location| location.line())
                .unwrap_or(1);
            Some(line.min(body.lines().count().max(1)))
        }
    }
}

fn check_static_counts(hosts: usize, groups: usize) -> AppResult<()> {
    if hosts > MAX_STATIC_HOSTS {
        return Err(ApiError::bad_vars(
            "inventory_has_too_many_hosts",
            [("max", MAX_STATIC_HOSTS.to_string())],
        ));
    }
    if groups > MAX_STATIC_GROUPS {
        return Err(ApiError::bad_vars(
            "inventory_has_too_many_groups",
            [("max", MAX_STATIC_GROUPS.to_string())],
        ));
    }
    Ok(())
}

pub(crate) struct GroupIndex {
    parents: BTreeMap<String, Vec<String>>,
    children: BTreeMap<String, Vec<String>>,
    depths: BTreeMap<String, usize>,
    positions: BTreeMap<String, usize>,
}

impl GroupIndex {
    pub(crate) fn new(data: &InventoryData) -> Self {
        let parents = parent_map(data);
        let children = children_map(data);
        let depths = group_depths(data, &parents, &children);
        let mut positions = BTreeMap::new();
        for (position, group) in data.groups.iter().enumerate() {
            positions.entry(group.name.clone()).or_insert(position);
        }
        Self {
            parents,
            children,
            depths,
            positions,
        }
    }

    pub(crate) fn host_groups(&self, host: &InventoryHost) -> Vec<String> {
        let mut names = BTreeSet::new();
        for group in &host.groups {
            collect_ancestors(group, &self.parents, &mut names);
        }
        if self.positions.contains_key("all") {
            names.insert("all".to_string());
        }
        names.into_iter().collect()
    }

    pub(crate) fn effective_vars(
        &self,
        data: &InventoryData,
        host: &InventoryHost,
    ) -> Vec<EffectiveVar> {
        let mut vars = BTreeMap::new();
        for (_, group) in self.ordered_groups(&self.host_groups(host)) {
            if let Some(item) = self.group(data, &group) {
                apply_group_vars(&mut vars, item);
            }
        }
        for (key, value) in &host.vars {
            vars.insert(key.clone(), (value.clone(), "host".into(), false));
        }
        for path in &host.masked {
            vars.insert(
                path.clone(),
                (MASKED_VALUE.to_string(), "host".to_string(), true),
            );
        }
        effective_map(vars)
    }

    pub(crate) fn context_vars(
        &self,
        data: &InventoryData,
        host: &InventoryHost,
        groups: &[String],
    ) -> BTreeMap<String, String> {
        let mut vars = BTreeMap::new();
        for (_, group) in self.ordered_groups(groups) {
            if let Some(item) = self.group(data, &group) {
                for (name, value) in &item.vars {
                    vars.insert(name.clone(), value.clone());
                }
                for name in &item.masked {
                    vars.insert(name.clone(), MASKED_VALUE.to_string());
                }
            }
        }
        for (name, value) in &host.vars {
            vars.insert(name.clone(), value.clone());
        }
        for name in &host.masked {
            vars.insert(name.clone(), MASKED_VALUE.to_string());
        }
        vars
    }

    pub(crate) fn group<'a>(
        &self,
        data: &'a InventoryData,
        name: &str,
    ) -> Option<&'a InventoryGroup> {
        self.positions
            .get(name)
            .and_then(|position| data.groups.get(*position))
    }

    fn ordered_groups(&self, groups: &[String]) -> Vec<(usize, String)> {
        let mut ordered: Vec<(usize, String)> = groups
            .iter()
            .map(|name| (self.depths.get(name).copied().unwrap_or(0), name.clone()))
            .collect();
        ordered.sort_by(|left, right| {
            let left_all = left.1 == "all";
            let right_all = right.1 == "all";
            (!left_all, left.0, &left.1).cmp(&(!right_all, right.0, &right.1))
        });
        ordered
    }

    fn collect_descendants(&self, name: &str, names: &mut BTreeSet<String>) {
        collect_descendants(name, &self.children, names);
    }
}

/// Group names of a host, including parents that list it through `children`.
pub fn host_groups(data: &InventoryData, host_name: &str) -> Vec<String> {
    let Some(host) = data.hosts.iter().find(|host| host.name == host_name) else {
        return Vec::new();
    };
    GroupIndex::new(data).host_groups(host)
}

/// Hosts in a group or in one of its child groups, in inventory order.
pub fn group_hosts<'a>(data: &'a InventoryData, group_name: &str) -> Vec<&'a InventoryHost> {
    if group_name == "all" {
        return data.hosts.iter().collect();
    }
    let index = GroupIndex::new(data);
    let mut names = BTreeSet::new();
    index.collect_descendants(group_name, &mut names);
    data.hosts
        .iter()
        .filter(|host| host.groups.iter().any(|group| names.contains(group)))
        .collect()
}

pub(crate) fn group_parents(data: &InventoryData) -> BTreeMap<&str, Vec<&str>> {
    let mut parents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for group in &data.groups {
        for child in &group.children {
            parents
                .entry(child.as_str())
                .or_default()
                .push(group.name.as_str());
        }
    }
    parents
}

pub(crate) fn group_count(data: &InventoryData) -> usize {
    let parents = group_parents(data);
    let mut with_hosts: BTreeSet<&str> = BTreeSet::new();
    for host in &data.hosts {
        for group in &host.groups {
            with_hosts.insert(group.as_str());
        }
    }
    let mut pending: Vec<&str> = with_hosts.iter().copied().collect();
    while let Some(name) = pending.pop() {
        if let Some(items) = parents.get(name) {
            for parent in items {
                if with_hosts.insert(*parent) {
                    pending.push(*parent);
                }
            }
        }
    }
    data.groups
        .iter()
        .filter(|group| group.name != "all" && group.name != "ungrouped")
        .filter(|group| with_hosts.contains(group.name.as_str()))
        .count()
}

/// Effective variables of a host in Ansible precedence order.
///
/// `all` is lowest, a child group overrides its parent groups, and host variables
/// override every group. Variables of unrelated groups merge by name.
pub fn effective_vars(data: &InventoryData, host_name: &str) -> Vec<EffectiveVar> {
    let Some(host) = data.hosts.iter().find(|host| host.name == host_name) else {
        return Vec::new();
    };
    GroupIndex::new(data).effective_vars(data, host)
}

/// Effective variables of a group in Ansible precedence order.
///
/// The group's own directory variables override its parents and `all`, just as
/// they do for a host. A group page shows this inherited view.
pub fn effective_group_vars(data: &InventoryData, group_name: &str) -> Vec<EffectiveVar> {
    let index = GroupIndex::new(data);
    if index.group(data, group_name).is_none() {
        return Vec::new();
    }
    let mut names = BTreeSet::new();
    collect_ancestors(group_name, &index.parents, &mut names);
    if index.positions.contains_key("all") {
        names.insert("all".to_string());
    }
    let mut vars = BTreeMap::new();
    for (_, group) in index.ordered_groups(&names.into_iter().collect::<Vec<_>>()) {
        if let Some(item) = index.group(data, &group) {
            apply_group_vars(&mut vars, item);
        }
    }
    effective_map(vars)
}

fn apply_group_vars(vars: &mut BTreeMap<String, (String, String, bool)>, group: &InventoryGroup) {
    for (key, value) in &group.vars {
        vars.insert(key.clone(), (value.clone(), group.name.clone(), false));
    }
    for path in &group.masked {
        vars.insert(
            path.clone(),
            (MASKED_VALUE.to_string(), group.name.clone(), true),
        );
    }
}

fn effective_map(vars: BTreeMap<String, (String, String, bool)>) -> Vec<EffectiveVar> {
    vars.into_iter()
        .map(|(name, (value, origin, masked))| EffectiveVar {
            name,
            value,
            origin,
            masked,
        })
        .collect()
}

#[cfg(test)]
fn ordered_groups(data: &InventoryData, groups: &[String]) -> Vec<(usize, String)> {
    GroupIndex::new(data).ordered_groups(groups)
}

fn parent_map(data: &InventoryData) -> BTreeMap<String, Vec<String>> {
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for group in &data.groups {
        for child in &group.children {
            parents
                .entry(child.clone())
                .or_default()
                .push(group.name.clone());
        }
    }
    parents
}

fn children_map(data: &InventoryData) -> BTreeMap<String, Vec<String>> {
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for group in &data.groups {
        for child in &group.children {
            children
                .entry(group.name.clone())
                .or_default()
                .push(child.clone());
        }
    }
    children
}

fn collect_ancestors(
    name: &str,
    parents: &BTreeMap<String, Vec<String>>,
    names: &mut BTreeSet<String>,
) {
    let mut pending = vec![name.to_string()];
    while let Some(current) = pending.pop() {
        if !names.insert(current.clone()) {
            continue;
        }
        if let Some(items) = parents.get(&current) {
            for parent in items {
                if !names.contains(parent) {
                    pending.push(parent.clone());
                }
            }
        }
    }
}

fn collect_descendants(
    name: &str,
    children: &BTreeMap<String, Vec<String>>,
    names: &mut BTreeSet<String>,
) {
    let mut pending = vec![name.to_string()];
    while let Some(current) = pending.pop() {
        if !names.insert(current.clone()) {
            continue;
        }
        if let Some(items) = children.get(&current) {
            for child in items {
                if !names.contains(child) {
                    pending.push(child.clone());
                }
            }
        }
    }
}

fn group_depths(
    data: &InventoryData,
    parents: &BTreeMap<String, Vec<String>>,
    children: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, usize> {
    let mut names: BTreeSet<String> = data.groups.iter().map(|group| group.name.clone()).collect();
    names.extend(parents.keys().cloned());
    names.extend(children.keys().cloned());
    let components = group_components(&names, children, parents);
    component_depths(&components, parents)
}

fn group_components(
    names: &BTreeSet<String>,
    children: &BTreeMap<String, Vec<String>>,
    parents: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, usize> {
    let order = finish_order(names, children);
    let mut components: BTreeMap<String, usize> = BTreeMap::new();
    let mut next = 0;
    for start in order.iter().rev() {
        if components.contains_key(start) {
            continue;
        }
        let mut pending = vec![start.clone()];
        while let Some(name) = pending.pop() {
            if components.contains_key(&name) {
                continue;
            }
            components.insert(name.clone(), next);
            if let Some(items) = parents.get(&name) {
                for parent in items {
                    if !components.contains_key(parent) {
                        pending.push(parent.clone());
                    }
                }
            }
        }
        next += 1;
    }
    components
}

fn finish_order(names: &BTreeSet<String>, children: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut order = Vec::new();
    for start in names {
        if visited.contains(start) {
            continue;
        }
        let mut pending = vec![(start.clone(), false)];
        while let Some((name, expanded)) = pending.pop() {
            if expanded {
                order.push(name);
                continue;
            }
            if !visited.insert(name.clone()) {
                continue;
            }
            pending.push((name.clone(), true));
            if let Some(items) = children.get(&name) {
                for child in items.iter().rev() {
                    if !visited.contains(child) {
                        pending.push((child.clone(), false));
                    }
                }
            }
        }
    }
    order
}

fn component_depths(
    components: &BTreeMap<String, usize>,
    parents: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, usize> {
    let count = components.values().copied().max().map_or(0, |max| max + 1);
    let mut children: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); count];
    let mut pending = vec![0usize; count];
    for (name, component) in components {
        for parent in parents.get(name).into_iter().flatten() {
            let Some(from) = components.get(parent) else {
                continue;
            };
            if from != component
                && children
                    .get_mut(*from)
                    .is_some_and(|set| set.insert(*component))
            {
                if let Some(count) = pending.get_mut(*component) {
                    *count += 1;
                }
            }
        }
    }
    let mut depth = vec![0usize; count];
    let mut ready: VecDeque<usize> = (0..count)
        .filter(|item| pending.get(*item) == Some(&0))
        .collect();
    while let Some(component) = ready.pop_front() {
        let next = depth.get(component).copied().unwrap_or(0).saturating_add(1);
        for child in children.get(component).into_iter().flatten() {
            if let Some(value) = depth.get_mut(*child) {
                *value = (*value).max(next);
            }
            if let Some(count) = pending.get_mut(*child) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    ready.push_back(*child);
                }
            }
        }
    }
    components
        .iter()
        .map(|(name, item)| (name.clone(), depth.get(*item).copied().unwrap_or(0)))
        .collect()
}

/// Find the first line of a static INI inventory that Ansible cannot read.
///
/// Returns the 1-based line number. Plugin files and YAML inventories are
/// not INI, so they have no line to report.
#[cfg(test)]
pub fn find_ini_error(body: &str) -> Option<usize> {
    if is_plugin_file(body) || is_yaml_inventory(body) {
        return None;
    }
    scan_ini(body).error
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IniSection {
    Hosts,
    Vars,
    Children,
}

struct IniScan {
    error: Option<usize>,
    hosts: usize,
    groups: usize,
}

impl IniScan {
    fn error(line: usize) -> Self {
        Self {
            error: Some(line),
            hosts: 0,
            groups: 0,
        }
    }
}

fn scan_ini(body: &str) -> IniScan {
    let mut section = IniSection::Hosts;
    let mut saw_section = false;
    let mut hosts: HashSet<String> = HashSet::new();
    let mut groups: HashSet<String> = HashSet::new();
    for (index, raw) in body.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            let Ok((name, next)) = scan_ini_header(line) else {
                return IniScan::error(index + 1);
            };
            groups.insert(name);
            section = next;
            saw_section = true;
            continue;
        }
        match section {
            IniSection::Vars => {}
            IniSection::Children => scan_ini_children(&mut groups, line),
            IniSection::Hosts => {
                if scan_ini_host(&mut hosts, &mut groups, saw_section, line).is_err() {
                    return IniScan::error(index + 1);
                }
            }
        }
    }
    IniScan {
        error: None,
        hosts: hosts.len(),
        groups: groups.len(),
    }
}

fn scan_ini_header(line: &str) -> Result<(String, IniSection), ()> {
    let inner = line
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .ok_or(())?;
    let (name, next) = if let Some(name) = inner.strip_suffix(":vars") {
        (name, IniSection::Vars)
    } else if let Some(name) = inner.strip_suffix(":children") {
        (name, IniSection::Children)
    } else {
        (inner, IniSection::Hosts)
    };
    let name = name.trim();
    if name.is_empty() {
        return Err(());
    }
    Ok((name.to_string(), next))
}

fn scan_ini_children(groups: &mut HashSet<String>, line: &str) {
    for part in host_line_tokens(line) {
        for child in part.split(',') {
            let child = child.trim();
            if !child.is_empty() {
                groups.insert(child.to_string());
            }
        }
    }
}

fn scan_ini_host(
    hosts: &mut HashSet<String>,
    groups: &mut HashSet<String>,
    saw_section: bool,
    line: &str,
) -> Result<(), ()> {
    let mut parts = host_line_tokens(line).into_iter();
    let Some(name) = parts.next() else {
        return Ok(());
    };
    if name.contains('=') {
        return Err(());
    }
    for part in parts {
        if let Some((key, _)) = part.split_once('=') {
            if key.is_empty() {
                return Err(());
            }
        }
    }
    if !saw_section {
        groups.insert("ungrouped".to_string());
    }
    hosts.insert(name);
    Ok(())
}

fn parse_ini(body: &str) -> InventoryData {
    let mut data = InventoryData::default();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    let mut host_index: HashMap<String, usize> = HashMap::new();
    let mut group = "ungrouped".to_string();
    let mut section = IniSection::Hosts;
    for raw in body.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some((name, next)) = parse_ini_header(line) {
            group = name;
            section = next;
            ensure_group_at(&mut data.groups, &mut group_index, &group);
            continue;
        }
        match section {
            IniSection::Vars => parse_ini_vars(&mut data, &group_index, &group, line),
            IniSection::Children => {
                parse_ini_children(&mut data, &mut group_index, &group, line);
            }
            IniSection::Hosts => {
                parse_ini_host(&mut data, &mut group_index, &mut host_index, &group, line);
            }
        }
    }
    data
}

fn parse_ini_header(line: &str) -> Option<(String, IniSection)> {
    if !line.starts_with('[') || !line.ends_with(']') || line.len() < 2 {
        return None;
    }
    let inner = line
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))?;
    let (name, section) = if let Some(name) = inner.strip_suffix(":vars") {
        (name, IniSection::Vars)
    } else if let Some(name) = inner.strip_suffix(":children") {
        (name, IniSection::Children)
    } else {
        (inner, IniSection::Hosts)
    };
    Some((name.trim().to_string(), section))
}

fn parse_ini_vars(
    data: &mut InventoryData,
    group_index: &HashMap<String, usize>,
    group: &str,
    line: &str,
) {
    for part in host_line_tokens(line) {
        if let Some((key, value)) = part.split_once('=') {
            if !key.is_empty() {
                set_group_var(&mut data.groups, group_index, group, key, value, false);
            }
        }
    }
}

fn parse_ini_children(
    data: &mut InventoryData,
    group_index: &mut HashMap<String, usize>,
    group: &str,
    line: &str,
) {
    for part in host_line_tokens(line) {
        for child in part.split(',') {
            let child = child.trim();
            if !child.is_empty() {
                ensure_group_at(&mut data.groups, group_index, child);
                add_child(&mut data.groups, group_index, group, child);
            }
        }
    }
}

fn parse_ini_host(
    data: &mut InventoryData,
    group_index: &mut HashMap<String, usize>,
    host_index: &mut HashMap<String, usize>,
    group: &str,
    line: &str,
) {
    let mut parts = host_line_tokens(line).into_iter();
    let Some(name) = parts.next() else {
        return;
    };
    if name.contains('=') {
        return;
    }
    let mut vars = BTreeMap::new();
    for part in parts {
        if let Some((key, value)) = part.split_once('=') {
            if !key.is_empty() {
                vars.insert(key.to_string(), value.to_string());
            }
        }
    }
    ensure_group_at(&mut data.groups, group_index, group);
    if let Some(existing) = host_index
        .get(&name)
        .and_then(|index| data.hosts.get_mut(*index))
    {
        if !existing.groups.iter().any(|item| item == group) {
            existing.groups.push(group.to_string());
        }
        existing.vars.extend(vars);
    } else {
        host_index.insert(name.clone(), data.hosts.len());
        data.hosts.push(InventoryHost {
            name,
            groups: vec![group.to_string()],
            vars,
            masked: Vec::new(),
            unsafe_vars: BTreeSet::new(),
        });
    }
}

fn ensure_group(groups: &mut Vec<InventoryGroup>, name: &str) {
    if !groups.iter().any(|group| group.name == name) {
        groups.push(InventoryGroup {
            name: name.to_string(),
            ..InventoryGroup::default()
        });
    }
}

fn ensure_group_at(
    groups: &mut Vec<InventoryGroup>,
    index: &mut HashMap<String, usize>,
    name: &str,
) {
    if index.contains_key(name) {
        return;
    }
    index.insert(name.to_string(), groups.len());
    groups.push(InventoryGroup {
        name: name.to_string(),
        ..InventoryGroup::default()
    });
}

fn set_group_var(
    groups: &mut [InventoryGroup],
    index: &HashMap<String, usize>,
    name: &str,
    key: &str,
    value: &str,
    unsafe_value: bool,
) {
    if let Some(group) = index
        .get(name)
        .and_then(|position| groups.get_mut(*position))
    {
        group.vars.insert(key.to_string(), value.to_string());
        if unsafe_value {
            group.unsafe_vars.insert(key.to_string());
        }
    }
}

fn add_child(
    groups: &mut [InventoryGroup],
    index: &HashMap<String, usize>,
    name: &str,
    child: &str,
) {
    if let Some(group) = index
        .get(name)
        .and_then(|position| groups.get_mut(*position))
    {
        if !group.children.iter().any(|item| item == child) {
            group.children.push(child.to_string());
        }
    }
}

/// Tokens of an INI host line. Quoted values keep their spaces; a line with
/// unbalanced quotes falls back to plain whitespace splitting.
fn host_line_tokens(line: &str) -> Vec<String> {
    match shlex::split(line) {
        Some(tokens) => tokens,
        None => line.split_whitespace().map(str::to_string).collect(),
    }
}

fn strip_comment(line: &str) -> &str {
    match line.find('#') {
        Some(index) => &line[..index],
        None => line,
    }
}

fn significant_lines(body: &str) -> Vec<&str> {
    body.lines()
        .map(|line| line.split('#').next().unwrap_or(line).trim())
        .filter(|line| !line.is_empty() && *line != "---")
        .collect()
}

fn is_plugin_file(body: &str) -> bool {
    significant_lines(body)
        .iter()
        .any(|line| line.starts_with("plugin:"))
}

fn is_yaml_inventory(body: &str) -> bool {
    let lines = significant_lines(body);
    let Some(first) = lines.first() else {
        return false;
    };
    !first.starts_with('[')
        && !first.starts_with('-')
        && first.ends_with(':')
        && lines.iter().any(|line| line.ends_with("hosts:"))
}

fn looks_like_yaml_inventory(body: &str) -> bool {
    if is_yaml_inventory(body) {
        return true;
    }
    let lines = significant_lines(body);
    let Some(first) = lines.first() else {
        return false;
    };
    !first.starts_with('[')
        && !first.starts_with('-')
        && (first.ends_with(':') || first.contains(": "))
}

struct YamlInventoryParser {
    data: InventoryData,
    group_index: HashMap<String, usize>,
    host_index: HashMap<String, usize>,
    group_stack: Vec<(usize, String)>,
    host: Option<String>,
    host_indent: Option<usize>,
    var_stack: Vec<(usize, String)>,
    hosts_indent: Option<usize>,
    vars_indent: Option<usize>,
    children_indent: Option<usize>,
}

impl YamlInventoryParser {
    fn new() -> Self {
        Self {
            data: InventoryData::default(),
            group_index: HashMap::new(),
            host_index: HashMap::new(),
            group_stack: Vec::new(),
            host: None,
            host_indent: None,
            var_stack: Vec::new(),
            hosts_indent: None,
            vars_indent: None,
            children_indent: None,
        }
    }

    fn parse(mut self, body: &str) -> InventoryData {
        for raw in body.lines() {
            let Some(code) = raw.split('#').next() else {
                continue;
            };
            if code.trim().is_empty() || code.trim() == "---" {
                continue;
            }
            let indent = code.chars().take_while(|ch| *ch == ' ').count();
            let line = code.trim();
            if line.starts_with('-') {
                continue;
            }
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let key = yaml_key_text(key.trim());
            let raw_value = value.trim();
            let unsafe_value = raw_value.starts_with("!unsafe");
            let value = yaml_text(raw_value);
            if key.is_empty() {
                continue;
            }
            self.line(indent, &key, value, unsafe_value);
        }
        self.data
    }

    fn line(&mut self, indent: usize, key: &str, value: &str, unsafe_value: bool) {
        self.close_blocks(indent);
        let group = self.group();
        if self.open_block(indent, key, value, &group) {
            return;
        }
        if self.hosts_indent.is_some() {
            self.host_line(indent, key, value, &group, unsafe_value);
            return;
        }
        if self.vars_indent.is_some() {
            if !value.is_empty() {
                set_group_var(
                    &mut self.data.groups,
                    &self.group_index,
                    &group,
                    key,
                    value,
                    unsafe_value,
                );
            }
            return;
        }
        if self.children_indent.is_some() {
            if value.is_empty() {
                ensure_group_at(&mut self.data.groups, &mut self.group_index, key);
                add_child(&mut self.data.groups, &self.group_index, &group, key);
                self.group_stack.push((indent, key.to_string()));
            }
            return;
        }
        if value.is_empty() {
            ensure_group_at(&mut self.data.groups, &mut self.group_index, key);
            self.group_stack.push((indent, key.to_string()));
        }
    }

    fn close_blocks(&mut self, indent: usize) {
        if self.hosts_indent.is_some_and(|level| indent <= level) {
            self.host = None;
            self.host_indent = None;
            self.var_stack.clear();
            self.hosts_indent = None;
        }
        if self.vars_indent.is_some_and(|level| indent <= level) {
            self.vars_indent = None;
        }
        if self.children_indent.is_some_and(|level| indent <= level) {
            self.children_indent = None;
        }
        while self
            .group_stack
            .last()
            .is_some_and(|(level, _)| *level >= indent)
        {
            self.group_stack.pop();
        }
    }

    fn group(&self) -> String {
        self.group_stack
            .last()
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| "all".to_string())
    }

    fn open_block(&mut self, indent: usize, key: &str, value: &str, group: &str) -> bool {
        if !value.is_empty() {
            return false;
        }
        match key {
            "hosts" => {
                ensure_group_at(&mut self.data.groups, &mut self.group_index, group);
                self.host = None;
                self.hosts_indent = Some(indent);
                true
            }
            "vars" => {
                ensure_group_at(&mut self.data.groups, &mut self.group_index, group);
                self.vars_indent = Some(indent);
                true
            }
            "children" => {
                ensure_group_at(&mut self.data.groups, &mut self.group_index, group);
                self.children_indent = Some(indent);
                true
            }
            _ => false,
        }
    }

    fn host_line(
        &mut self,
        indent: usize,
        key: &str,
        value: &str,
        group: &str,
        unsafe_value: bool,
    ) {
        while self
            .var_stack
            .last()
            .is_some_and(|(level, _)| *level >= indent)
        {
            self.var_stack.pop();
        }
        if value.is_empty() {
            if self.host.is_some() && self.host_indent.is_some_and(|level| indent > level) {
                self.var_stack.push((indent, key.to_string()));
            } else {
                self.host = Some(key.to_string());
                self.host_indent = Some(indent);
                self.var_stack.clear();
                remember_host(
                    &mut self.data,
                    &mut self.group_index,
                    &mut self.host_index,
                    key,
                    group,
                );
            }
        } else if let Some(name) = &self.host {
            let mut full = String::new();
            for (_, part) in &self.var_stack {
                full.push_str(part);
                full.push('.');
            }
            full.push_str(key);
            set_var(
                &mut self.data.hosts,
                &self.host_index,
                name,
                &full,
                value,
                unsafe_value,
            );
        }
    }
}

fn parse_yaml_inventory(body: &str) -> InventoryData {
    YamlInventoryParser::new().parse(body)
}

fn yaml_text(value: &str) -> &str {
    let value = value
        .strip_prefix("!unsafe")
        .map(str::trim_start)
        .unwrap_or(value);
    value.trim_matches('"').trim_matches('\'')
}

fn yaml_key_text(value: &str) -> Cow<'_, str> {
    if value.starts_with('"') && value.ends_with('"') {
        if let Ok(decoded) = serde_json::from_str::<String>(value) {
            return Cow::Owned(decoded);
        }
    }
    Cow::Borrowed(value.trim_matches('\''))
}

/// Read a `group_vars` or `host_vars` YAML or JSON document.
///
/// Top-level names stay top-level; a nested mapping or sequence is rendered as
/// compact JSON so Ansible's replace-by-key precedence survives in the UI.
/// JSON files are read as JSON and YAML files through the small block parser
/// below.
/// Read a `group_vars` or `host_vars` document and keep the names that carried
/// the `!unsafe` YAML tag.
pub fn parse_vars_document_with_unsafe(body: &str) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let trimmed = body.trim_start();
    let value = if trimmed.starts_with('{') {
        match serde_json::from_str::<Value>(body) {
            Ok(value) => value,
            Err(_) => {
                let lines = var_lines(body);
                parse_var_block(&lines, 0, 0).0
            }
        }
    } else {
        let lines = var_lines(body);
        let (value, _) = parse_var_block(&lines, 0, 0);
        value
    };
    let mut vars = BTreeMap::new();
    let mut unsafe_vars = BTreeSet::new();
    if let Value::Object(map) = value {
        for (name, value) in map {
            let rendered = render_var_value(&value);
            if let Some(stripped) = strip_unsafe(&rendered) {
                unsafe_vars.insert(name.clone());
                vars.insert(name, stripped);
            } else {
                vars.insert(name, rendered);
            }
        }
    }
    (vars, unsafe_vars)
}

fn strip_unsafe(text: &str) -> Option<String> {
    let rest = text.strip_prefix("!unsafe")?.trim_start();
    Some(rest.trim_matches('"').trim_matches('\'').to_string())
}

fn render_var_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).unwrap_or_default(),
    }
}

#[derive(Clone, Copy)]
struct VarLine<'a> {
    indent: usize,
    text: &'a str,
}

fn var_lines(body: &str) -> Vec<VarLine<'_>> {
    body.lines()
        .filter_map(|raw| {
            let code = strip_yaml_comment(raw);
            let text = code.trim();
            if text.is_empty() || text == "---" || text == "..." || text.starts_with('%') {
                return None;
            }
            let indent = code.chars().take_while(|ch| *ch == ' ').count();
            Some(VarLine { indent, text })
        })
        .collect()
}

/// Remove a `#` comment that is not inside single or double quotes.
fn strip_yaml_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some('"') if ch == '\\' => escaped = true,
            Some(active) if ch == active => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '#' && (index == 0 || line[..index].ends_with([' ', '\t'])) => {
                return &line[..index];
            }
            None => {}
        }
    }
    line
}

fn parse_var_block(lines: &[VarLine<'_>], start: usize, indent: usize) -> (Value, usize) {
    if let Some(line) = lines.get(start) {
        if line.indent == indent && is_var_item(line.text) {
            return parse_var_sequence(lines, start, indent);
        }
    }
    parse_var_map(lines, start, indent)
}

fn is_var_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

fn parse_var_map(lines: &[VarLine<'_>], mut index: usize, indent: usize) -> (Value, usize) {
    let mut map = serde_json::Map::new();
    while let Some(line) = lines.get(index) {
        if line.indent != indent || is_var_item(line.text) {
            break;
        }
        let Some((key, rest)) = split_var_key(line.text) else {
            index += 1;
            continue;
        };
        let (value, next) = parse_var_value(lines, index + 1, indent, rest);
        map.insert(key, value);
        index = next;
    }
    (Value::Object(map), index)
}

fn parse_var_sequence(lines: &[VarLine<'_>], mut index: usize, indent: usize) -> (Value, usize) {
    let mut items = Vec::new();
    while let Some(line) = lines.get(index) {
        if line.indent != indent || !is_var_item(line.text) {
            break;
        }
        let rest = line.text.get(1..).unwrap_or_default().trim_start();
        if rest.is_empty() {
            let next = index + 1;
            match lines.get(next) {
                Some(next_line) if next_line.indent > indent => {
                    let (value, after) = parse_var_block(lines, next, next_line.indent);
                    items.push(value);
                    index = after;
                }
                _ => {
                    items.push(Value::Null);
                    index = next;
                }
            }
            continue;
        }
        if split_var_key(rest).is_some() {
            // A mapping item starts on the dash line. Rebuild it as a block at
            // the item's continuation indentation.
            let child_indent = indent + 2;
            let mut sub = vec![VarLine {
                indent: child_indent,
                text: rest,
            }];
            let mut after = index + 1;
            while let Some(next_line) = lines.get(after) {
                if next_line.indent <= indent {
                    break;
                }
                sub.push(*next_line);
                after += 1;
            }
            let (value, _) = parse_var_map(&sub, 0, child_indent);
            items.push(value);
            index = after;
        } else {
            items.push(Value::String(parse_var_scalar(rest)));
            index += 1;
        }
    }
    (Value::Array(items), index)
}

fn parse_var_value(
    lines: &[VarLine<'_>],
    index: usize,
    indent: usize,
    rest: &str,
) -> (Value, usize) {
    if rest.is_empty() {
        if let Some(line) = lines.get(index) {
            if line.indent > indent {
                return parse_var_block(lines, index, line.indent);
            }
        }
        return (Value::Null, index);
    }
    if rest == "|" || rest == ">" || rest.starts_with("|-") || rest.starts_with(">-") {
        let folded = rest.starts_with('>');
        let mut parts = Vec::new();
        let mut after = index;
        while let Some(line) = lines.get(after) {
            if line.indent <= indent {
                break;
            }
            parts.push(line.text);
            after += 1;
        }
        let text = if folded {
            parts.join(" ")
        } else {
            parts.join("\n")
        };
        return (Value::String(text), after);
    }
    (Value::String(parse_var_scalar(rest)), index)
}

fn split_var_key(text: &str) -> Option<(String, &str)> {
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some('"') if ch == '\\' => escaped = true,
            Some(active) if ch == active => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == ':'
                && (index + 1 == text.len() || text[index + 1..].starts_with(' ')) =>
            {
                let key = parse_var_scalar(text[..index].trim());
                if key.is_empty() {
                    return None;
                }
                return Some((key, text[index + 1..].trim()));
            }
            None => {}
        }
    }
    None
}

fn parse_var_scalar(text: &str) -> String {
    let value = text.trim();
    let bytes = value.as_bytes();
    if let [first, .., last] = bytes {
        if (*first == b'"' && *last == b'"') || (*first == b'\'' && *last == b'\'') {
            return value
                .get(1..value.len() - 1)
                .unwrap_or_default()
                .to_string();
        }
    }
    value.to_string()
}

fn remember_host(
    data: &mut InventoryData,
    group_index: &mut HashMap<String, usize>,
    host_index: &mut HashMap<String, usize>,
    name: &str,
    group: &str,
) {
    ensure_group_at(&mut data.groups, group_index, group);
    if let Some(existing) = host_index
        .get(name)
        .and_then(|position| data.hosts.get_mut(*position))
    {
        if !existing.groups.iter().any(|item| item == group) {
            existing.groups.push(group.to_string());
        }
    } else {
        host_index.insert(name.to_string(), data.hosts.len());
        data.hosts.push(InventoryHost {
            name: name.to_string(),
            groups: vec![group.to_string()],
            vars: BTreeMap::new(),
            masked: Vec::new(),
            unsafe_vars: BTreeSet::new(),
        });
    }
}

fn set_var(
    hosts: &mut [InventoryHost],
    index: &HashMap<String, usize>,
    name: &str,
    key: &str,
    value: &str,
    unsafe_value: bool,
) {
    if let Some(host) = index
        .get(name)
        .and_then(|position| hosts.get_mut(*position))
    {
        host.vars.insert(key.to_string(), value.to_string());
        if unsafe_value {
            host.unsafe_vars.insert(key.to_string());
        }
    }
}

#[derive(Clone)]
struct NbHost {
    name: String,
    ansible_host: Option<String>,
    netbox_id: Option<i64>,
    is_virtual: bool,
    groups: Vec<String>,
    group_keys: Vec<(String, String)>,
    vars: BTreeMap<String, Value>,
    dropped_vars: Vec<String>,
}

/// A URL that is not a usable NetBox address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndpointError {
    /// Not an `http` or `https` URL, or one of the old size or character rules
    /// failed.
    Invalid,
    /// The literal address, or a resolved address, is a loopback, link-local,
    /// metadata, unspecified, multicast, or broadcast target.
    Blocked,
}

const ENDPOINT_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// AWS exposes its IPv6 instance metadata service on this unique-local
/// address. The rest of `fc00::/7` stays available for an internal NetBox.
const AWS_IPV6_METADATA: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);
const NAT64_PREFIX: [u8; 12] = [0x00, 0x64, 0xff, 0x9b, 0, 0, 0, 0, 0, 0, 0, 0];

/// True when the URL passes the strict address policy. DNS names are resolved
/// with a bounded lookup; a name that does not resolve now is left to the
/// request so an offline setup can still save its credential.
#[cfg(test)]
pub async fn valid_endpoint(url: &str) -> bool {
    endpoint_error_with(url, false).await.is_ok()
}

/// The synchronous part of the check. Credential validation keeps this in its
/// sync secret check and runs the address check separately.
pub fn valid_endpoint_syntax(url: &str) -> bool {
    parse_endpoint(url).is_some()
}

/// The HTTP request policy. The `test-helpers` feature allows a literal
/// loopback address so the integration tests can reach their in-process mock
/// server. It never allows a hostname such as `localhost`, a resolved
/// loopback address, or a link-local target, and it is absent from release
/// builds.
pub(crate) async fn request_endpoint_error(url: &str) -> Result<(), EndpointError> {
    endpoint_error_with(url, cfg!(any(test, feature = "test-helpers"))).await
}

/// The request policy with the keyed message the API returns.
pub(crate) async fn check_request_endpoint(url: &str) -> Result<(), String> {
    match request_endpoint_error(url).await {
        Ok(()) => Ok(()),
        Err(EndpointError::Blocked) => Err("netbox_endpoint_is_blocked".into()),
        Err(EndpointError::Invalid) => Err("the_netbox_address_must_be_http_or_https".into()),
    }
}

async fn endpoint_error_with(url: &str, allow_loopback_literal: bool) -> Result<(), EndpointError> {
    let parsed = parse_endpoint(url).ok_or(EndpointError::Invalid)?;
    match parsed.host().ok_or(EndpointError::Invalid)? {
        Host::Ipv4(ip) => {
            if allow_loopback_literal && ip.is_loopback() {
                return Ok(());
            }
            if blocked_ip(IpAddr::V4(ip)) {
                Err(EndpointError::Blocked)
            } else {
                Ok(())
            }
        }
        Host::Ipv6(ip) => {
            if allow_loopback_literal && ip.is_loopback() {
                return Ok(());
            }
            if blocked_ip(IpAddr::V6(ip)) {
                Err(EndpointError::Blocked)
            } else {
                Ok(())
            }
        }
        Host::Domain(domain) => {
            let port = parsed
                .port_or_known_default()
                .ok_or(EndpointError::Invalid)?;
            check_domain(domain, port).await
        }
    }
}

fn parse_endpoint(url: &str) -> Option<Url> {
    if url.len() >= 300
        || url.contains("..")
        || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    let parsed = Url::parse(url).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    parsed.host()?;
    Some(parsed)
}

fn pinned_host(url: &str) -> Option<(String, u16)> {
    let parsed = Url::parse(url).ok()?;
    let port = parsed.port_or_known_default()?;
    match parsed.host()? {
        Host::Domain(domain) => Some((domain.to_string(), port)),
        Host::Ipv4(_) | Host::Ipv6(_) => None,
    }
}

async fn check_domain(domain: &str, port: u16) -> Result<(), EndpointError> {
    let name = domain.trim_end_matches('.').to_ascii_lowercase();
    // RFC 6761 reserves `localhost` and its subdomains for loopback.
    if name == "localhost" || name.ends_with(".localhost") {
        return Err(EndpointError::Blocked);
    }
    let lookup = tokio::time::timeout(
        ENDPOINT_LOOKUP_TIMEOUT,
        tokio::net::lookup_host((name.as_str(), port)),
    )
    .await;
    let Ok(Ok(addresses)) = lookup else {
        return Ok(());
    };
    for address in addresses {
        if blocked_ip(address.ip()) {
            return Err(EndpointError::Blocked);
        }
    }
    Ok(())
}

fn blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => blocked_ipv4(ip),
        IpAddr::V6(ip) => blocked_ipv6(ip),
    }
}

fn blocked_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        // `0.0.0.0/8` is this network and never a public target.
        || ip.octets()[0] == 0
        // Shared address space, including the metadata service on 100.100.100.200.
        || (ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
}

fn blocked_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback()
        || ip.is_unicast_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip == AWS_IPV6_METADATA
    {
        return true;
    }
    // IPv4-mapped (`::ffff:127.0.0.1`), IPv4-compatible (`::127.0.0.1`),
    // NAT64 (`64:ff9b::/96`), and 6to4 (`2002::/16`) forms carry an IPv4
    // address that must pass the same check.
    ip.to_ipv4().is_some_and(blocked_ipv4) || embedded_ipv4(ip).is_some_and(blocked_ipv4)
}

fn embedded_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let octets = ip.octets();
    if octets[..12] == NAT64_PREFIX {
        return Some(Ipv4Addr::new(
            octets[12], octets[13], octets[14], octets[15],
        ));
    }
    if octets[0] == 0x20 && octets[1] == 0x02 {
        return Some(Ipv4Addr::new(octets[2], octets[3], octets[4], octets[5]));
    }
    None
}

pub fn source_json(source: &NetboxSource) -> Value {
    json!({
        "validate_certs": source.validate_certs,
        "group_by": source.group_by,
        "group_names_raw": source.group_names_raw,
        "load_config_context": source.load_config_context,
        "max_hosts": source.max_hosts,
        "query": source.query,
        "virtual_machines": source.virtual_machines,
    })
}

pub fn source_json_with_findings(
    source: &NetboxSource,
    collisions: &[String],
    warnings: &[String],
) -> Value {
    let mut value = source_json(source);
    if let Some(object) = value.as_object_mut() {
        object.insert("collisions".into(), json!(collisions));
        object.insert("warnings".into(), json!(warnings));
    }
    value
}

pub fn loads_config_context(source_json: &str) -> bool {
    serde_json::from_str::<Value>(source_json)
        .ok()
        .and_then(|value| value.get("load_config_context").and_then(Value::as_bool))
        == Some(true)
}

pub fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() < 300
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

pub fn parse_plugin(text: &str) -> Option<NetboxSource> {
    let plugin = scalar(text, "plugin")?;
    if plugin != "netbox.netbox.nb_inventory" && plugin != "netbox" {
        return None;
    }
    let api_endpoint = scalar(text, "api_endpoint").unwrap_or_default();
    Some(NetboxSource {
        api_endpoint: api_endpoint.trim_end_matches('/').to_string(),
        validate_certs: flag(text, "validate_certs").unwrap_or(true),
        group_by: list_items(text, "group_by"),
        group_names_raw: flag(text, "group_names_raw").unwrap_or(false),
        load_config_context: flag(text, "load_config_context").unwrap_or(false),
        max_hosts: scalar(text, "max_hosts")
            .and_then(|raw| raw.parse().ok())
            .unwrap_or(DEFAULT_MAX_HOSTS),
        query: query_items(text, "query_filters"),
        virtual_machines: flag(text, "virtual_machines").unwrap_or(true),
    })
}

pub fn parse_filters(lines: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut query = Vec::new();
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .or_else(|| line.split_once(':'))
            .ok_or_else(|| {
                crate::error::message("filter_line_needs_key_value", &[("line", line)])
            })?;
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if key.is_empty() || value.is_empty() || key.contains(' ') {
            return Err(crate::error::message(
                "filter_line_is_invalid",
                &[("line", line)],
            ));
        }
        query.push((key.to_string(), value.to_string()));
    }
    Ok(query)
}

pub async fn fetch(
    source: &NetboxSource,
    token: &str,
    proxy: &crate::features::operations::ProxySettings,
) -> Result<NetboxResult, String> {
    validate_source(source, token).await?;
    let client = client(source, proxy).await?;
    let hosts = collect_hosts(source, token, &client).await?;
    Ok(netbox_result(source, hosts))
}

async fn validate_source(source: &NetboxSource, token: &str) -> Result<(), String> {
    check_request_endpoint(&source.api_endpoint).await?;
    if !valid_token(token) {
        return Err("the_netbox_token_is_invalid".into());
    }
    if source.max_hosts == 0 || source.max_hosts > MAX_HOSTS_LIMIT {
        let max = MAX_HOSTS_LIMIT.to_string();
        return Err(crate::error::message(
            "netbox_host_limit_is_out_of_range",
            &[("max", &max)],
        ));
    }
    for key in &source.group_by {
        if !known_group(key) {
            return Err(crate::error::message(
                "grouping_key_is_not_supported_allowed_values_are",
                &[("key", key)],
            ));
        }
    }
    Ok(())
}

async fn collect_hosts(
    source: &NetboxSource,
    token: &str,
    client: &reqwest::Client,
) -> Result<Vec<NbHost>, String> {
    let mut hosts = Vec::new();
    let devices = PageQuery {
        client,
        endpoint: &source.api_endpoint,
        token,
        path: "/api/dcim/devices/",
        query: &source.query,
        is_virtual: false,
        group_by: &source.group_by,
        group_names_raw: source.group_names_raw,
        load_config_context: source.load_config_context,
        max_hosts: source.max_hosts,
    };
    collect(&devices, &mut hosts).await?;
    if source.virtual_machines {
        let machines = PageQuery {
            path: "/api/virtualization/virtual-machines/",
            is_virtual: true,
            ..devices
        };
        collect(&machines, &mut hosts).await?;
    }
    Ok(hosts)
}

fn netbox_result(source: &NetboxSource, hosts: Vec<NbHost>) -> NetboxResult {
    let (hosts, warnings) = dedupe_hosts(&hosts);
    let collisions = collisions(&hosts);
    let mut dropped_vars: Vec<String> = hosts
        .iter()
        .flat_map(|host| host.dropped_vars.iter().cloned())
        .collect();
    dropped_vars.sort();
    dropped_vars.dedup();
    let body = if source.load_config_context {
        render_yaml(&hosts)
    } else {
        render_ini(&hosts)
    };
    NetboxResult {
        body,
        vars_json: "[]".to_string(),
        collisions,
        warnings,
        dropped_vars,
    }
}

#[cfg(test)]
pub async fn fetch_ini(
    source: &NetboxSource,
    token: &str,
    proxy: &crate::features::operations::ProxySettings,
) -> Result<String, String> {
    Ok(fetch(source, token, proxy).await?.body)
}

pub fn preview(body: &str) -> NetboxPreview {
    let data = parse_inventory(body);
    let mut groups = BTreeMap::new();
    for host in &data.hosts {
        for group in &host.groups {
            if group != "all" && group != "ungrouped" {
                *groups.entry(group.clone()).or_insert(0usize) += 1;
            }
        }
    }
    let sample_host = data
        .hosts
        .first()
        .map(|host| (host.name.clone(), host.vars.clone()));
    NetboxPreview {
        host_count: data.hosts.len(),
        groups: groups.into_iter().collect(),
        sample_host,
    }
}

pub async fn test_connection(
    source: &NetboxSource,
    token: &str,
    proxy: &crate::features::operations::ProxySettings,
) -> Result<String, String> {
    check_request_endpoint(&source.api_endpoint).await?;
    if !valid_token(token) {
        return Err("the_netbox_token_is_invalid".into());
    }
    crate::tls::warn_netbox(&source.api_endpoint, !source.validate_certs);
    let client = client(source, proxy).await?;
    let url = format!("{}/api/status/", source.api_endpoint.trim_end_matches('/'));
    let body = get_json(&client, &url, token).await?;
    Ok(body
        .get("netbox-version")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

async fn client(
    source: &NetboxSource,
    proxy: &crate::features::operations::ProxySettings,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none());
    // Pin a DNS name to the addresses that passed the policy, so a second
    // lookup cannot swap in a loopback or link-local target between the check
    // and the request. A proxy still makes its own connection.
    if let Some((host, port)) = pinned_host(&source.api_endpoint) {
        // With a proxy the proxy resolves the name itself, so only a lookup
        // that succeeds is useful here. Without a proxy, fail closed: a name
        // that does not resolve cannot have passed the policy safely.
        let proxied = proxy.is_set() && proxy.no_proxy.is_empty();
        let lookup = tokio::time::timeout(
            ENDPOINT_LOOKUP_TIMEOUT,
            tokio::net::lookup_host((host.as_str(), port)),
        )
        .await;
        let addresses: Vec<SocketAddr> = match lookup {
            Ok(Ok(addresses)) => addresses.collect(),
            Ok(Err(_)) | Err(_) if proxied => Vec::new(),
            Ok(Err(_)) => {
                return Err(not_reachable(&source.api_endpoint));
            }
            Err(_) => {
                return Err(not_reachable(&source.api_endpoint));
            }
        };
        if addresses.is_empty() && !proxied {
            return Err(not_reachable(&source.api_endpoint));
        }
        if addresses.iter().any(|address| blocked_ip(address.ip())) {
            return Err("netbox_endpoint_is_blocked".into());
        }
        if !addresses.is_empty() {
            builder = builder.resolve_to_addrs(&host, &addresses);
        }
    }
    if source.validate_certs {
        match crate::tls::reqwest_roots() {
            Ok(certs) => {
                for cert in certs {
                    builder = builder.add_root_certificate(cert);
                }
            }
            Err(error) => {
                tracing::warn!(endpoint = %source.api_endpoint, %error, "NetBox TLS setup failed");
                return Err(error);
            }
        }
    } else {
        builder = builder.danger_accept_invalid_certs(true);
    }
    proxy
        .apply_reqwest(builder)?
        .build()
        .map_err(|err| err.to_string())
}

fn known_group(key: &str) -> bool {
    matches!(
        key,
        "sites"
            | "site"
            | "location"
            | "tenants"
            | "tenant"
            | "tags"
            | "tag"
            | "device_roles"
            | "role"
            | "platforms"
            | "platform"
            | "manufacturers"
            | "manufacturer"
            | "device_types"
            | "device_type"
            | "status"
            | "cluster"
            | "region"
            | "site_group"
            | "is_virtual"
    )
}

struct PageQuery<'a> {
    client: &'a reqwest::Client,
    endpoint: &'a str,
    token: &'a str,
    path: &'a str,
    query: &'a [(String, String)],
    is_virtual: bool,
    group_by: &'a [String],
    group_names_raw: bool,
    load_config_context: bool,
    max_hosts: usize,
}

async fn collect(page: &PageQuery<'_>, hosts: &mut Vec<NbHost>) -> Result<(), String> {
    let mut url = Some(page_url(page.endpoint, page.path, page.query));
    let mut seen = std::collections::BTreeSet::new();
    let mut pages = 0usize;
    let max_pages = page.max_hosts.div_ceil(PAGE_SIZE).max(1);
    while let Some(current) = url.take() {
        pages += 1;
        if pages > max_pages {
            return Err(limit_error(page.max_hosts));
        }
        if !seen.insert(current.clone()) {
            break;
        }
        let body = get_json(page.client, &current, page.token).await?;
        let results = body
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| "the_netbox_response_has_no_results".to_string())?;
        for item in results {
            if hosts.len() >= page.max_hosts {
                return Err(limit_error(page.max_hosts));
            }
            if let Some(host) = host_from_json(
                item,
                page.is_virtual,
                page.group_by,
                page.group_names_raw,
                page.load_config_context,
            ) {
                hosts.push(host);
            }
        }
        if results.len() < PAGE_SIZE {
            break;
        }
        url = match body.get("next") {
            Some(Value::String(next)) if !next.is_empty() => {
                if origin(page.endpoint) != origin(next) {
                    return Err("the_netbox_response_points_at_another_host".into());
                }
                Some(next.clone())
            }
            _ => None,
        };
    }
    Ok(())
}

fn limit_error(limit: usize) -> String {
    crate::error::message(
        "the_netbox_host_limit_of_was_reached_raise_max_hosts",
        &[("limit", &limit.to_string())],
    )
}

fn host_from_json(
    value: &Value,
    is_virtual: bool,
    group_by: &[String],
    group_names_raw: bool,
    load_config_context: bool,
) -> Option<NbHost> {
    let name = sanitize(value.get("name")?.as_str()?);
    if name.is_empty() {
        return None;
    }
    let mut groups = Vec::new();
    let mut group_keys = Vec::new();
    for key in group_by {
        for group in group_names(key, value, is_virtual, group_names_raw) {
            if !groups.contains(&group) {
                groups.push(group.clone());
            }
            group_keys.push((group, key.clone()));
        }
    }
    let mut dropped_vars = Vec::new();
    let vars = if load_config_context {
        value
            .get("config_context")
            .and_then(Value::as_object)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|(key, value)| {
                        if config_context_key_allowed(key) {
                            Some((key.clone(), value.clone()))
                        } else {
                            dropped_vars.push(key.clone());
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    Some(NbHost {
        name,
        ansible_host: primary_ip(value),
        netbox_id: value.get("id").and_then(Value::as_i64),
        is_virtual,
        groups,
        group_keys,
        vars,
        dropped_vars,
    })
}

fn config_context_key_allowed(key: &str) -> bool {
    !key.to_ascii_lowercase().starts_with("ansible_")
}

fn group_names(key: &str, value: &Value, is_virtual: bool, raw: bool) -> Vec<String> {
    let slugs = match key {
        "sites" | "site" => slugs_of(value.get("site")),
        "location" => slugs_of(value.get("location")),
        "tenants" | "tenant" => slugs_of(value.get("tenant")),
        "tags" | "tag" => slugs_of(value.get("tags")),
        "device_roles" | "role" => slugs_of(value.get("role").or_else(|| value.get("device_role"))),
        "platforms" | "platform" => slugs_of(value.get("platform")),
        "manufacturers" | "manufacturer" => slugs_of(
            value
                .get("device_type")
                .and_then(|item| item.get("manufacturer"))
                .or_else(|| value.get("manufacturer")),
        ),
        "device_types" | "device_type" => slugs_of(value.get("device_type")),
        "status" => status_slug(value.get("status")),
        "cluster" => slugs_of(value.get("cluster")),
        "region" => slugs_of(
            value
                .get("site")
                .and_then(|item| item.get("region"))
                .or_else(|| value.get("region")),
        ),
        "site_group" => slugs_of(
            value
                .get("site")
                .and_then(|item| item.get("group"))
                .or_else(|| value.get("group")),
        ),
        "is_virtual" => vec![if is_virtual { "true" } else { "false" }.to_string()],
        _ => Vec::new(),
    };
    slugs
        .into_iter()
        .filter_map(|slug| {
            let slug = sanitize_group(&slug);
            if slug.is_empty() {
                None
            } else if raw {
                Some(slug)
            } else {
                Some(format!("{key}_{slug}"))
            }
        })
        .collect()
}

fn collisions(hosts: &[NbHost]) -> Vec<String> {
    let mut keys: BTreeMap<&str, std::collections::BTreeSet<&str>> = BTreeMap::new();
    for host in hosts {
        for (group, key) in &host.group_keys {
            keys.entry(group).or_default().insert(key);
        }
    }
    keys.into_iter()
        .filter(|(_, sources)| sources.len() > 1)
        .map(|(group, sources)| {
            format!(
                "{group} ({})",
                sources.into_iter().collect::<Vec<_>>().join(", ")
            )
        })
        .collect()
}

fn slugs_of(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items.iter().filter_map(slug_of).collect(),
        Some(other) => slug_of(other).into_iter().collect(),
        None => Vec::new(),
    }
}

fn slug_of(value: &Value) -> Option<String> {
    value
        .get("slug")
        .and_then(Value::as_str)
        .or_else(|| value.get("name").and_then(Value::as_str))
        .map(str::to_string)
}

fn status_slug(value: Option<&Value>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    if let Some(text) = value.as_str() {
        return vec![text.to_string()];
    }
    value
        .get("value")
        .and_then(Value::as_str)
        .map(|item| vec![item.to_string()])
        .unwrap_or_default()
}

fn primary_ip(value: &Value) -> Option<String> {
    // NetBox always sends `primary_ip4`. JSON null means there is no IPv4
    // primary, so a missing or empty address must not stop the search.
    // A present value that is not an IP address stops the search.
    let device = value.get("name").and_then(Value::as_str).unwrap_or("");
    for key in ["primary_ip4", "primary_ip", "primary_ip6"] {
        match address_host(value.get(key)) {
            HostAddress::Missing => continue,
            HostAddress::Invalid => {
                tracing::warn!(
                    device,
                    "NetBox address is not an IP address, so ansible_host was left unset"
                );
                return None;
            }
            HostAddress::Ip(address) => return Some(address),
        }
    }
    None
}

enum HostAddress {
    Missing,
    Invalid,
    Ip(String),
}

fn address_host(value: Option<&Value>) -> HostAddress {
    let Some(address) = value
        .and_then(|item| item.get("address"))
        .and_then(Value::as_str)
    else {
        return HostAddress::Missing;
    };
    let host = address.split_once('/').map_or(address, |(host, _)| host);
    let host = host.trim();
    if host.is_empty() {
        return HostAddress::Missing;
    }
    match host.parse::<IpAddr>() {
        Ok(address) => HostAddress::Ip(address.to_string()),
        Err(_) => HostAddress::Invalid,
    }
}

fn netbox_type(is_virtual: bool) -> &'static str {
    if is_virtual {
        "virtual_machine"
    } else {
        "device"
    }
}

fn host_rank(host: &NbHost) -> (bool, i64) {
    (host.is_virtual, host.netbox_id.unwrap_or(i64::MAX))
}

fn netbox_ref(host: &NbHost) -> String {
    let kind = netbox_type(host.is_virtual);
    match host.netbox_id {
        Some(id) => format!("{kind} netbox_id {id}"),
        None => format!("{kind} without netbox_id"),
    }
}

fn duplicate_warning(kept: &NbHost, dropped: &NbHost) -> String {
    format!(
        "{} ({} kept, {} dropped)",
        kept.name,
        netbox_ref(kept),
        netbox_ref(dropped)
    )
}

fn into_kept(mut kept: NbHost, dropped: NbHost) -> (NbHost, String) {
    let warning = duplicate_warning(&kept, &dropped);
    for group in dropped.groups {
        if !kept.groups.contains(&group) {
            kept.groups.push(group);
        }
    }
    for pair in dropped.group_keys {
        if !kept.group_keys.contains(&pair) {
            kept.group_keys.push(pair);
        }
    }
    for (key, value) in dropped.vars {
        kept.vars.entry(key).or_insert(value);
    }
    for key in dropped.dropped_vars {
        if !kept.dropped_vars.contains(&key) {
            kept.dropped_vars.push(key);
        }
    }
    if kept.ansible_host.is_none() {
        kept.ansible_host = dropped.ansible_host;
    }
    (kept, warning)
}

fn dedupe_hosts(hosts: &[NbHost]) -> (Vec<NbHost>, Vec<String>) {
    let mut order = Vec::new();
    let mut by_name: BTreeMap<String, Vec<NbHost>> = BTreeMap::new();
    for host in hosts {
        if !by_name.contains_key(&host.name) {
            order.push(host.name.clone());
        }
        by_name
            .entry(host.name.clone())
            .or_default()
            .push(host.clone());
    }
    let mut out = Vec::with_capacity(order.len());
    let mut warnings = Vec::new();
    for name in order {
        let Some(mut group) = by_name.remove(&name) else {
            continue;
        };
        group.sort_by_key(host_rank);
        let mut iter = group.into_iter();
        let Some(mut kept) = iter.next() else {
            continue;
        };
        for dropped in iter {
            let (next, warning) = into_kept(kept, dropped);
            kept = next;
            warnings.push(warning);
        }
        out.push(kept);
    }
    warnings.sort();
    (out, warnings)
}

fn render_ini(hosts: &[NbHost]) -> String {
    let (hosts, _) = dedupe_hosts(hosts);
    render_ini_unique(&hosts)
}

fn push_group_host<'a>(
    grouped: &mut BTreeMap<&'a str, Vec<&'a str>>,
    group: &'a str,
    name: &'a str,
) {
    let names = grouped.entry(group).or_default();
    if !names.contains(&name) {
        names.push(name);
    }
}

fn render_ini_unique(hosts: &[NbHost]) -> String {
    let mut out = String::from("[all]\n");
    for host in hosts {
        out.push_str(&host.name);
        if let Some(address) = &host.ansible_host {
            out.push_str(" ansible_host=");
            out.push_str(address);
        }
        if let Some(id) = host.netbox_id {
            out.push_str(&format!(
                " netbox_id={id} netbox_type={}",
                netbox_type(host.is_virtual)
            ));
        }
        out.push('\n');
    }
    let mut grouped: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for host in hosts {
        for group in &host.groups {
            push_group_host(&mut grouped, group, &host.name);
        }
    }
    for (group, names) in grouped {
        out.push('\n');
        out.push('[');
        out.push_str(group);
        out.push_str("]\n");
        for name in names {
            out.push_str(name);
            out.push('\n');
        }
    }
    out
}

fn render_yaml(hosts: &[NbHost]) -> String {
    let (hosts, _) = dedupe_hosts(hosts);
    render_yaml_unique(&hosts)
}

fn render_yaml_unique(hosts: &[NbHost]) -> String {
    let mut out = String::from("all:\n  hosts:\n");
    for host in hosts {
        out.push_str("    ");
        out.push_str(&yaml_key(&host.name));
        out.push_str(":\n");
        let mut vars = host.vars.clone();
        if let Some(address) = &host.ansible_host {
            vars.insert("ansible_host".into(), Value::String(address.clone()));
        }
        if let Some(id) = host.netbox_id {
            vars.insert("netbox_id".into(), Value::Number(id.into()));
            vars.insert(
                "netbox_type".into(),
                Value::String(netbox_type(host.is_virtual).into()),
            );
        }
        write_yaml_vars(&mut out, 6, &vars, &host.vars, false);
    }
    let mut grouped: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for host in hosts {
        for group in &host.groups {
            push_group_host(&mut grouped, group, &host.name);
        }
    }
    if !grouped.is_empty() {
        out.push_str("  children:\n");
        for (group, names) in grouped {
            out.push_str("    ");
            out.push_str(&yaml_key(group));
            out.push_str(":\n      hosts:\n");
            for name in names {
                out.push_str("        ");
                out.push_str(&yaml_key(name));
                out.push_str(":\n");
            }
        }
    }
    out
}

struct YamlVarEntry<'a> {
    key: &'a str,
    value: &'a Value,
    indent: usize,
    nested: bool,
}

fn write_yaml_vars(
    out: &mut String,
    indent: usize,
    vars: &BTreeMap<String, Value>,
    config: &BTreeMap<String, Value>,
    nested: bool,
) {
    let mut pending: Vec<YamlVarEntry<'_>> = vars
        .iter()
        .rev()
        .map(|(key, value)| YamlVarEntry {
            key,
            value,
            indent,
            nested,
        })
        .collect();
    while let Some(entry) = pending.pop() {
        out.push_str(&" ".repeat(entry.indent));
        out.push_str(&yaml_key(entry.key));
        match entry.value {
            Value::Object(items) if !items.is_empty() => {
                out.push_str(":\n");
                for (key, value) in items.iter().rev() {
                    pending.push(YamlVarEntry {
                        key,
                        value,
                        indent: entry.indent + 2,
                        nested: true,
                    });
                }
            }
            value => {
                out.push_str(": ");
                let unsafe_tag = entry.nested
                    || config.get(entry.key).is_some_and(|value| {
                        matches!(value, Value::String(_) | Value::Array(_) | Value::Object(_))
                    });
                out.push_str(&yaml_value(value, unsafe_tag));
                out.push('\n');
            }
        }
    }
}

fn yaml_key(value: &str) -> String {
    if plain_yaml(value) {
        value.to_string()
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| format!("{value:?}"))
    }
}

fn yaml_value(value: &Value, unsafe_tag: bool) -> String {
    match value {
        Value::String(text) if unsafe_tag => format!("!unsafe {}", yaml_key(text)),
        Value::String(text) => yaml_key(text),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => "null".into(),
        Value::Array(_) | Value::Object(_) => {
            let text = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
            let quoted = yaml_key(&text);
            if unsafe_tag {
                format!("!unsafe {quoted}")
            } else {
                quoted
            }
        }
    }
}

fn plain_yaml(value: &str) -> bool {
    matches!(
        value.chars().next(),
        Some(ch) if ch.is_ascii_alphabetic() || ch == '_'
    ) && !matches!(
        value.to_ascii_lowercase().as_str(),
        "null" | "true" | "false" | "yes" | "no" | "on" | "off" | ".inf" | "-.inf" | ".nan"
    ) && value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '/' | '-'))
}

fn sanitize(value: &str) -> String {
    sanitize_with(value, |ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')
    })
}

// Ansible warns when a group name contains `-` or `.`. Host names keep both.
fn sanitize_group(value: &str) -> String {
    sanitize_with(value, |ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn sanitize_with(value: &str, keep: impl Fn(char) -> bool) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if keep(ch) {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    out.trim_matches('_').to_string()
}

fn page_url(endpoint: &str, path: &str, query: &[(String, String)]) -> String {
    let mut parts = vec!["limit=100".to_string()];
    for (key, value) in query {
        parts.push(format!("{}={}", encode(key), encode(value)));
    }
    format!(
        "{}{}?{}",
        endpoint.trim_end_matches('/'),
        path,
        parts.join("&")
    )
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    if host.is_empty() {
        None
    } else {
        Some(format!("{scheme}://{host}"))
    }
}

fn not_reachable(url: &str) -> String {
    let host = origin(url).unwrap_or_else(|| url.to_string());
    crate::error::message("netbox_is_not_reachable", &[("host", &host)])
}

async fn get_json(client: &reqwest::Client, url: &str, token: &str) -> Result<Value, String> {
    let response = client
        .get(url)
        .header("Authorization", format!("Token {token}"))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| not_reachable(url))?;
    let status = response.status();
    let text = response.text().await.map_err(|err| {
        let detail = err.to_string();
        crate::error::message("netbox.response_unreadable", &[("detail", &detail)])
    })?;
    if !status.is_success() {
        let snippet: String = text.chars().take(240).collect();
        return Err(status_error(status, &snippet));
    }
    serde_json::from_str(&text).map_err(|_| "the_netbox_response_is_not_json".to_string())
}

fn status_error(status: reqwest::StatusCode, snippet: &str) -> String {
    let code = status.as_u16().to_string();
    match status.as_u16() {
        401 | 403 => crate::error::message("netbox.token_rejected", &[("status", &code)]),
        404 => crate::error::message("netbox.address_not_found", &[("status", &code)]),
        _ => crate::error::message(
            "netbox.bad_status",
            &[("status", &code), ("snippet", snippet)],
        ),
    }
}

fn scalar(text: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}:");
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if let Some(value) = line.strip_prefix(&prefix) {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn flag(text: &str, key: &str) -> Option<bool> {
    match scalar(text, key)?.to_ascii_lowercase().as_str() {
        "true" | "yes" | "ja" => Some(true),
        "false" | "no" | "nein" => Some(false),
        _ => None,
    }
}

fn list_lines<'a>(text: &'a str, key: &str) -> impl Iterator<Item = &'a str> + 'a {
    let prefix = format!("{key}:");
    let mut inside = false;
    let mut stopped = false;
    text.lines().filter_map(move |raw| {
        if stopped {
            return None;
        }
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.starts_with(&prefix) {
            inside = true;
            return None;
        }
        if !inside {
            return None;
        }
        if raw.trim_start().len() == raw.len() && line.ends_with(':') {
            stopped = true;
            return None;
        }
        line.strip_prefix("- ").map(str::trim)
    })
}

fn list_items(text: &str, key: &str) -> Vec<String> {
    list_lines(text, key)
        .filter_map(|line| {
            let value = line.trim_matches('"').trim_matches('\'');
            (!value.is_empty() && !value.contains(':')).then(|| value.to_string())
        })
        .collect()
}

fn query_items(text: &str, key: &str) -> Vec<(String, String)> {
    list_lines(text, key)
        .filter_map(|line| {
            let (left, right) = line.split_once(':').or_else(|| line.split_once('='))?;
            let left = left.trim();
            let right = right.trim().trim_matches('"').trim_matches('\'');
            (!left.is_empty() && !right.is_empty()).then(|| (left.to_string(), right.to_string()))
        })
        .collect()
}

const SKIP_DIRS: &[&str] = &[
    ".git",
    "group_vars",
    "host_vars",
    "vars",
    "tasks",
    "handlers",
    "meta",
    "defaults",
    "molecule",
    "files",
    "templates",
    "collections",
    ".terraform",
    "node_modules",
    "target",
];
const MAX_FILES: usize = 4_000;
const MAX_TREE_DEPTH: usize = 128;
const MAX_TREE_ENTRIES: usize = 20_000;
const MAX_READ: u64 = 256 * 1024;

pub fn scan_project(root: &Path) -> Result<ProjectContents, String> {
    if !root.is_dir() {
        let shown = root.display().to_string();
        return Err(crate::error::message(
            "project.path_not_directory",
            &[("path", &shown)],
        ));
    }
    let mut playbooks = Vec::new();
    let mut inventories = Vec::new();
    walk(root, &mut playbooks, &mut inventories)?;
    note_ansible_cfg(root, &mut inventories)?;
    playbooks.sort();
    playbooks.dedup();
    inventories.sort_by(|left, right| left.path.cmp(&right.path));
    inventories.dedup_by(|left, right| left.path == right.path);
    Ok(ProjectContents {
        playbooks,
        inventories,
    })
}

fn walk(
    root: &Path,
    playbooks: &mut Vec<String>,
    inventories: &mut Vec<FoundInventory>,
) -> Result<(), String> {
    let mut seen = 0usize;
    let mut entries = 0usize;
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = pending.pop() {
        if depth > MAX_TREE_DEPTH {
            return Err("the_project_is_too_deep_to_scan".into());
        }
        for entry in fs::read_dir(&dir).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            entries += 1;
            if entries > MAX_TREE_ENTRIES {
                return Err("the_project_has_too_many_entries_to_scan".into());
            }
            let name = entry.file_name();
            let label = name.to_string_lossy();
            if label.starts_with('.') {
                continue;
            }
            let file_type = entry.file_type().map_err(|err| err.to_string())?;
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                if SKIP_DIRS.contains(&label.as_ref()) {
                    continue;
                }
                pending.push((entry.path(), depth + 1));
                continue;
            }
            seen += 1;
            if seen > MAX_FILES {
                return Err("the_project_has_too_many_files_to_scan".into());
            }
            let full = entry.path();
            let Ok(rel) = full.strip_prefix(root) else {
                continue;
            };
            let path = rel
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if path.split('/').any(|part| SKIP_DIRS.contains(&part)) {
                continue;
            }
            let meta = entry.metadata().map_err(|err| err.to_string())?;
            if meta.len() > MAX_READ {
                continue;
            }
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            if looks_like_playbook(&label, &text) {
                playbooks.push(path);
                continue;
            }
            if let Some(found) = classify_inventory(&path, &text) {
                inventories.push(found);
            }
        }
    }
    Ok(())
}

pub fn looks_like_playbook(name: &str, text: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "requirements.yml"
            | "requirements.yaml"
            | "galaxy.yml"
            | "galaxy.yaml"
            | "argument_specs.yml"
            | "argument_specs.yaml"
    ) {
        return false;
    }
    if !lower.ends_with(".yml") && !lower.ends_with(".yaml") {
        return false;
    }
    let mut started = false;
    let mut has_hosts = false;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line == "---" {
            continue;
        }
        if !started {
            if !line.starts_with('-') {
                return false;
            }
            started = true;
        }
        let head = line.trim_start_matches('-').trim_start();
        if head.starts_with("hosts:") {
            has_hosts = true;
        }
    }
    started && has_hosts
}

pub fn classify_inventory(path: &str, text: &str) -> Option<FoundInventory> {
    if looks_like_playbook(file_name(path), text) {
        return None;
    }
    if let Some(plugin) = plugin_name(text) {
        let netbox = parse_plugin(text);
        return Some(FoundInventory {
            path: path.to_string(),
            format: "plugin".into(),
            plugin: Some(plugin),
            api_endpoint: netbox.as_ref().map(|item| item.api_endpoint.clone()),
            group_by: netbox
                .as_ref()
                .map(|item| item.group_by.clone())
                .unwrap_or_default(),
            query_filters: netbox
                .as_ref()
                .map(|item| {
                    item.query
                        .iter()
                        .map(|(key, value)| format!("{key}={value}"))
                        .collect()
                })
                .unwrap_or_default(),
            validate_certs: netbox.as_ref().map(|item| item.validate_certs),
            virtual_machines: netbox.as_ref().map(|item| item.virtual_machines),
        });
    }
    if inventory_path(path) {
        let format = if path.ends_with(".ini")
            || text.lines().any(|line| line.trim_start().starts_with('['))
        {
            "ini"
        } else {
            "yaml"
        };
        return Some(FoundInventory {
            path: path.to_string(),
            format: format.into(),
            plugin: None,
            api_endpoint: None,
            group_by: Vec::new(),
            query_filters: Vec::new(),
            validate_certs: None,
            virtual_machines: None,
        });
    }
    None
}

fn inventory_path(path: &str) -> bool {
    let name = file_name(path);
    if matches!(
        name,
        "hosts"
            | "hosts.ini"
            | "hosts.yml"
            | "hosts.yaml"
            | "inventory"
            | "inventory.ini"
            | "inventory.yml"
            | "inventory.yaml"
    ) {
        return true;
    }
    let parent = path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let dir = parent.rsplit('/').next().unwrap_or(parent);
    (dir == "inventory" || dir == "inventories")
        && (name.ends_with(".ini")
            || name.ends_with(".yml")
            || name.ends_with(".yaml")
            || name.ends_with(".cfg"))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn plugin_name(text: &str) -> Option<String> {
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if let Some(value) = line.strip_prefix("plugin:") {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn note_ansible_cfg(root: &Path, inventories: &mut Vec<FoundInventory>) -> Result<(), String> {
    let path = root.join("ansible.cfg");
    if !path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    let mut in_defaults = false;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_defaults = line.eq_ignore_ascii_case("[defaults]");
            continue;
        }
        if !in_defaults {
            continue;
        }
        let Some(value) = line.strip_prefix("inventory") else {
            continue;
        };
        let Some(value) = value.trim().strip_prefix('=') else {
            continue;
        };
        for part in value.split(',') {
            let rel = part.trim().trim_matches('"');
            if rel.is_empty() || rel.starts_with('/') || rel.split('/').any(|item| item == "..") {
                continue;
            }
            let full = root.join(rel);
            if !full.is_file() || inventories.iter().any(|item| item.path == rel) {
                continue;
            }
            let body = fs::read_to_string(&full).unwrap_or_default();
            if let Some(found) = classify_inventory(rel, &body) {
                inventories.push(found);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "prop.rs"]
mod prop;
