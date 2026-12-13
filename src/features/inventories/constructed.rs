use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "test-helpers")]
use std::sync::atomic::{AtomicUsize, Ordering};

use yaml_serde::value::{Tag, TaggedValue};
use yaml_serde::{Mapping, Value};

use crate::error::{ApiError, AppResult};

use super::model::{
    EffectiveVar, InventoryData, InventoryGroup, InventoryHost, MAX_STATIC_GROUPS, MAX_STATIC_HOSTS,
};
use super::service::GroupIndex;

/// At most this many input inventories may feed one constructed inventory.
pub const MAX_CONSTRUCTED_INPUTS: usize = 8;
/// At most this many bytes of YAML are accepted for one constructed inventory.
pub const MAX_CONSTRUCTED_BYTES: usize = 64 * 1024;

const MAX_ENTRIES: usize = 512;
const MAX_KEYED_GROUPS: usize = 64;
const MAX_EXPRESSION_CHARS: usize = 512;
const MAX_LIMIT_CHARS: usize = 1024;
const MAX_EVALUATIONS: usize = 1_000_000;
const PLUGIN: &str = "ansible.builtin.constructed";

#[cfg(feature = "test-helpers")]
static EVALUATIONS: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "test-helpers")]
pub(crate) fn evaluation_calls() -> usize {
    EVALUATIONS.load(Ordering::Relaxed)
}

#[cfg(feature = "test-helpers")]
pub(crate) fn reset_evaluation_calls() {
    EVALUATIONS.store(0, Ordering::Relaxed);
}

#[cfg(feature = "test-helpers")]
fn note_evaluation() {
    EVALUATIONS.fetch_add(1, Ordering::Relaxed);
}

#[cfg(not(feature = "test-helpers"))]
fn note_evaluation() {}

#[derive(Clone, Debug, Default)]
pub struct ConstructedConfig {
    pub strict: bool,
    pub source_vars: BTreeMap<String, String>,
    pub limit: String,
    pub compose: BTreeMap<String, String>,
    pub groups: BTreeMap<String, String>,
    pub keyed_groups: Vec<KeyedGroup>,
}

#[derive(Clone, Debug, Default)]
pub struct KeyedGroup {
    pub key: String,
    pub prefix: String,
    pub separator: String,
    pub parent_group: String,
    pub default_value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PreviewWarning {
    pub key: &'static str,
    pub name: String,
    pub field: &'static str,
}

pub fn parse_config(raw: &str) -> AppResult<ConstructedConfig> {
    if raw.len() > MAX_CONSTRUCTED_BYTES {
        return Err(ApiError::bad_vars(
            "constructed_inventory_body_is_too_large",
            [("max_bytes", MAX_CONSTRUCTED_BYTES.to_string())],
        ));
    }
    let value: Value = yaml_serde::from_str(raw).map_err(|error| {
        let line = error
            .location()
            .map(|location| location.line())
            .unwrap_or(1);
        ApiError::bad_vars(
            "constructed_inventory_yaml_is_invalid",
            [("line", line.to_string())],
        )
    })?;
    let mapping = value.as_mapping().ok_or_else(|| {
        ApiError::bad_vars(
            "constructed_inventory_yaml_is_not_a_mapping",
            [("field", "body")],
        )
    })?;
    let mut config = ConstructedConfig::default();
    let mut seen_plugin = false;
    for (key, item) in mapping {
        apply_key(&mut config, &mut seen_plugin, key, item)?;
    }
    if !seen_plugin {
        return Err(field_error(
            "plugin",
            "constructed_inventory_plugin_is_required",
        ));
    }
    config.validate()?;
    Ok(config)
}

fn apply_key(
    config: &mut ConstructedConfig,
    seen_plugin: &mut bool,
    key: &Value,
    item: &Value,
) -> AppResult<()> {
    let key = key_text(key)?;
    match key.as_str() {
        "plugin" => {
            *seen_plugin = true;
            if item.as_str() != Some(PLUGIN) {
                return Err(field_error(
                    "plugin",
                    "constructed_inventory_plugin_is_unknown",
                ));
            }
        }
        "strict" => {
            config.strict = item.as_bool().ok_or_else(|| {
                field_error("strict", "constructed_inventory_strict_is_not_a_boolean")
            })?;
        }
        "source_vars" => config.source_vars = string_map(item, "source_vars")?,
        "limit" => config.limit = scalar_text(item),
        "compose" => config.compose = string_map(item, "compose")?,
        "groups" => config.groups = string_map(item, "groups")?,
        "keyed_groups" => config.keyed_groups = keyed_groups(item)?,
        _ => {
            return Err(ApiError::bad_vars(
                "constructed_inventory_key_is_unknown",
                [("key", key), ("field", "body".to_string())],
            ));
        }
    }
    Ok(())
}

fn field_error(field: &str, key: &str) -> ApiError {
    ApiError::bad_vars(key, [("field", field)])
}

fn key_text(value: &Value) -> AppResult<String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        _ => Err(ApiError::bad_vars(
            "constructed_inventory_key_is_unknown",
            [("key", ""), ("field", "body")],
        )),
    }
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => yaml_serde::to_string(other)
            .map(|text| text.trim().to_string())
            .unwrap_or_default(),
    }
}

fn string_map(value: &Value, field: &str) -> AppResult<BTreeMap<String, String>> {
    let Some(mapping) = value.as_mapping() else {
        return Err(field_error(
            field,
            "constructed_inventory_mapping_is_required",
        ));
    };
    if mapping.len() > MAX_ENTRIES {
        return Err(ApiError::bad_vars(
            "constructed_inventory_has_too_many_entries",
            [
                ("field", field.to_string()),
                ("max", MAX_ENTRIES.to_string()),
            ],
        ));
    }
    let mut out = BTreeMap::new();
    for (key, item) in mapping {
        out.insert(key_text(key)?, scalar_text(item));
    }
    Ok(out)
}

fn keyed_groups(value: &Value) -> AppResult<Vec<KeyedGroup>> {
    let Some(items) = value.as_sequence() else {
        return Err(field_error(
            "keyed_groups",
            "constructed_inventory_keyed_groups_is_not_a_list",
        ));
    };
    if items.len() > MAX_KEYED_GROUPS {
        return Err(ApiError::bad_vars(
            "constructed_inventory_has_too_many_keyed_groups",
            [("max", MAX_KEYED_GROUPS.to_string())],
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(keyed_group(item)?);
    }
    Ok(out)
}

fn keyed_group(value: &Value) -> AppResult<KeyedGroup> {
    let Some(mapping) = value.as_mapping() else {
        return Err(field_error(
            "keyed_groups",
            "constructed_inventory_keyed_groups_is_not_a_list",
        ));
    };
    let mut group = KeyedGroup {
        separator: "_".into(),
        ..KeyedGroup::default()
    };
    for (key, item) in mapping {
        match key_text(key)?.as_str() {
            "key" => group.key = scalar_text(item),
            "prefix" => group.prefix = scalar_text(item),
            "separator" => group.separator = scalar_text(item),
            "parent_group" => group.parent_group = scalar_text(item),
            "default_value" => group.default_value = scalar_text(item),
            other => {
                return Err(ApiError::bad_vars(
                    "constructed_inventory_key_is_unknown",
                    [
                        ("key", other.to_string()),
                        ("field", "keyed_groups".to_string()),
                    ],
                ));
            }
        }
    }
    if group.key.trim().is_empty() {
        return Err(field_error(
            "keyed_groups",
            "constructed_inventory_keyed_group_needs_a_key",
        ));
    }
    Ok(group)
}

impl ConstructedConfig {
    fn validate(&self) -> AppResult<()> {
        if self.limit.chars().count() > MAX_LIMIT_CHARS {
            return Err(field_error(
                "limit",
                "constructed_inventory_limit_is_too_long",
            ));
        }
        for expression in self.compose.values() {
            validate_expression(expression)?;
        }
        for expression in self.groups.values() {
            validate_expression(expression)?;
        }
        for group in &self.keyed_groups {
            validate_expression(&group.key)?;
            if !group.prefix.trim().is_empty() {
                validate_expression(&group.prefix)?;
            }
        }
        Ok(())
    }
}

fn validate_expression(text: &str) -> AppResult<()> {
    for expression in template_parts(text) {
        let tokens =
            tokenize(expression).map_err(|reason| expression_error(expression, &reason))?;
        to_rpn(&tokens).map_err(|reason| expression_error(expression, &reason))?;
    }
    Ok(())
}

fn expression_error(expression: &str, reason: &str) -> ApiError {
    ApiError::bad_vars(
        "constructed_inventory_expression_is_invalid",
        [
            ("expression", expression.to_string()),
            ("reason", reason.to_string()),
        ],
    )
}

pub(crate) struct ConstructedPreview {
    pub(crate) data: InventoryData,
    pub(crate) warnings: Vec<PreviewWarning>,
    pub(crate) variables: Vec<String>,
    pub(crate) sample: Option<PreviewSample>,
}

pub(crate) struct PreviewSample {
    pub(crate) name: String,
    pub(crate) vars: Vec<EffectiveVar>,
}

pub fn apply(data: InventoryData, config: &ConstructedConfig) -> AppResult<InventoryData> {
    let evaluation = Evaluation::build(&data);
    apply_evaluated(data, config, evaluation)
}

fn apply_evaluated(
    mut data: InventoryData,
    config: &ConstructedConfig,
    mut evaluation: Evaluation,
) -> AppResult<InventoryData> {
    if data.hosts.len() > MAX_STATIC_HOSTS {
        return Err(ApiError::bad_vars(
            "inventory_has_too_many_hosts",
            [("max", MAX_STATIC_HOSTS.to_string())],
        ));
    }
    let rules = config
        .compose
        .len()
        .saturating_add(config.groups.len())
        .saturating_add(config.keyed_groups.len());
    if data.hosts.len().saturating_mul(rules) > MAX_EVALUATIONS {
        return Err(field_error(
            "body",
            "constructed_inventory_evaluation_is_too_large",
        ));
    }
    apply_source_vars(&mut data, &config.source_vars);
    evaluation.apply_source_vars(&config.source_vars);
    apply_compose(&mut data, config, &mut evaluation)?;
    apply_groups(&mut data, config, &mut evaluation)?;
    apply_keyed_groups(&mut data, config, &mut evaluation)?;
    filter_limit(&mut data, &config.limit);
    if data.groups.len() > MAX_STATIC_GROUPS {
        return Err(ApiError::bad_vars(
            "inventory_has_too_many_groups",
            [("max", MAX_STATIC_GROUPS.to_string())],
        ));
    }
    Ok(data)
}

pub fn preview(data: InventoryData, config: &ConstructedConfig) -> AppResult<ConstructedPreview> {
    let evaluation = Evaluation::build(&data);
    let variables = evaluation.variable_names();
    let known = known_variables(&variables, config);
    let before_limit_matches = preview_limit_matches(&data, config);
    let after = apply_evaluated(data, config, evaluation)?;
    let warnings = preview_warnings(&after, config, &before_limit_matches, &known);
    let sample = preview_sample(&after);
    Ok(ConstructedPreview {
        data: after,
        warnings,
        variables: variables.into_iter().collect(),
        sample,
    })
}

fn known_variables(variables: &BTreeSet<String>, config: &ConstructedConfig) -> BTreeSet<String> {
    let mut known = variables.clone();
    known.extend(config.source_vars.keys().cloned());
    known.extend(config.compose.keys().cloned());
    for name in [
        "inventory_hostname",
        "inventory_hostname_short",
        "group_names",
    ] {
        known.insert(name.to_string());
    }
    known
}

fn preview_warnings(
    after: &InventoryData,
    config: &ConstructedConfig,
    before_limit_matches: &BTreeMap<String, bool>,
    known: &BTreeSet<String>,
) -> Vec<PreviewWarning> {
    let mut warnings = BTreeSet::new();
    warnings.extend(preview_empty_group_warnings(after, config));
    warnings.extend(preview_limit_warnings(after, config, before_limit_matches));
    warnings.extend(preview_unknown_variable_warnings(known, config));
    warnings.into_iter().collect()
}

fn preview_empty_group_warnings(
    after: &InventoryData,
    config: &ConstructedConfig,
) -> Vec<PreviewWarning> {
    let mut warnings = Vec::new();
    for group in config.groups.keys() {
        let name = sanitize_group_name(group);
        let used = after
            .hosts
            .iter()
            .any(|host| host.groups.iter().any(|item| item == &name));
        if !used {
            warnings.push(PreviewWarning {
                key: "constructed_preview_empty_group",
                name,
                field: "groups",
            });
        }
    }
    warnings
}

fn preview_limit_matches(
    before: &InventoryData,
    config: &ConstructedConfig,
) -> BTreeMap<String, bool> {
    let parents = group_parents(before);
    let mut matches = BTreeMap::new();
    for token in config.limit.split([',', ':']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let pattern = token
            .strip_prefix('!')
            .or_else(|| token.strip_prefix('&'))
            .unwrap_or(token);
        let hit = pattern.is_empty()
            || pattern == "all"
            || limit_token_matches(before, &parents, pattern);
        matches.insert(token.to_string(), hit);
    }
    matches
}

fn preview_limit_warnings(
    after: &InventoryData,
    config: &ConstructedConfig,
    before_matches: &BTreeMap<String, bool>,
) -> Vec<PreviewWarning> {
    let after_parents = group_parents(after);
    let mut warnings = Vec::new();
    for token in config.limit.split([',', ':']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let pattern = token
            .strip_prefix('!')
            .or_else(|| token.strip_prefix('&'))
            .unwrap_or(token);
        if pattern.is_empty() || pattern == "all" {
            continue;
        }
        let found = before_matches.get(token).copied().unwrap_or(false)
            || limit_token_matches(after, &after_parents, pattern);
        if !found {
            warnings.push(PreviewWarning {
                key: "constructed_preview_limit_matches_nothing",
                name: token.to_string(),
                field: "limit",
            });
        }
    }
    warnings
}

fn limit_token_matches(
    data: &InventoryData,
    parents: &BTreeMap<String, Vec<String>>,
    pattern: &str,
) -> bool {
    data.hosts
        .iter()
        .any(|host| pattern_matches(pattern, &host.name, &host.groups, parents))
}

fn preview_sample(data: &InventoryData) -> Option<PreviewSample> {
    let host = data.hosts.first()?;
    let vars = GroupIndex::new(data).effective_vars(data, host);
    Some(PreviewSample {
        name: host.name.clone(),
        vars,
    })
}

fn preview_unknown_variable_warnings(
    known: &BTreeSet<String>,
    config: &ConstructedConfig,
) -> Vec<PreviewWarning> {
    let mut warnings = BTreeSet::new();
    for expression in config.compose.values() {
        insert_unknown_vars(&mut warnings, known, "compose", expression);
    }
    for expression in config.groups.values() {
        insert_unknown_vars(&mut warnings, known, "groups", expression);
    }
    for rule in &config.keyed_groups {
        insert_unknown_vars(&mut warnings, known, "keyed_groups", &rule.key);
        if !rule.prefix.trim().is_empty() {
            insert_unknown_vars(&mut warnings, known, "keyed_groups", &rule.prefix);
        }
    }
    warnings.into_iter().collect()
}

fn insert_unknown_vars(
    warnings: &mut BTreeSet<PreviewWarning>,
    known: &BTreeSet<String>,
    field: &'static str,
    expression: &str,
) {
    for name in expression_variables(expression) {
        if !known.contains(&name) {
            warnings.insert(PreviewWarning {
                key: "constructed_preview_unknown_variable",
                name,
                field,
            });
        }
    }
}

fn apply_source_vars(data: &mut InventoryData, vars: &BTreeMap<String, String>) {
    for host in &mut data.hosts {
        for (name, value) in vars {
            host.vars.insert(name.clone(), value.clone());
        }
    }
}

fn filter_limit(data: &mut InventoryData, limit: &str) {
    if limit.trim().is_empty() {
        return;
    }
    let parents = group_parents(data);
    data.hosts
        .retain(|host| limit_matches(limit, &host.name, &host.groups, &parents));
}

fn group_parents(data: &InventoryData) -> BTreeMap<String, Vec<String>> {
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

fn limit_matches(
    limit: &str,
    host: &str,
    groups: &[String],
    parents: &BTreeMap<String, Vec<String>>,
) -> bool {
    let mut positive = 0usize;
    let mut matched = false;
    let mut included = true;
    for token in limit.split([',', ':']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let (kind, pattern) = match token.chars().next() {
            Some('!') => ('!', token.get(1..).unwrap_or("")),
            Some('&') => ('&', token.get(1..).unwrap_or("")),
            _ => (' ', token),
        };
        let hit = pattern_matches(pattern, host, groups, parents);
        match kind {
            '!' if hit => included = false,
            '!' => {}
            '&' if !hit => included = false,
            '&' => {}
            _ => {
                positive = positive.saturating_add(1);
                matched |= hit;
            }
        }
    }
    included && (positive == 0 || matched)
}

fn pattern_matches(
    pattern: &str,
    host: &str,
    groups: &[String],
    parents: &BTreeMap<String, Vec<String>>,
) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern == "all" {
        return true;
    }
    if glob_match(pattern, host) {
        return true;
    }
    for group in groups {
        let mut pending: Vec<&str> = vec![group];
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if !seen.insert(name) {
                continue;
            }
            if glob_match(pattern, name) {
                return true;
            }
            if let Some(items) = parents.get(name) {
                pending.extend(items.iter().map(String::as_str));
            }
        }
    }
    false
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while t < text.len() {
        match (pattern.get(p), text.get(t)) {
            (Some('*'), _) => {
                star = Some(p);
                mark = t;
                p = p.saturating_add(1);
            }
            (Some('?'), _) => {
                p = p.saturating_add(1);
                t = t.saturating_add(1);
            }
            (Some(left), Some(right)) if left.eq_ignore_ascii_case(right) => {
                p = p.saturating_add(1);
                t = t.saturating_add(1);
            }
            _ => {
                let Some(index) = star else {
                    return false;
                };
                p = index.saturating_add(1);
                mark = mark.saturating_add(1);
                t = mark;
            }
        }
    }
    while pattern.get(p) == Some(&'*') {
        p = p.saturating_add(1);
    }
    p == pattern.len()
}

struct Evaluation {
    index: GroupIndex,
    contexts: BTreeMap<String, BTreeMap<String, String>>,
    unsafe_contexts: BTreeMap<String, BTreeSet<String>>,
    masked_contexts: BTreeMap<String, BTreeSet<String>>,
    groups: BTreeMap<String, BTreeSet<String>>,
    children: BTreeMap<String, BTreeSet<String>>,
    host_positions: BTreeMap<String, usize>,
    group_positions: BTreeMap<String, usize>,
}

impl Evaluation {
    fn build(data: &InventoryData) -> Self {
        let index = GroupIndex::new(data);
        let mut contexts = BTreeMap::new();
        let mut unsafe_contexts = BTreeMap::new();
        let mut masked_contexts = BTreeMap::new();
        let mut groups = BTreeMap::new();
        let mut host_positions = BTreeMap::new();
        for (position, host) in data.hosts.iter().enumerate() {
            host_positions.entry(host.name.clone()).or_insert(position);
            let (vars, unsafe_names, group_names) = host_context(&index, data, host);
            contexts.insert(host.name.clone(), vars);
            unsafe_contexts.insert(host.name.clone(), unsafe_names);
            masked_contexts.insert(host.name.clone(), host.masked.iter().cloned().collect());
            groups.insert(host.name.clone(), group_names);
        }
        let (children, group_positions) = group_entries(data);
        Self {
            index,
            contexts,
            unsafe_contexts,
            masked_contexts,
            groups,
            children,
            host_positions,
            group_positions,
        }
    }

    fn variable_names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for context in self.contexts.values() {
            for name in context.keys() {
                if !matches!(
                    name.as_str(),
                    "inventory_hostname" | "inventory_hostname_short" | "group_names"
                ) {
                    names.insert(name.clone());
                }
            }
        }
        names
    }

    fn apply_source_vars(&mut self, vars: &BTreeMap<String, String>) {
        for context in self.contexts.values_mut() {
            for (name, value) in vars {
                context.insert(name.clone(), value.clone());
            }
        }
    }

    fn ensure_group(&mut self, data: &mut InventoryData, name: &str) {
        if self.group_positions.contains_key(name) {
            return;
        }
        let position = data.groups.len();
        data.groups.push(InventoryGroup {
            name: name.to_string(),
            ..InventoryGroup::default()
        });
        self.group_positions.insert(name.to_string(), position);
    }

    fn add_host_group(&mut self, data: &mut InventoryData, host: &str, group: &str) {
        let Some(names) = self.groups.get_mut(host) else {
            return;
        };
        if !names.insert(group.to_string()) {
            return;
        }
        if let Some(position) = self.host_positions.get(host).copied() {
            if let Some(item) = data.hosts.get_mut(position) {
                item.groups.push(group.to_string());
            }
        }
        self.refresh_host(data, host);
    }

    fn refresh_host(&mut self, data: &InventoryData, host_name: &str) {
        let Some(position) = self.host_positions.get(host_name).copied() else {
            return;
        };
        let Some(host) = data.hosts.get(position) else {
            return;
        };
        let (vars, _, group_names) = host_context(&self.index, data, host);
        self.contexts.insert(host_name.to_string(), vars);
        self.groups.insert(host_name.to_string(), group_names);
    }

    fn add_child(&mut self, data: &mut InventoryData, parent: &str, child: &str) {
        let inserted = self
            .children
            .entry(parent.to_string())
            .or_default()
            .insert(child.to_string());
        if !inserted {
            return;
        }
        if let Some(position) = self.group_positions.get(parent).copied() {
            if let Some(group) = data.groups.get_mut(position) {
                group.children.push(child.to_string());
            }
        }
    }
}

fn host_context(
    index: &GroupIndex,
    data: &InventoryData,
    host: &InventoryHost,
) -> (BTreeMap<String, String>, BTreeSet<String>, BTreeSet<String>) {
    let group_list = index.host_groups(host);
    let group_names: BTreeSet<String> = group_list.iter().cloned().collect();
    let mut vars = index.context_vars(data, host, &group_list);
    vars.insert("inventory_hostname".into(), host.name.clone());
    vars.insert(
        "inventory_hostname_short".into(),
        host.name
            .split('.')
            .next()
            .unwrap_or(&host.name)
            .to_string(),
    );
    vars.insert(
        "group_names".into(),
        group_names.iter().cloned().collect::<Vec<_>>().join(" "),
    );
    let mut unsafe_names = host.unsafe_vars.clone();
    for name in &group_names {
        if let Some(group) = index.group(data, name) {
            unsafe_names.extend(group.unsafe_vars.iter().cloned());
        }
    }
    (vars, unsafe_names, group_names)
}

fn group_entries(
    data: &InventoryData,
) -> (BTreeMap<String, BTreeSet<String>>, BTreeMap<String, usize>) {
    let mut children: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut group_positions = BTreeMap::new();
    for (position, group) in data.groups.iter().enumerate() {
        group_positions
            .entry(group.name.clone())
            .or_insert(position);
        let entry = children.entry(group.name.clone()).or_default();
        for child in &group.children {
            entry.insert(child.clone());
        }
    }
    (children, group_positions)
}

fn apply_compose(
    data: &mut InventoryData,
    config: &ConstructedConfig,
    evaluation: &mut Evaluation,
) -> AppResult<()> {
    for host in &mut data.hosts {
        let Some(context) = evaluation.contexts.get_mut(&host.name) else {
            continue;
        };
        for (name, expression) in &config.compose {
            if let Some(unsafe_context) = evaluation.unsafe_contexts.get_mut(&host.name) {
                if expression_variables(expression)
                    .iter()
                    .any(|item| unsafe_context.contains(item))
                {
                    unsafe_context.insert(name.clone());
                    host.unsafe_vars.insert(name.clone());
                }
            }
            if let Some(masked_context) = evaluation.masked_contexts.get_mut(&host.name) {
                if expression_reads_masked(expression, masked_context) {
                    masked_context.insert(name.clone());
                    push_unique(&mut host.masked, name);
                }
            }
            match evaluate_value(expression, context) {
                Ok(value) => {
                    host.vars.insert(name.clone(), value.clone());
                    context.insert(name.clone(), value);
                }
                Err(_) if !config.strict => {}
                Err(reason) => return Err(expression_error(expression, &reason)),
            }
        }
    }
    Ok(())
}

fn apply_groups(
    data: &mut InventoryData,
    config: &ConstructedConfig,
    evaluation: &mut Evaluation,
) -> AppResult<()> {
    let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (group, expression) in &config.groups {
        let name = sanitize_group_name(group);
        for host in &data.hosts {
            let Some(vars) = evaluation.contexts.get(&host.name) else {
                continue;
            };
            match evaluate_condition(expression, vars) {
                Ok(true) => members
                    .entry(name.clone())
                    .or_default()
                    .push(host.name.clone()),
                Ok(false) => {}
                Err(_) if !config.strict => {}
                Err(reason) => return Err(expression_error(expression, &reason)),
            }
        }
    }
    for (group, hosts) in members {
        evaluation.ensure_group(data, &group);
        for host in hosts {
            evaluation.add_host_group(data, &host, &group);
        }
    }
    Ok(())
}

fn apply_keyed_groups(
    data: &mut InventoryData,
    config: &ConstructedConfig,
    evaluation: &mut Evaluation,
) -> AppResult<()> {
    let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut parents: BTreeMap<String, String> = BTreeMap::new();
    for rule in &config.keyed_groups {
        let masked = data.hosts.iter().any(|host| {
            evaluation
                .masked_contexts
                .get(&host.name)
                .is_some_and(|names| expression_reads_masked(&rule.key, names))
        });
        if masked {
            continue;
        }
        for host in &data.hosts {
            let Some(vars) = evaluation.contexts.get(&host.name) else {
                continue;
            };
            match keyed_value(rule, vars, config.strict) {
                Ok(Some(value)) => {
                    let group = keyed_group_name(rule, &value);
                    members
                        .entry(group.clone())
                        .or_default()
                        .push(host.name.clone());
                    if !rule.parent_group.is_empty() {
                        parents.insert(group, sanitize_group_name(&rule.parent_group));
                    }
                }
                Ok(None) => {}
                Err(reason) => return Err(expression_error(&rule.key, &reason)),
            }
        }
    }
    for (group, hosts) in members {
        evaluation.ensure_group(data, &group);
        for host in hosts {
            evaluation.add_host_group(data, &host, &group);
        }
        if let Some(parent) = parents.get(&group) {
            evaluation.ensure_group(data, parent);
            evaluation.add_child(data, parent, &group);
        }
    }
    Ok(())
}

fn push_unique(items: &mut Vec<String>, value: &str) {
    if !items.iter().any(|item| item == value) {
        items.push(value.to_string());
    }
}

fn expression_variables(expression: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for part in template_parts(expression) {
        let Ok(tokens) = tokenize(part) else {
            continue;
        };
        for token in tokens {
            match token {
                Token::Var(name) => {
                    names.insert(name);
                }
                Token::Postfix(Postfix::Filter(_, Some(Arg::Var(name))))
                | Token::Postfix(Postfix::Method(_, Some(Arg::Var(name)))) => {
                    names.insert(name);
                }
                _ => {}
            }
        }
    }
    names
}

fn expression_uses_secret(expression: &str) -> bool {
    expression_variables(expression)
        .iter()
        .any(|name| looks_secret(name))
}

fn expression_reads_masked(expression: &str, masked: &BTreeSet<String>) -> bool {
    expression_uses_secret(expression)
        || expression_variables(expression)
            .iter()
            .any(|name| masked.contains(name))
}

pub(crate) fn looks_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "password",
        "passphrase",
        "secret",
        "token",
        "api_key",
        "apikey",
    ]
    .iter()
    .any(|needle| name.contains(needle))
        || name.contains("private_key")
        || name.contains("privatekey")
        || name.contains("access_key")
        || name.contains("auth_key")
        || name.contains("credential")
        || name.contains("vault")
}

fn keyed_value(
    rule: &KeyedGroup,
    vars: &BTreeMap<String, String>,
    strict: bool,
) -> Result<Option<String>, String> {
    match evaluate_value(&rule.key, vars) {
        Ok(value) if !value.is_empty() => Ok(Some(value)),
        Ok(_) if !rule.default_value.is_empty() => Ok(Some(rule.default_value.clone())),
        Ok(_) => Ok(None),
        Err(reason) if strict => Err(reason),
        Err(_) => Ok(None),
    }
}

fn keyed_group_name(rule: &KeyedGroup, value: &str) -> String {
    let value = sanitize_group_name(value);
    let prefix = sanitize_group_name(&rule.prefix);
    let separator = if rule.separator.is_empty() {
        "_"
    } else {
        rule.separator.as_str()
    };
    if rule.prefix.trim().is_empty() {
        value
    } else {
        sanitize_group_name(&format!("{prefix}{separator}{value}"))
    }
}

pub fn sanitize_group_name(raw: &str) -> String {
    let mut name = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            name.push(ch.to_ascii_lowercase());
        } else if !name.ends_with('_') {
            name.push('_');
        }
    }
    let name = name.trim_matches('_').to_string();
    if name.is_empty() {
        "ungrouped".into()
    } else {
        name
    }
}

fn evaluate_condition(expression: &str, vars: &BTreeMap<String, String>) -> Result<bool, String> {
    let value = evaluate_value(expression, vars)?;
    Ok(truthy(&parse_truth(&value)))
}

fn parse_truth(text: &str) -> ExprValue {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => ExprValue::Bool(true),
        "false" | "no" | "off" | "0" | "" => ExprValue::Bool(false),
        _ => ExprValue::Text(text.to_string()),
    }
}

fn evaluate_value(expression: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    note_evaluation();
    if expression.contains("{{") {
        return template_text(expression, vars);
    }
    let tokens = tokenize(expression)?;
    let rpn = to_rpn(&tokens)?;
    Ok(evaluate_tokens(&rpn, vars)?.as_text())
}

fn template_text(text: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    let mut count = 0usize;
    while let Some(start) = rest.find("{{") {
        count = count.saturating_add(1);
        if count > MAX_ENTRIES {
            return Err("template has too many parts".into());
        }
        let Some(before) = rest.get(..start) else {
            return Err("template bounds".into());
        };
        out.push_str(before);
        let Some(after) = rest.get(start.saturating_add(2)..) else {
            return Err("template bounds".into());
        };
        let Some(end) = after.find("}}") else {
            return Err("template is not closed".into());
        };
        let Some(inner) = after.get(..end) else {
            return Err("template bounds".into());
        };
        let tokens = tokenize(inner.trim())?;
        let rpn = to_rpn(&tokens)?;
        out.push_str(&evaluate_tokens(&rpn, vars)?.as_text());
        rest = after.get(end.saturating_add(2)..).unwrap_or("");
    }
    out.push_str(rest);
    Ok(out)
}

fn template_parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(after) = rest.get(start.saturating_add(2)..) else {
            break;
        };
        let Some(end) = after.find("}}") else {
            break;
        };
        if let Some(inner) = after.get(..end) {
            parts.push(inner);
        }
        rest = after.get(end.saturating_add(2)..).unwrap_or("");
        if parts.len() > MAX_ENTRIES {
            break;
        }
    }
    if parts.is_empty() {
        parts.push(text);
    }
    parts
}

#[derive(Clone, Debug, PartialEq)]
enum ExprValue {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<ExprValue>),
}

impl ExprValue {
    fn as_text(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Bool(flag) => flag.to_string(),
            Self::Number(number) => number.to_string(),
            Self::Text(text) => text.clone(),
            Self::List(items) => items
                .iter()
                .map(ExprValue::as_text)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            Self::Text(text) => text.trim().parse::<f64>().ok(),
            Self::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
            Self::Null | Self::List(_) => None,
        }
    }
}

fn truthy(value: &ExprValue) -> bool {
    match value {
        ExprValue::Null => false,
        ExprValue::Bool(flag) => *flag,
        ExprValue::Number(number) => *number != 0.0,
        ExprValue::Text(text) => !matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "" | "false" | "no" | "off" | "0" | "none" | "null"
        ),
        ExprValue::List(items) => !items.is_empty(),
    }
}

#[derive(Clone, Debug)]
enum Token {
    Value(ExprValue),
    List(Vec<ExprValue>),
    Var(String),
    Op(&'static str),
    LParen,
    RParen,
    Not,
    Defined(bool),
    Postfix(Postfix),
}

#[derive(Clone, Debug)]
enum Postfix {
    Filter(String, Option<Arg>),
    Method(String, Option<Arg>),
}

#[derive(Clone, Debug)]
enum Arg {
    Lit(ExprValue),
    Var(String),
}

struct Lexer<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.pos..).unwrap_or("")
    }

    fn skip_space(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if !ch.is_whitespace() {
                break;
            }
            self.pos = self.pos.saturating_add(ch.len_utf8());
        }
    }
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    if input.len() > MAX_EXPRESSION_CHARS {
        return Err("expression is too long".into());
    }
    let mut lexer = Lexer {
        text: input,
        pos: 0,
    };
    let mut tokens = Vec::new();
    while let Some(token) = next_token(&mut lexer)? {
        tokens.push(token);
        if tokens.len() > MAX_EXPRESSION_CHARS {
            return Err("expression has too many tokens".into());
        }
    }
    Ok(tokens)
}

fn next_token(lexer: &mut Lexer<'_>) -> Result<Option<Token>, String> {
    lexer.skip_space();
    let Some(ch) = lexer.rest().chars().next() else {
        return Ok(None);
    };
    if ch == '\'' || ch == '"' {
        return read_string(lexer).map(|value| Some(Token::Value(ExprValue::Text(value))));
    }
    if ch.is_ascii_digit() || (ch == '-' && starts_number(lexer.rest())) {
        return read_number(lexer).map(|value| Some(Token::Value(ExprValue::Number(value))));
    }
    if ch == '[' {
        return read_list(lexer).map(|items| Some(Token::List(items)));
    }
    if ch.is_alphabetic() || ch == '_' {
        return read_word(lexer).map(Some);
    }
    match ch {
        '(' => {
            lexer.pos = lexer.pos.saturating_add(1);
            Ok(Some(Token::LParen))
        }
        ')' => {
            lexer.pos = lexer.pos.saturating_add(1);
            Ok(Some(Token::RParen))
        }
        '~' => {
            lexer.pos = lexer.pos.saturating_add(1);
            Ok(Some(Token::Op("~")))
        }
        '=' => {
            lexer.pos = lexer.pos.saturating_add(1);
            if lexer.rest().starts_with('=') {
                lexer.pos = lexer.pos.saturating_add(1);
                Ok(Some(Token::Op("==")))
            } else {
                Err("expected ==".into())
            }
        }
        '!' => {
            lexer.pos = lexer.pos.saturating_add(1);
            if lexer.rest().starts_with('=') {
                lexer.pos = lexer.pos.saturating_add(1);
                Ok(Some(Token::Op("!=")))
            } else {
                Err("expected !=".into())
            }
        }
        '<' | '>' => read_angle(lexer, ch).map(Some),
        '.' => read_method(lexer).map(Some),
        '|' => read_filter(lexer).map(Some),
        _ => Err(format!("unsupported character {ch}")),
    }
}

fn starts_number(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some('-') => chars.next().is_some_and(|ch| ch.is_ascii_digit()),
        _ => false,
    }
}

fn read_angle(lexer: &mut Lexer<'_>, ch: char) -> Result<Token, String> {
    lexer.pos = lexer.pos.saturating_add(1);
    let op = if lexer.rest().starts_with('=') {
        lexer.pos = lexer.pos.saturating_add(1);
        if ch == '<' {
            "<="
        } else {
            ">="
        }
    } else if ch == '<' {
        "<"
    } else {
        ">"
    };
    Ok(Token::Op(op))
}

fn read_word(lexer: &mut Lexer<'_>) -> Result<Token, String> {
    let word = take_while(lexer, |ch| ch.is_alphanumeric() || ch == '_');
    match word.as_str() {
        "true" | "True" | "yes" | "Yes" => Ok(Token::Value(ExprValue::Bool(true))),
        "false" | "False" | "no" | "No" => Ok(Token::Value(ExprValue::Bool(false))),
        "none" | "None" | "null" | "Null" => Ok(Token::Value(ExprValue::Null)),
        "and" => Ok(Token::Op("and")),
        "or" => Ok(Token::Op("or")),
        "in" => Ok(Token::Op("in")),
        "not" => read_not(lexer),
        "is" => read_is(lexer),
        _ => Ok(Token::Var(word)),
    }
}

fn read_not(lexer: &mut Lexer<'_>) -> Result<Token, String> {
    let saved = lexer.pos;
    lexer.skip_space();
    if lexer.rest().starts_with("in")
        && !lexer
            .rest()
            .chars()
            .nth(2)
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
    {
        lexer.pos = lexer.pos.saturating_add(2);
        Ok(Token::Op("not in"))
    } else {
        lexer.pos = saved;
        Ok(Token::Not)
    }
}

fn read_is(lexer: &mut Lexer<'_>) -> Result<Token, String> {
    lexer.skip_space();
    let mut negated = false;
    if lexer.rest().starts_with("not")
        && !lexer
            .rest()
            .chars()
            .nth(3)
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
    {
        lexer.pos = lexer.pos.saturating_add(3);
        negated = true;
        lexer.skip_space();
    }
    if lexer.rest().starts_with("defined")
        && !lexer
            .rest()
            .chars()
            .nth(7)
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
    {
        lexer.pos = lexer.pos.saturating_add(7);
        Ok(Token::Defined(negated))
    } else {
        Err("expected is defined".into())
    }
}

fn take_while(lexer: &mut Lexer<'_>, accept: impl Fn(char) -> bool) -> String {
    let mut out = String::new();
    while let Some(ch) = lexer.rest().chars().next() {
        if !accept(ch) {
            break;
        }
        out.push(ch);
        lexer.pos = lexer.pos.saturating_add(ch.len_utf8());
    }
    out
}

fn read_string(lexer: &mut Lexer<'_>) -> Result<String, String> {
    let Some(quote) = lexer.rest().chars().next() else {
        return Err("unterminated string".into());
    };
    lexer.pos = lexer.pos.saturating_add(quote.len_utf8());
    let mut out = String::new();
    let mut escaped = false;
    while let Some(ch) = lexer.rest().chars().next() {
        lexer.pos = lexer.pos.saturating_add(ch.len_utf8());
        if escaped {
            out.push(match ch {
                'n' => '\n',
                't' => '\t',
                other => other,
            });
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Ok(out);
        } else {
            out.push(ch);
        }
    }
    Err("unterminated string".into())
}

fn read_number(lexer: &mut Lexer<'_>) -> Result<f64, String> {
    let text = take_while(lexer, |ch| {
        ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == 'e' || ch == 'E'
    });
    text.parse::<f64>()
        .map_err(|_| "number is not valid".to_string())
}

fn read_list(lexer: &mut Lexer<'_>) -> Result<Vec<ExprValue>, String> {
    lexer.pos = lexer.pos.saturating_add(1);
    let mut items = Vec::new();
    loop {
        lexer.skip_space();
        let Some(ch) = lexer.rest().chars().next() else {
            return Err("unterminated list".into());
        };
        if ch == ']' {
            lexer.pos = lexer.pos.saturating_add(1);
            return Ok(items);
        }
        if !items.is_empty() {
            if ch != ',' {
                return Err("expected a comma in the list".into());
            }
            lexer.pos = lexer.pos.saturating_add(1);
            lexer.skip_space();
            if lexer.rest().starts_with(']') {
                lexer.pos = lexer.pos.saturating_add(1);
                return Ok(items);
            }
        }
        let Some(Token::Value(value)) = next_token(lexer)? else {
            return Err("a list item must be a value".into());
        };
        items.push(value);
        if items.len() > MAX_ENTRIES {
            return Err("the list has too many items".into());
        }
    }
}

fn read_method(lexer: &mut Lexer<'_>) -> Result<Token, String> {
    lexer.pos = lexer.pos.saturating_add(1);
    let name = take_while(lexer, |ch| ch.is_alphanumeric() || ch == '_');
    if !matches!(
        name.as_str(),
        "startswith" | "endswith" | "lower" | "upper" | "strip" | "length"
    ) {
        return Err(format!("unknown method {name}"));
    }
    let arg = read_optional_arg(lexer)?;
    Ok(Token::Postfix(Postfix::Method(name, arg)))
}

fn read_filter(lexer: &mut Lexer<'_>) -> Result<Token, String> {
    lexer.pos = lexer.pos.saturating_add(1);
    lexer.skip_space();
    let name = take_while(lexer, |ch| ch.is_alphanumeric() || ch == '_');
    if !matches!(
        name.as_str(),
        "lower" | "upper" | "length" | "default" | "int" | "float" | "string" | "trim"
    ) {
        return Err(format!("unknown filter {name}"));
    }
    let arg = read_optional_arg(lexer)?;
    Ok(Token::Postfix(Postfix::Filter(name, arg)))
}

fn read_optional_arg(lexer: &mut Lexer<'_>) -> Result<Option<Arg>, String> {
    let saved = lexer.pos;
    lexer.skip_space();
    if !lexer.rest().starts_with('(') {
        lexer.pos = saved;
        return Ok(None);
    }
    lexer.pos = lexer.pos.saturating_add(1);
    lexer.skip_space();
    if lexer.rest().starts_with(')') {
        lexer.pos = lexer.pos.saturating_add(1);
        return Ok(None);
    }
    let arg = read_arg(lexer)?;
    lexer.skip_space();
    if !lexer.rest().starts_with(')') {
        return Err("expected )".into());
    }
    lexer.pos = lexer.pos.saturating_add(1);
    Ok(Some(arg))
}

fn read_arg(lexer: &mut Lexer<'_>) -> Result<Arg, String> {
    let Some(ch) = lexer.rest().chars().next() else {
        return Err("expected an argument".into());
    };
    if ch == '\'' || ch == '"' {
        return read_string(lexer).map(|value| Arg::Lit(ExprValue::Text(value)));
    }
    if ch.is_ascii_digit() || (ch == '-' && starts_number(lexer.rest())) {
        return read_number(lexer).map(|value| Arg::Lit(ExprValue::Number(value)));
    }
    let word = take_while(lexer, |item| item.is_alphanumeric() || item == '_');
    match word.as_str() {
        "true" | "True" | "yes" | "Yes" => Ok(Arg::Lit(ExprValue::Bool(true))),
        "false" | "False" | "no" | "No" => Ok(Arg::Lit(ExprValue::Bool(false))),
        "none" | "None" | "null" | "Null" => Ok(Arg::Lit(ExprValue::Null)),
        "" => Err("expected an argument".into()),
        _ => Ok(Arg::Var(word)),
    }
}

fn to_rpn(tokens: &[Token]) -> Result<Vec<Token>, String> {
    let mut state = RpnState::default();
    for token in tokens {
        state.push(token)?;
    }
    state.finish()
}

struct RpnState {
    output: Vec<Token>,
    stack: Vec<Token>,
    expect_operand: bool,
}

impl Default for RpnState {
    fn default() -> Self {
        Self {
            output: Vec::new(),
            stack: Vec::new(),
            expect_operand: true,
        }
    }
}

impl RpnState {
    fn push(&mut self, token: &Token) -> Result<(), String> {
        match token {
            Token::Value(_) | Token::List(_) | Token::Var(_) => self.operand(token),
            Token::Defined(_) | Token::Postfix(_) => self.postfix(token),
            Token::LParen => self.open(),
            Token::RParen => self.close(),
            Token::Not => self.not(),
            Token::Op(op) => self.binary(token, op),
        }
    }

    fn operand(&mut self, token: &Token) -> Result<(), String> {
        if !self.expect_operand {
            return Err("missing operator".into());
        }
        self.output.push(token.clone());
        self.expect_operand = false;
        Ok(())
    }

    fn postfix(&mut self, token: &Token) -> Result<(), String> {
        if self.expect_operand {
            return Err("missing operand".into());
        }
        self.output.push(token.clone());
        Ok(())
    }

    fn open(&mut self) -> Result<(), String> {
        if !self.expect_operand {
            return Err("unexpected parenthesis".into());
        }
        self.stack.push(Token::LParen);
        Ok(())
    }

    fn close(&mut self) -> Result<(), String> {
        if self.expect_operand {
            return Err("missing operand".into());
        }
        loop {
            match self.stack.pop() {
                Some(Token::LParen) => break,
                Some(item) => self.output.push(item),
                None => return Err("unbalanced parenthesis".into()),
            }
        }
        self.expect_operand = false;
        Ok(())
    }

    fn not(&mut self) -> Result<(), String> {
        if !self.expect_operand {
            return Err("unexpected not".into());
        }
        self.stack.push(Token::Not);
        Ok(())
    }

    fn binary(&mut self, token: &Token, op: &str) -> Result<(), String> {
        if self.expect_operand {
            return Err("missing operand".into());
        }
        drain_operators(&mut self.stack, &mut self.output, op);
        self.stack.push(token.clone());
        self.expect_operand = true;
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<Token>, String> {
        if self.expect_operand {
            return Err("expression is incomplete".into());
        }
        while let Some(item) = self.stack.pop() {
            if matches!(item, Token::LParen) {
                return Err("unbalanced parenthesis".into());
            }
            self.output.push(item);
        }
        Ok(self.output)
    }
}

fn drain_operators(stack: &mut Vec<Token>, output: &mut Vec<Token>, op: &str) {
    while let Some(Token::Op(previous)) = stack.last() {
        if precedence(previous) < precedence(op) {
            break;
        }
        if let Some(item) = stack.pop() {
            output.push(item);
        }
    }
}

fn precedence(op: &str) -> u8 {
    match op {
        "or" => 1,
        "and" => 2,
        "not" => 3,
        "~" => 5,
        _ => 4,
    }
}

fn evaluate_tokens(rpn: &[Token], vars: &BTreeMap<String, String>) -> Result<ExprValue, String> {
    let mut stack: Vec<ExprValue> = Vec::new();
    for token in rpn {
        match token {
            Token::Value(value) => stack.push(value.clone()),
            Token::List(items) => stack.push(ExprValue::List(items.clone())),
            Token::Var(name) => stack.push(match vars.get(name) {
                Some(value) if name == "group_names" => ExprValue::List(
                    value
                        .split_whitespace()
                        .map(|item| ExprValue::Text(item.to_string()))
                        .collect(),
                ),
                Some(value) => ExprValue::Text(value.clone()),
                None => ExprValue::Null,
            }),
            Token::Not => {
                let value = stack.pop().ok_or("missing operand")?;
                stack.push(ExprValue::Bool(!truthy(&value)));
            }
            Token::Defined(negated) => {
                let value = stack.pop().ok_or("missing operand")?;
                let defined = !matches!(value, ExprValue::Null);
                stack.push(ExprValue::Bool(defined != *negated));
            }
            Token::Postfix(postfix) => {
                let arg = postfix_arg(postfix, vars)?;
                let value = stack.pop().ok_or("missing operand")?;
                stack.push(apply_postfix(postfix, value, arg)?);
            }
            Token::Op(op) => {
                let right = stack.pop().ok_or("missing right operand")?;
                let left = stack.pop().ok_or("missing left operand")?;
                stack.push(apply_op(op, &left, &right)?);
            }
            Token::LParen | Token::RParen => return Err("unexpected parenthesis".into()),
        }
    }
    if stack.len() != 1 {
        return Err("expression is incomplete".into());
    }
    stack.pop().ok_or_else(|| "expression is empty".into())
}

fn postfix_arg(
    postfix: &Postfix,
    vars: &BTreeMap<String, String>,
) -> Result<Option<ExprValue>, String> {
    let arg = match postfix {
        Postfix::Filter(_, arg) | Postfix::Method(_, arg) => arg,
    };
    match arg {
        None => Ok(None),
        Some(Arg::Lit(value)) => Ok(Some(value.clone())),
        Some(Arg::Var(name)) => Ok(Some(match vars.get(name) {
            Some(value) => ExprValue::Text(value.clone()),
            None => ExprValue::Null,
        })),
    }
}

fn apply_postfix(
    postfix: &Postfix,
    value: ExprValue,
    arg: Option<ExprValue>,
) -> Result<ExprValue, String> {
    match postfix {
        Postfix::Method(name, _) => apply_method(name, &value, arg.as_ref()),
        Postfix::Filter(name, _) => apply_filter(name, value, arg),
    }
}

fn apply_method(
    name: &str,
    value: &ExprValue,
    arg: Option<&ExprValue>,
) -> Result<ExprValue, String> {
    let text = value.as_text();
    match name {
        "lower" => Ok(ExprValue::Text(text.to_lowercase())),
        "upper" => Ok(ExprValue::Text(text.to_uppercase())),
        "strip" => Ok(ExprValue::Text(text.trim().to_string())),
        "length" => Ok(ExprValue::Number(text.chars().count() as f64)),
        "startswith" => Ok(ExprValue::Bool(
            text.starts_with(&arg.ok_or("missing argument")?.as_text()),
        )),
        "endswith" => Ok(ExprValue::Bool(
            text.ends_with(&arg.ok_or("missing argument")?.as_text()),
        )),
        _ => Err(format!("unknown method {name}")),
    }
}

fn apply_filter(name: &str, value: ExprValue, arg: Option<ExprValue>) -> Result<ExprValue, String> {
    match name {
        "lower" => Ok(ExprValue::Text(value.as_text().to_lowercase())),
        "upper" => Ok(ExprValue::Text(value.as_text().to_uppercase())),
        "trim" => Ok(ExprValue::Text(value.as_text().trim().to_string())),
        "length" => Ok(ExprValue::Number(value.as_text().chars().count() as f64)),
        "int" => Ok(ExprValue::Number(
            value.as_text().trim().parse::<i64>().unwrap_or(0) as f64,
        )),
        "float" => Ok(ExprValue::Number(value.as_number().unwrap_or(0.0))),
        "string" => Ok(ExprValue::Text(value.as_text())),
        "default" => {
            if matches!(value, ExprValue::Null) {
                Ok(arg.unwrap_or(ExprValue::Null))
            } else {
                Ok(value)
            }
        }
        _ => Err(format!("unknown filter {name}")),
    }
}

fn apply_op(op: &str, left: &ExprValue, right: &ExprValue) -> Result<ExprValue, String> {
    match op {
        "and" => Ok(ExprValue::Bool(truthy(left) && truthy(right))),
        "or" => Ok(ExprValue::Bool(truthy(left) || truthy(right))),
        "~" => Ok(ExprValue::Text(format!(
            "{}{}",
            left.as_text(),
            right.as_text()
        ))),
        "in" | "not in" => {
            let found = match right {
                ExprValue::List(items) => items.iter().any(|item| equals(left, item)),
                _ => right.as_text().contains(&left.as_text()),
            };
            Ok(ExprValue::Bool(if op == "in" { found } else { !found }))
        }
        "==" => Ok(ExprValue::Bool(equals(left, right))),
        "!=" => Ok(ExprValue::Bool(!equals(left, right))),
        "<" | "<=" | ">" | ">=" => Ok(ExprValue::Bool(compare(op, left, right))),
        _ => Err(format!("unknown operator {op}")),
    }
}

fn equals(left: &ExprValue, right: &ExprValue) -> bool {
    match (left.as_number(), right.as_number()) {
        (Some(left), Some(right)) => (left - right).abs() < f64::EPSILON,
        _ => left.as_text() == right.as_text(),
    }
}

fn compare(op: &str, left: &ExprValue, right: &ExprValue) -> bool {
    match (left.as_number(), right.as_number()) {
        (Some(left), Some(right)) => match op {
            "<" => left < right,
            "<=" => left <= right,
            ">" => left > right,
            ">=" => left >= right,
            _ => false,
        },
        _ => {
            let left = left.as_text();
            let right = right.as_text();
            match op {
                "<" => left < right,
                "<=" => left <= right,
                ">" => left > right,
                ">=" => left >= right,
                _ => false,
            }
        }
    }
}

pub fn render_inventory_yaml(data: &InventoryData) -> AppResult<String> {
    let mut all = Mapping::new();
    let mut hosts = Mapping::new();
    for host in &data.hosts {
        hosts.insert(
            Value::String(host.name.clone()),
            Value::Mapping(vars_mapping(&host.vars, &host.unsafe_vars)),
        );
    }
    if !hosts.is_empty() {
        all.insert(Value::String("hosts".into()), Value::Mapping(hosts));
    }
    let members = group_members(data);
    let mut all_vars = Mapping::new();
    let mut children = Mapping::new();
    for group in &data.groups {
        if group.name == "all" {
            for (name, value) in &group.vars {
                all_vars.insert(
                    Value::String(name.clone()),
                    yaml_var(name, value, &group.unsafe_vars),
                );
            }
            continue;
        }
        if group.name == "ungrouped" {
            continue;
        }
        let names = members.get(group.name.as_str()).map(Vec::as_slice);
        children.insert(Value::String(group.name.clone()), group_node(group, names));
    }
    if !all_vars.is_empty() {
        all.insert(Value::String("vars".into()), Value::Mapping(all_vars));
    }
    if !children.is_empty() {
        all.insert(Value::String("children".into()), Value::Mapping(children));
    }
    let mut root = Mapping::new();
    root.insert(Value::String("all".into()), Value::Mapping(all));
    yaml_serde::to_string(&Value::Mapping(root)).map_err(|error| {
        ApiError::Internal(format!(
            "The constructed inventory cannot be written: {error}."
        ))
    })
}

fn group_members(data: &InventoryData) -> BTreeMap<&str, Vec<&str>> {
    let mut members: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for host in &data.hosts {
        for group in &host.groups {
            members
                .entry(group.as_str())
                .or_default()
                .push(host.name.as_str());
        }
    }
    members
}

fn group_node(group: &InventoryGroup, hosts: Option<&[&str]>) -> Value {
    let mut node = Mapping::new();
    let mut host_map = Mapping::new();
    for host in hosts.unwrap_or_default() {
        host_map.insert(
            Value::String((*host).to_string()),
            Value::Mapping(Mapping::new()),
        );
    }
    if !host_map.is_empty() {
        node.insert(Value::String("hosts".into()), Value::Mapping(host_map));
    }
    if !group.vars.is_empty() {
        node.insert(
            Value::String("vars".into()),
            Value::Mapping(vars_mapping(&group.vars, &group.unsafe_vars)),
        );
    }
    let mut children = Mapping::new();
    for child in &group.children {
        if child != &group.name {
            children.insert(Value::String(child.clone()), Value::Mapping(Mapping::new()));
        }
    }
    if !children.is_empty() {
        node.insert(Value::String("children".into()), Value::Mapping(children));
    }
    Value::Mapping(node)
}

fn vars_mapping(vars: &BTreeMap<String, String>, unsafe_vars: &BTreeSet<String>) -> Mapping {
    let mut mapping = Mapping::new();
    for (name, value) in vars {
        mapping.insert(
            Value::String(name.clone()),
            yaml_var(name, value, unsafe_vars),
        );
    }
    mapping
}

fn yaml_var(name: &str, value: &str, unsafe_vars: &BTreeSet<String>) -> Value {
    if unsafe_vars.contains(name) {
        return Value::Tagged(Box::new(TaggedValue {
            tag: Tag::new("unsafe"),
            value: Value::String(value.to_string()),
        }));
    }
    Value::String(value.to_string())
}

pub fn render_vars_yaml(
    vars: &BTreeMap<String, String>,
    unsafe_vars: &BTreeSet<String>,
) -> AppResult<String> {
    yaml_serde::to_string(&Value::Mapping(vars_mapping(vars, unsafe_vars))).map_err(|error| {
        ApiError::Internal(format!(
            "The constructed variables cannot be written: {error}."
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::service::{effective_vars, host_groups};
    use super::*;

    fn host(name: &str, vars: &[(&str, &str)]) -> InventoryHost {
        InventoryHost {
            name: name.into(),
            groups: vec!["web".into()],
            vars: vars
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
            masked: Vec::new(),
            unsafe_vars: BTreeSet::new(),
        }
    }

    #[test]
    fn config_rejects_unknown_keys_and_other_plugins() {
        let unknown = "plugin: ansible.builtin.constructed\nother: true\n";
        assert!(parse_config(unknown).is_err());
        let plugin = "plugin: community.general.constructed\n";
        assert!(parse_config(plugin).is_err());
        let missing = "compose:\n  name: role\n";
        assert!(parse_config(missing).is_err());
    }

    #[test]
    fn evaluation_filters_compose_and_groups() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             limit: web\n\
             compose:\n  label: role ~ \"-host\"\n  upper: role | upper\n\
             groups:\n  prod: env == \"prod\"\n\
             keyed_groups:\n  - key: role\n    prefix: role\n",
        )
        .unwrap();
        let input = InventoryData {
            hosts: vec![
                host("web-1", &[("role", "web"), ("env", "prod")]),
                host("web-2", &[("role", "db"), ("env", "dev")]),
                InventoryHost {
                    name: "db-1".into(),
                    groups: vec!["db".into()],
                    vars: BTreeMap::new(),
                    masked: Vec::new(),
                    unsafe_vars: BTreeSet::new(),
                },
            ],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        assert_eq!(result.hosts.len(), 2);
        let web = result
            .hosts
            .iter()
            .find(|item| item.name == "web-1")
            .unwrap();
        assert_eq!(web.vars.get("label").map(String::as_str), Some("web-host"));
        assert_eq!(web.vars.get("upper").map(String::as_str), Some("WEB"));
        assert!(web.groups.iter().any(|item| item == "prod"));
        assert!(web.groups.iter().any(|item| item == "role_web"));
    }

    #[test]
    fn expressions_are_bounded_and_safe() {
        assert!(evaluate_value("a == ", &BTreeMap::new()).is_err());
        assert!(evaluate_value("system('ls')", &BTreeMap::new()).is_err());
        assert!(tokenize("a | unknown").is_err());
        let vars = BTreeMap::from([
            ("role".to_string(), "web".to_string()),
            ("count".to_string(), "3".to_string()),
        ]);
        assert!(evaluate_condition("role == 'web' and count > 2", &vars).unwrap());
        assert!(evaluate_condition("role | upper == 'WEB'", &vars).unwrap());
        assert_eq!(evaluate_value("'{{ role }}-1'", &vars).unwrap(), "'web-1'");
    }

    fn parents(data: &InventoryData) -> BTreeMap<String, Vec<String>> {
        group_parents(data)
    }

    #[test]
    fn limit_matches_hosts_groups_parents_and_exclusions() {
        let data = InventoryData {
            hosts: Vec::new(),
            groups: vec![
                InventoryGroup {
                    name: "prod".into(),
                    children: vec!["web".into()],
                    ..InventoryGroup::default()
                },
                InventoryGroup {
                    name: "web".into(),
                    children: Vec::new(),
                    ..InventoryGroup::default()
                },
            ],
        };
        let parents = parents(&data);
        assert!(limit_matches("web", "db-1", &["web".into()], &parents));
        assert!(limit_matches("web-*", "web-1", &[], &parents));
        assert!(!limit_matches("web-*", "db-1", &[], &parents));
        assert!(!limit_matches("web-*,!web-1", "web-1", &[], &parents));
        assert!(limit_matches("prod", "web-1", &["web".into()], &parents));
    }

    #[test]
    fn a_limit_can_use_a_group_that_the_configuration_adds() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             limit: is_shutdown\n\
             groups:\n  is_shutdown: state == \"shutdown\"\n",
        )
        .unwrap();
        let input = InventoryData {
            hosts: vec![
                host("web-1", &[("state", "running")]),
                host("web-2", &[("state", "shutdown")]),
            ],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        assert_eq!(result.hosts.len(), 1);
        assert_eq!(result.hosts.first().unwrap().name, "web-2");
    }

    #[test]
    fn an_exclude_only_limit_keeps_the_hosts_it_does_not_match() {
        let parents = group_parents(&InventoryData::default());
        assert!(limit_matches("!db", "web-1", &["web".into()], &parents));
        assert!(limit_matches("all:!db", "web-1", &["web".into()], &parents));
        assert!(!limit_matches(
            "all:!web",
            "web-1",
            &["web".into()],
            &parents
        ));
    }

    #[test]
    fn group_names_use_exact_membership() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             groups:\n  prod_members: '\"prod\" in group_names'\n",
        )
        .unwrap();
        let mut first = host("prod-1", &[]);
        first.groups = vec!["prod".into()];
        let mut second = host("prod-2", &[]);
        second.groups = vec!["production".into()];
        let result = apply(
            InventoryData {
                hosts: vec![first, second],
                groups: Vec::new(),
            },
            &config,
        )
        .unwrap();
        let first = result.hosts.first().expect("first host");
        let second = result.hosts.get(1).expect("second host");
        assert!(first.groups.iter().any(|item| item == "prod_members"));
        assert!(!second.groups.iter().any(|item| item == "prod_members"));
    }

    #[test]
    fn a_preview_checks_exclude_tokens_before_filtering() {
        let config = parse_config("plugin: ansible.builtin.constructed\nlimit: all:!db\n").unwrap();
        let mut web = host("web-1", &[]);
        web.groups = vec!["web".into()];
        let mut db = host("db-1", &[]);
        db.groups = vec!["db".into()];
        let preview = preview(
            InventoryData {
                hosts: vec![web, db],
                groups: Vec::new(),
            },
            &config,
        )
        .unwrap();
        assert_eq!(preview.data.hosts.len(), 1);
        assert_eq!(
            preview.data.hosts.first().map(|host| host.name.as_str()),
            Some("web-1")
        );
        assert!(!preview
            .warnings
            .iter()
            .any(|warning| warning.key == "constructed_preview_limit_matches_nothing"));
    }

    #[test]
    fn expressions_see_group_variables() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             compose:\n  env_copy: env_name\n\
             groups:\n  prod_hosts: env_name == \"prod\"\n",
        )
        .unwrap();
        let input = InventoryData {
            hosts: vec![host("web-1", &[("role", "web")])],
            groups: vec![InventoryGroup {
                name: "all".into(),
                vars: BTreeMap::from([("env_name".into(), "prod".into())]),
                ..InventoryGroup::default()
            }],
        };
        let result = apply(input, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert_eq!(web.vars.get("env_copy").map(String::as_str), Some("prod"));
        assert!(web.groups.iter().any(|item| item == "prod_hosts"));
    }

    #[test]
    fn templates_are_values_and_are_not_parsed_again() {
        let vars = BTreeMap::from([
            ("os".into(), "linux".into()),
            ("role".into(), "x' ~ ansible_password ~ 'y".into()),
        ]);
        assert_eq!(evaluate_value("{{ os }}", &vars).unwrap(), "linux");
        assert_eq!(evaluate_value("{{ os }}-x", &vars).unwrap(), "linux-x");
        assert_eq!(
            evaluate_value("'{{ role }}'", &vars).unwrap(),
            "'x' ~ ansible_password ~ 'y'"
        );
    }

    #[test]
    fn strict_must_be_a_boolean() {
        let body = "plugin: ansible.builtin.constructed\nstrict: \"true\"\n";
        let error = parse_config(body).unwrap_err();
        assert_eq!(
            error.to_string(),
            "constructed_inventory_strict_is_not_a_boolean"
        );
    }

    #[test]
    fn unsafe_variables_keep_their_tag_in_the_result() {
        let mut item = host("web-1", &[("label", "{{ 7 * 7 }}")]);
        item.unsafe_vars.insert("label".into());
        let data = InventoryData {
            hosts: vec![item],
            groups: Vec::new(),
        };
        let body = render_inventory_yaml(&data).unwrap();
        assert!(body.contains("!unsafe"), "{body}");
        let vars = render_vars_yaml(
            &BTreeMap::from([("label".into(), "{{ 7 * 7 }}".into())]),
            &BTreeSet::from(["label".to_string()]),
        )
        .unwrap();
        assert!(vars.contains("!unsafe"), "{vars}");
    }
    #[test]
    fn composed_copies_of_unsafe_values_keep_the_tag() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             compose:\n  copied: cc\n  templated: \"{{ cc }}\"\n",
        )
        .unwrap();
        let mut item = host("web-1", &[("cc", "{{ 7 * 7 }}")]);
        item.unsafe_vars.insert("cc".into());
        let input = InventoryData {
            hosts: vec![item],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert!(web.unsafe_vars.contains("copied"), "{web:?}");
        assert!(web.unsafe_vars.contains("templated"), "{web:?}");
        let body = render_inventory_yaml(&result).unwrap();
        assert!(body.matches("!unsafe").count() >= 3, "{body}");
    }

    #[test]
    fn a_group_condition_sees_a_masked_compose_value() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             compose:\n  label: ansible_password\n\
             groups:\n  hit: label == \"hunter2\"\n",
        )
        .unwrap();
        let input = InventoryData {
            hosts: vec![host("web-1", &[("ansible_password", "hunter2")])],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert!(web.groups.iter().any(|item| item == "hit"));
        assert!(web.masked.iter().any(|item| item == "label"));
    }

    #[test]
    fn secret_templates_and_keyed_groups_are_detected() {
        assert!(expression_uses_secret("{{ ansible_password }}"));
        assert!(expression_uses_secret("token | lower"));
        assert!(!expression_uses_secret("role"));
        assert_eq!(
            expression_variables("{{ os }} {{ role }}"),
            BTreeSet::from(["os".to_string(), "role".to_string()])
        );
    }
    #[test]
    fn a_masked_value_stays_masked_through_later_compose_and_keyed_groups() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             compose:\n  a: ansible_password\n  b: a\n  t: \"x-{{ a }}\"\n\
             keyed_groups:\n  - key: a\n    prefix: pw\n",
        )
        .unwrap();
        let input = InventoryData {
            hosts: vec![host("web-1", &[("ansible_password", "hunter2")])],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert!(web.masked.iter().any(|item| item == "a"), "{web:?}");
        assert!(web.masked.iter().any(|item| item == "b"), "{web:?}");
        assert!(web.masked.iter().any(|item| item == "t"), "{web:?}");
        assert!(
            !web.groups.iter().any(|item| item.starts_with("pw_")),
            "{web:?}"
        );
    }

    #[test]
    fn a_masked_keyed_group_is_skipped_for_templates() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             keyed_groups:\n  - key: \"{{ ansible_password }}\"\n    prefix: pw\n",
        )
        .unwrap();
        let input = InventoryData {
            hosts: vec![host("web-1", &[("ansible_password", "hunter2")])],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert!(
            !web.groups.iter().any(|item| item.starts_with("pw_")),
            "{web:?}"
        );
    }
    #[test]
    fn unsafe_arguments_keep_the_tag_and_create_a_group() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             compose:\n  from_default: \"missing | default(cc)\"\n  from_method: \"role.startswith(cc)\"\n\
             keyed_groups:\n  - key: \"missing | default(cc)\"\n    prefix: unsafe\n",
        )
        .unwrap();
        let mut item = host("web-1", &[("cc", "{{ 7 * 7 }}"), ("role", "web")]);
        item.unsafe_vars.insert("cc".into());
        let input = InventoryData {
            hosts: vec![item],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert!(web.unsafe_vars.contains("from_default"), "{web:?}");
        assert!(web.unsafe_vars.contains("from_method"), "{web:?}");
        assert!(
            web.groups.iter().any(|item| item == "unsafe_7_7"),
            "{web:?}"
        );
        let body = render_inventory_yaml(&result).unwrap();
        assert!(body.matches("!unsafe").count() >= 3, "{body}");
    }

    #[test]
    fn secret_arguments_are_masked_and_skip_keyed_groups() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             compose:\n  from_default: \"missing | default(ansible_password)\"\n  from_method: \"role.startswith(ansible_password)\"\n\
             keyed_groups:\n  - key: \"missing | default(ansible_password)\"\n    prefix: pw\n  - key: \"role.startswith(ansible_password)\"\n    prefix: pw2\n",
        )
        .unwrap();
        let input = InventoryData {
            hosts: vec![host(
                "web-1",
                &[("ansible_password", "hunter2"), ("role", "web")],
            )],
            groups: Vec::new(),
        };
        let result = apply(input, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert!(
            web.masked.iter().any(|item| item == "from_default"),
            "{web:?}"
        );
        assert!(
            web.masked.iter().any(|item| item == "from_method"),
            "{web:?}"
        );
        assert!(
            !web.groups.iter().any(|item| item.starts_with("pw")),
            "{web:?}"
        );
    }

    fn legacy_contexts(data: &InventoryData) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut contexts = BTreeMap::new();
        for host in &data.hosts {
            let mut vars: BTreeMap<String, String> = effective_vars(data, &host.name)
                .into_iter()
                .map(|item| (item.name, item.value))
                .collect();
            for (name, value) in &host.vars {
                vars.insert(name.clone(), value.clone());
            }
            vars.insert("inventory_hostname".into(), host.name.clone());
            vars.insert(
                "inventory_hostname_short".into(),
                host.name
                    .split('.')
                    .next()
                    .unwrap_or(&host.name)
                    .to_string(),
            );
            vars.insert(
                "group_names".into(),
                host_groups(data, &host.name).join(" "),
            );
            contexts.insert(host.name.clone(), vars);
        }
        contexts
    }

    #[test]
    fn evaluation_contexts_match_the_previous_per_host_walk() {
        let mut web = host("web-1.example", &[("role", "web"), ("shared", "host")]);
        web.groups = vec!["web".into()];
        web.masked = vec!["vault_password".into()];
        let mut db = host("db-1", &[("role", "db")]);
        db.groups = vec!["db".into()];
        let data = InventoryData {
            hosts: vec![web, db],
            groups: vec![
                InventoryGroup {
                    name: "all".into(),
                    children: vec!["app".into()],
                    vars: BTreeMap::from([("shared".into(), "all".into())]),
                    ..InventoryGroup::default()
                },
                InventoryGroup {
                    name: "app".into(),
                    children: vec!["web".into(), "db".into()],
                    vars: BTreeMap::from([("tier".into(), "app".into())]),
                    ..InventoryGroup::default()
                },
                InventoryGroup {
                    name: "web".into(),
                    vars: BTreeMap::from([("http_port".into(), "8080".into())]),
                    masked: vec!["vault_token".into()],
                    ..InventoryGroup::default()
                },
                InventoryGroup {
                    name: "db".into(),
                    vars: BTreeMap::from([("db_port".into(), "5432".into())]),
                    ..InventoryGroup::default()
                },
            ],
        };
        let evaluation = Evaluation::build(&data);
        assert_eq!(evaluation.contexts, legacy_contexts(&data));
    }

    #[test]
    fn nested_groups_and_masked_values_keep_the_previous_result() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             compose:\n  label: ansible_password\n  tier_copy: tier\n\
             groups:\n  app_hosts: tier == \"app\"\n\
             keyed_groups:\n  - key: role\n    prefix: role\n",
        )
        .unwrap();
        let mut web = host("web-1", &[("role", "web"), ("ansible_password", "hunter2")]);
        web.groups = vec!["web".into()];
        web.masked = vec!["ansible_password".into()];
        let data = InventoryData {
            hosts: vec![web],
            groups: vec![
                InventoryGroup {
                    name: "all".into(),
                    children: vec!["app".into()],
                    ..InventoryGroup::default()
                },
                InventoryGroup {
                    name: "app".into(),
                    children: vec!["web".into()],
                    vars: BTreeMap::from([("tier".into(), "app".into())]),
                    ..InventoryGroup::default()
                },
                InventoryGroup {
                    name: "web".into(),
                    ..InventoryGroup::default()
                },
            ],
        };
        let result = apply(data, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert_eq!(web.vars.get("tier_copy").map(String::as_str), Some("app"));
        assert!(web.groups.iter().any(|item| item == "app_hosts"), "{web:?}");
        assert!(web.groups.iter().any(|item| item == "role_web"), "{web:?}");
        assert!(web.masked.iter().any(|item| item == "label"), "{web:?}");
        assert!(
            web.unsafe_vars.is_empty(),
            "masked values must not become unsafe: {web:?}"
        );
    }

    #[test]
    fn keyed_groups_see_variables_of_an_existing_group_that_a_rule_adds() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             groups:\n  existing: inventory_hostname == \"web-1\"\n\
             keyed_groups:\n  - key: tier\n    prefix: tier\n",
        )
        .unwrap();
        let data = InventoryData {
            hosts: vec![host("web-1", &[])],
            groups: vec![InventoryGroup {
                name: "existing".into(),
                vars: BTreeMap::from([("tier".into(), "app".into())]),
                ..InventoryGroup::default()
            }],
        };
        let result = apply(data, &config).unwrap();
        let web = result.hosts.first().unwrap();
        assert!(web.groups.iter().any(|item| item == "existing"), "{web:?}");
        assert!(web.groups.iter().any(|item| item == "tier_app"), "{web:?}");
    }

    fn nested_group_data() -> InventoryData {
        InventoryData {
            hosts: vec![InventoryHost {
                name: "h1".into(),
                groups: Vec::new(),
                vars: BTreeMap::new(),
                masked: Vec::new(),
                unsafe_vars: BTreeSet::new(),
            }],
            groups: vec![
                InventoryGroup {
                    name: "prod".into(),
                    children: vec!["web".into()],
                    ..InventoryGroup::default()
                },
                InventoryGroup {
                    name: "web".into(),
                    ..InventoryGroup::default()
                },
            ],
        }
    }

    #[test]
    fn group_rule_contexts_match_the_previous_per_host_walk() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             groups:\n  web: inventory_hostname == \"h1\"\n",
        )
        .unwrap();
        let mut data = nested_group_data();
        let mut evaluation = Evaluation::build(&data);
        apply_groups(&mut data, &config, &mut evaluation).unwrap();
        assert_eq!(evaluation.contexts, legacy_contexts(&data));
    }

    #[test]
    fn keyed_groups_see_parents_of_a_group_that_a_rule_adds() {
        let config = parse_config(
            "plugin: ansible.builtin.constructed\n\
             groups:\n  web: inventory_hostname == \"h1\"\n\
             keyed_groups:\n  - key: group_names\n    prefix: gn\n",
        )
        .unwrap();
        let result = apply(nested_group_data(), &config).unwrap();
        let host = result.hosts.first().unwrap();
        assert!(host.groups.iter().any(|item| item == "web"), "{host:?}");
        assert!(
            host.groups.iter().any(|item| item == "gn_prod_web"),
            "{host:?}"
        );
    }

    #[test]
    fn constructed_evaluation_stays_linear_in_hosts_and_groups() {
        let host_count = 900;
        let group_count = 900;
        let mut data = InventoryData::default();
        for index in 0..group_count {
            data.groups.push(InventoryGroup {
                name: format!("group{index}"),
                ..InventoryGroup::default()
            });
        }
        for index in 0..host_count {
            let mut vars = BTreeMap::new();
            for variable in 0..100 {
                vars.insert(format!("var{variable}"), format!("value{index}-{variable}"));
            }
            data.hosts.push(InventoryHost {
                name: format!("host{index}"),
                groups: vec![format!("group{}", index % group_count)],
                vars,
                masked: Vec::new(),
                unsafe_vars: BTreeSet::new(),
            });
        }
        let names: Vec<String> = (0..10).map(|index| format!("'host{index}'")).collect();
        let config = parse_config(&format!(
            "plugin: ansible.builtin.constructed\n\
             groups:\n  selected: inventory_hostname in [{}]\n",
            names.join(", ")
        ))
        .unwrap();
        let started = Instant::now();
        let result = apply(data, &config).unwrap();
        let elapsed = started.elapsed();
        let limit = Duration::from_millis(500);
        assert!(
            elapsed < limit,
            "{host_count} hosts and {group_count} groups took {elapsed:?}, limit {limit:?}"
        );
        assert_eq!(result.hosts.len(), host_count);
        let selected = result
            .hosts
            .iter()
            .filter(|host| host.groups.iter().any(|group| group == "selected"))
            .count();
        assert_eq!(selected, 10);
    }
}
