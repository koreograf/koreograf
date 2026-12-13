use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::backend::{Backend, SqliteBackend};
use crate::cacheinfo;
use crate::db::{Inventory, Job, JobQuery};
use crate::features::activity::Activity;
use crate::features::inventories::{
    apply_constructed, inventory_host_page_blocking, inventory_summary_blocking, parse_inventory,
    ConstructedConfig, InventoryCache, InventoryData, InventoryGroup, InventoryHost, KeyedGroup,
};
use crate::features::jobs::store::NewEvent;
use crate::features::jobs::{events_for_page, render_job_output};

fn reason(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn ini_body(hosts: usize, vars: usize) -> String {
    let mut body = String::from("[all]\n");
    for index in 0..hosts {
        body.push_str(&format!("host-{index:05}"));
        for var in 0..vars {
            body.push_str(&format!(" var_{var}=value_{var}"));
        }
        body.push('\n');
    }
    body.push_str("\n[web]\n");
    for index in 0..hosts {
        body.push_str(&format!("host-{index:05}\n"));
    }
    body
}

fn host_name(index: usize) -> String {
    format!("host-{index:05}.example.com")
}

pub struct ConstructedFixture {
    data: InventoryData,
    config: ConstructedConfig,
}

impl ConstructedFixture {
    pub fn new(hosts: usize, vars: usize, groups: usize) -> Self {
        let vars = vars.max(6);
        let groups = groups.max(1);
        let mut data = InventoryData::default();
        for index in 0..groups {
            data.groups.push(InventoryGroup {
                name: format!("group_{index}"),
                ..InventoryGroup::default()
            });
        }
        for index in 0..hosts {
            let mut host_vars = BTreeMap::new();
            for var in 0..vars {
                host_vars.insert(format!("var_{var}"), format!("value_{var}"));
            }
            data.hosts.push(InventoryHost {
                name: host_name(index),
                groups: vec![format!("group_{}", index % groups)],
                vars: host_vars,
                masked: Vec::new(),
                unsafe_vars: Default::default(),
            });
        }
        let mut compose = BTreeMap::new();
        compose.insert("composed_a".to_string(), "var_0 ~ \"-a\"".to_string());
        compose.insert("composed_b".to_string(), "var_1 ~ \"-b\"".to_string());
        let mut config = ConstructedConfig {
            compose,
            ..ConstructedConfig::default()
        };
        config
            .groups
            .insert("web".to_string(), "var_2 == \"value_2\"".to_string());
        config
            .groups
            .insert("db".to_string(), "var_3 == \"value_3\"".to_string());
        config.keyed_groups.push(KeyedGroup {
            key: "var_4".to_string(),
            prefix: "keyed".to_string(),
            ..KeyedGroup::default()
        });
        Self { data, config }
    }

    pub fn rules(&self) -> usize {
        self.config.compose.len() + self.config.groups.len() + self.config.keyed_groups.len()
    }

    pub fn apply(&self) -> Result<(usize, usize), String> {
        let data = apply_constructed(self.data.clone(), &self.config).map_err(reason)?;
        Ok((data.hosts.len(), data.groups.len()))
    }
}

pub struct InventoryParseFixture {
    body: String,
}

impl InventoryParseFixture {
    pub fn new(hosts: usize, vars: usize) -> Self {
        Self {
            body: ini_body(hosts, vars),
        }
    }

    pub fn parse(&self) -> (usize, usize) {
        let data = parse_inventory(&self.body);
        (data.hosts.len(), data.groups.len())
    }
}

pub struct HostPageFixture {
    body: String,
    data: InventoryData,
}

impl HostPageFixture {
    pub fn new(hosts: usize, vars: usize) -> Self {
        let body = ini_body(hosts, vars);
        let data = parse_inventory(&body);
        Self { body, data }
    }

    pub fn page(&self) -> usize {
        inventory_host_page_blocking(&self.data, "", "", 1, 50)
    }

    pub fn parse_and_page(&self) -> usize {
        let data = parse_inventory(&self.body);
        inventory_host_page_blocking(&data, "", "", 1, 50)
    }
}

fn seed_team(backend: &SqliteBackend, team: &str) -> Result<(), String> {
    backend
        .insert_organization("org-bench", "Bench", "")
        .map_err(reason)?;
    backend
        .insert_team(team, "org-bench", "Bench", "", None)
        .map_err(reason)
}

pub struct InventoryListFixture {
    backend: SqliteBackend,
    team: String,
}

impl InventoryListFixture {
    pub fn new(inventories: usize, hosts: usize) -> Result<Self, String> {
        let backend = SqliteBackend::in_memory().map_err(reason)?;
        let team = "team-bench".to_string();
        seed_team(&backend, &team)?;
        let body = ini_body(hosts, 2);
        for index in 0..inventories {
            let item = Inventory {
                id: format!("inventory-{index:05}"),
                team_id: team.clone(),
                name: format!("Inventory {index}"),
                body: body.clone(),
                created_at: "2025-01-01T00:00:00Z".to_string(),
                source_kind: "static".to_string(),
                source_json: "{}".to_string(),
                credential_id: None,
                last_sync_at: String::new(),
                last_sync_status: String::new(),
                last_sync_by: String::new(),
                vars_json: "[]".to_string(),
                admin_saved: false,
            };
            backend
                .insert_inventory(&item, &[], false)
                .map_err(reason)?;
        }
        Ok(Self { backend, team })
    }

    pub fn summary(&self) -> Result<usize, String> {
        let cache = InventoryCache::default();
        let items = self.backend.list_inventories(&self.team).map_err(reason)?;
        for item in &items {
            inventory_summary_blocking(&self.backend, &cache, item).map_err(reason)?;
        }
        Ok(items.len())
    }
}

fn job(index: usize, team: &str, status: &str, finished_at: Option<&str>) -> Job {
    Job {
        id: format!("job-{index:06}"),
        team_id: team.to_string(),
        template_id: None,
        workflow_job_id: None,
        workflow_node_id: None,
        name: format!("Job {index}"),
        tool: "ansible".to_string(),
        status: status.to_string(),
        extra_vars: "{}".to_string(),
        launched_by: "bench".to_string(),
        trigger: "manual".to_string(),
        started_at: Some("2025-01-01T00:00:00Z".to_string()),
        finished_at: finished_at.map(str::to_string),
        created_at: format!("2025-01-01T00:00:00.{:06}Z", index % 1_000_000),
        parameters: "{}".to_string(),
        failed_hosts: "[]".to_string(),
    }
}

pub struct JobListFixture {
    backend: SqliteBackend,
    team: String,
    query: JobQuery,
}

impl JobListFixture {
    pub fn new(jobs: usize) -> Result<Self, String> {
        let backend = SqliteBackend::in_memory().map_err(reason)?;
        let team = "team-bench".to_string();
        for index in 0..jobs {
            backend
                .insert_job(&job(index, &team, "running", None))
                .map_err(reason)?;
        }
        Ok(Self {
            backend,
            team,
            query: JobQuery {
                limit: 50,
                ..JobQuery::default()
            },
        })
    }

    pub fn list(&self) -> Result<(usize, i64), String> {
        self.backend
            .list_jobs(&self.team, &self.query)
            .map(|(items, total)| (items.len(), total))
            .map_err(reason)
    }
}

pub struct EventFixture {
    backend: SqliteBackend,
    job: String,
}

impl EventFixture {
    pub fn new(events: usize) -> Result<Self, String> {
        let backend = SqliteBackend::in_memory().map_err(reason)?;
        let team = "team-bench".to_string();
        let job = job(0, &team, "running", None);
        backend.insert_job(&job).map_err(reason)?;
        let lines: Vec<String> = (0..events)
            .map(|index| format!("line {index}: ok=1 changed=0 host=host-{index:05}"))
            .collect();
        for chunk in lines.chunks(500) {
            let batch: Vec<NewEvent<'_>> = chunk
                .iter()
                .map(|line| NewEvent {
                    stream: "stdout",
                    line: line.as_str(),
                })
                .collect();
            backend.insert_events(&job.id, &batch).map_err(reason)?;
        }
        Ok(Self {
            backend,
            job: job.id,
        })
    }

    pub fn page(&self) -> Result<usize, String> {
        events_for_page(&self.backend, &self.job)
            .map(|events| events.len())
            .map_err(reason)
    }

    pub fn output(&self) -> Result<usize, String> {
        render_job_output(&self.backend, &self.job)
            .map(|text| text.len())
            .map_err(reason)
    }
}

pub struct ActivityFixture {
    backend: SqliteBackend,
    team: String,
    next: usize,
}

impl ActivityFixture {
    pub fn new(rows: usize) -> Result<Self, String> {
        let backend = SqliteBackend::in_memory().map_err(reason)?;
        let mut fixture = Self {
            backend,
            team: "team-bench".to_string(),
            next: 0,
        };
        for _ in 0..rows {
            fixture.insert_one()?;
        }
        Ok(fixture)
    }

    pub fn insert_one(&mut self) -> Result<(), String> {
        let index = self.next;
        self.next = self.next.saturating_add(1);
        let item = Activity {
            id: format!("activity-{index:07}"),
            team_id: self.team.clone(),
            actor: "bench".to_string(),
            action: "launch".to_string(),
            object_type: "job".to_string(),
            object_id: format!("job-{index:06}"),
            object_name: format!("Job {index}"),
            result: "ok".to_string(),
            created_at: format!("2025-01-01T00:00:00.{:06}Z", index % 1_000_000),
        };
        self.backend.insert_activity(&item).map_err(reason)
    }

    pub fn count(&self) -> Result<i64, String> {
        self.backend
            .list_activity(&self.team, &Default::default())
            .map(|(_, total)| total)
            .map_err(reason)
    }

    pub fn prune(&self, keep: i64) -> Result<(), String> {
        self.backend
            .prune_activity(&self.team, keep)
            .map_err(reason)
    }
}

pub struct LogFixture {
    backend: SqliteBackend,
    cutoff: String,
}

impl LogFixture {
    pub fn new(jobs: usize, events: usize) -> Result<Self, String> {
        let backend = SqliteBackend::in_memory().map_err(reason)?;
        let team = "team-bench".to_string();
        let cutoff = "2025-06-01T00:00:00Z".to_string();
        for index in 0..jobs {
            let item = job(index, &team, "successful", Some("2025-01-01T00:00:00Z"));
            backend.insert_job(&item).map_err(reason)?;
            let lines: Vec<String> = (0..events)
                .map(|event| format!("log {event} of job {index}"))
                .collect();
            for chunk in lines.chunks(500) {
                let batch: Vec<NewEvent<'_>> = chunk
                    .iter()
                    .map(|line| NewEvent {
                        stream: "stdout",
                        line: line.as_str(),
                    })
                    .collect();
                backend.insert_events(&item.id, &batch).map_err(reason)?;
            }
        }
        Ok(Self { backend, cutoff })
    }

    pub fn prune(&self, limit: i64) -> Result<(usize, usize), String> {
        self.backend
            .prune_job_logs(&self.cutoff, limit)
            .map(|pruned| (pruned.job_ids.len(), pruned.events))
            .map_err(reason)
    }
}

pub fn build_cache(root: &Path, teams: usize, files: usize) -> Result<(), String> {
    for team in 0..teams {
        let base = root.join("cache").join(format!("team-{team}"));
        for file in 0..files {
            let dir = if file % 2 == 0 {
                base.join("collections")
                    .join("ansible_collections")
                    .join(format!("ns{}", file % 8))
                    .join(format!("col{}", file % 16))
            } else {
                base.join("roles").join(format!("role{}", file % 32))
            };
            fs::create_dir_all(&dir).map_err(reason)?;
            fs::write(dir.join(format!("file-{file}")), b"cache").map_err(reason)?;
        }
        fs::create_dir_all(base.join("tofu")).map_err(reason)?;
    }
    Ok(())
}

pub fn cache_total(root: &Path, team: &str) -> u64 {
    let totals = cacheinfo::team_cache_totals(root, team);
    totals
        .collections_bytes
        .saturating_add(totals.roles_bytes)
        .saturating_add(totals.tofu_bytes)
}
