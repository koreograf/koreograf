use std::collections::HashSet;

use rusqlite::{params, Connection};
use uuid::Uuid;

use crate::db::{Project, Template, TemplateGroup, TemplateGroupDraft};
use crate::error::{ApiError, AppResult};
use crate::http::require_name;
use crate::store::sql::{self, SqlRow};

use super::service::template_group_position;

pub(crate) const INSERT_PROJECT: &str = "INSERT INTO projects (
        id, team_id, organization_id, name, source_type, source, revision, credential_id,
        created_at, admin_saved
     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
pub(crate) const LIST_PROJECTS: &str =
    "SELECT p.id, p.team_id, COALESCE(p.organization_id, ''), COALESCE(o.name, ''), \
     p.name, p.source_type, p.source, p.revision, p.credential_id, p.created_at, p.admin_saved, \
     p.last_sync_at, p.last_sync_commit, p.last_sync_status, p.last_sync_by
     FROM projects p
     JOIN teams t ON t.id = ?1
     LEFT JOIN organizations o ON o.id = p.organization_id
     WHERE p.organization_id = t.organization_id
       AND (
         NOT EXISTS (SELECT 1 FROM project_teams pt WHERE pt.project_id = p.id)
         OR EXISTS (
           SELECT 1 FROM project_teams pt WHERE pt.project_id = p.id AND pt.team_id = t.id
         )
       )
     ORDER BY p.name";
pub(crate) const PROJECT_BY_ID: &str =
    "SELECT p.id, p.team_id, COALESCE(p.organization_id, ''), COALESCE(o.name, ''), \
     p.name, p.source_type, p.source, p.revision, p.credential_id, p.created_at, p.admin_saved, \
     p.last_sync_at, p.last_sync_commit, p.last_sync_status, p.last_sync_by
     FROM projects p
     LEFT JOIN organizations o ON o.id = p.organization_id WHERE p.id = ?1";
pub(crate) const PROJECT_VISIBLE: &str = "SELECT 1 FROM projects p
     JOIN teams t ON t.id = ?2
     WHERE p.id = ?1 AND p.organization_id = t.organization_id
       AND (
         NOT EXISTS (SELECT 1 FROM project_teams pt WHERE pt.project_id = p.id)
         OR EXISTS (
           SELECT 1 FROM project_teams pt WHERE pt.project_id = p.id AND pt.team_id = t.id
         )
       )";
pub(crate) const DELETE_PROJECT: &str = "DELETE FROM projects
     WHERE id = ?1
       AND EXISTS (
         SELECT 1 FROM teams t
         WHERE t.id = ?2 AND t.organization_id = projects.organization_id
           AND (
             NOT EXISTS (SELECT 1 FROM project_teams pt WHERE pt.project_id = projects.id)
             OR EXISTS (
               SELECT 1 FROM project_teams pt
               WHERE pt.project_id = projects.id AND pt.team_id = t.id
             )
           )
       )";
pub(crate) const PROJECT_TEAM_IDS: &str =
    "SELECT team_id FROM project_teams WHERE project_id = ?1 ORDER BY team_id";
pub(crate) const DELETE_PROJECT_TEAMS: &str = "DELETE FROM project_teams WHERE project_id = ?1";
pub(crate) const INSERT_PROJECT_TEAM: &str =
    "INSERT INTO project_teams (project_id, team_id) VALUES (?1, ?2)";
pub(crate) const SET_PROJECT_ORGANIZATION: &str =
    "UPDATE projects SET organization_id = ?2 WHERE id = ?1";
pub(crate) const SET_PROJECT_DETAILS: &str =
    "UPDATE projects SET name = ?2, source_type = ?3, source = ?4, revision = ?5 WHERE id = ?1";
pub(crate) const SET_PROJECT_CREDENTIAL: &str =
    "UPDATE projects SET credential_id = ?2 WHERE id = ?1";
pub(crate) const SET_PROJECT_SYNC_SUCCESS: &str =
    "UPDATE projects SET last_sync_at = ?2, last_sync_commit = ?3, last_sync_status = 'success',
     last_sync_by = ?4 WHERE id = ?1";
pub(crate) const SET_PROJECT_SYNC_FAILED: &str =
    "UPDATE projects SET last_sync_status = 'failed', last_sync_by = ?2 WHERE id = ?1";
pub(crate) const SET_PROJECT_ADMIN_SAVED: &str =
    "UPDATE projects SET admin_saved = ?2 WHERE id = ?1";

pub(crate) fn insert_project(c: &Connection, project: &Project) -> AppResult<()> {
    c.execute(
        INSERT_PROJECT,
        params![
            project.id,
            project.team_id,
            project.organization_id,
            project.name,
            project.source_type,
            project.source,
            project.revision,
            project.credential_id,
            project.created_at,
            project.admin_saved as i64
        ],
    )?;
    replace_project_teams(c, &project.id, &project.team_ids)
}

pub(crate) fn list_projects(c: &Connection, team_id: &str) -> AppResult<Vec<Project>> {
    let mut projects = sql::sqlite_all(c, LIST_PROJECTS, [team_id], |row| row_project(row))?;
    for project in &mut projects {
        project.team_ids = project_team_ids(c, &project.id)?;
    }
    Ok(projects)
}

pub(crate) fn project(c: &Connection, id: &str) -> AppResult<Option<Project>> {
    let mut found = sql::sqlite_opt(c, PROJECT_BY_ID, [id], |row| row_project(row))?;
    if let Some(project) = &mut found {
        project.team_ids = project_team_ids(c, &project.id)?;
    }
    Ok(found)
}

pub(crate) fn project_visible(c: &Connection, id: &str, team_id: &str) -> AppResult<bool> {
    let found = sql::sqlite_opt(c, PROJECT_VISIBLE, params![id, team_id], |row| {
        SqlRow::get::<i64>(row, 0)
    })?;
    Ok(found.is_some())
}

pub(crate) fn project_team_ids(c: &Connection, project_id: &str) -> AppResult<Vec<String>> {
    sql::sqlite_all(c, PROJECT_TEAM_IDS, [project_id], |row| SqlRow::get(row, 0))
}

pub(crate) fn replace_project_teams(
    c: &Connection,
    project_id: &str,
    team_ids: &[String],
) -> AppResult<()> {
    // SQL savepoint: `seed` already holds a transaction, and `Connection::savepoint` needs `&mut`.
    c.execute("SAVEPOINT koreograf_project_teams", [])?;
    let result = write_project_teams(c, project_id, team_ids);
    if result.is_ok() {
        c.execute("RELEASE koreograf_project_teams", [])?;
    } else {
        let _ = c.execute("ROLLBACK TO koreograf_project_teams", []);
        let _ = c.execute("RELEASE koreograf_project_teams", []);
    }
    result
}

fn write_project_teams(c: &Connection, project_id: &str, team_ids: &[String]) -> AppResult<()> {
    c.execute(DELETE_PROJECT_TEAMS, [project_id])?;
    let mut seen = std::collections::BTreeSet::new();
    for team_id in team_ids {
        if !seen.insert(team_id.as_str()) {
            continue;
        }
        c.execute(INSERT_PROJECT_TEAM, params![project_id, team_id])?;
    }
    Ok(())
}

pub(crate) fn set_project_organization(
    c: &Connection,
    id: &str,
    organization_id: &str,
) -> AppResult<()> {
    let changed = c.execute(SET_PROJECT_ORGANIZATION, params![id, organization_id])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn set_project_details(
    c: &Connection,
    id: &str,
    name: &str,
    source_type: &str,
    source: &str,
    revision: &str,
) -> AppResult<()> {
    let changed = c.execute(
        SET_PROJECT_DETAILS,
        params![id, name, source_type, source, revision],
    )?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn set_project_credential(
    c: &Connection,
    id: &str,
    credential_id: Option<&str>,
) -> AppResult<()> {
    let changed = c.execute(SET_PROJECT_CREDENTIAL, params![id, credential_id])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn set_project_sync_success(
    c: &Connection,
    id: &str,
    at: &str,
    commit: &str,
    by: &str,
) -> AppResult<()> {
    let changed = c.execute(SET_PROJECT_SYNC_SUCCESS, params![id, at, commit, by])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn set_project_sync_failed(c: &Connection, id: &str, by: &str) -> AppResult<()> {
    let changed = c.execute(SET_PROJECT_SYNC_FAILED, params![id, by])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn set_project_admin_saved(
    c: &Connection,
    id: &str,
    admin_saved: bool,
) -> AppResult<()> {
    let changed = c.execute(SET_PROJECT_ADMIN_SAVED, params![id, admin_saved as i64])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn delete_project(c: &Connection, id: &str, team_id: &str) -> AppResult<()> {
    let changed = c.execute(DELETE_PROJECT, params![id, team_id])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn row_project<R: SqlRow>(row: &R) -> AppResult<Project> {
    Ok(Project {
        id: row.get(0)?,
        team_id: row.get(1)?,
        organization_id: row.get(2)?,
        organization_name: row.get(3)?,
        name: row.get(4)?,
        source_type: row.get(5)?,
        source: row.get(6)?,
        revision: row.get(7)?,
        credential_id: row.get(8)?,
        created_at: row.get(9)?,
        team_ids: Vec::new(),
        admin_saved: row.get(10)?,
        last_sync_at: row.get(11)?,
        last_sync_commit: row.get(12)?,
        last_sync_status: row.get(13)?,
        last_sync_by: row.get(14)?,
    })
}

pub(crate) async fn postgres_project_team_ids<C>(
    client: &C,
    project_id: &str,
) -> AppResult<Vec<String>>
where
    C: deadpool_postgres::GenericClient,
{
    let rows = client
        .query(&sql::postgres(PROJECT_TEAM_IDS), &[&project_id])
        .await?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

pub(crate) async fn postgres_write_project_teams<C>(
    client: &C,
    project_id: &str,
    team_ids: &[String],
) -> AppResult<()>
where
    C: deadpool_postgres::GenericClient,
{
    client
        .execute(&sql::postgres(DELETE_PROJECT_TEAMS), &[&project_id])
        .await?;
    let mut seen = std::collections::BTreeSet::new();
    for team_id in team_ids {
        if !seen.insert(team_id.as_str()) {
            continue;
        }
        client
            .execute(
                &sql::postgres(INSERT_PROJECT_TEAM),
                &[&project_id, &team_id],
            )
            .await?;
    }
    Ok(())
}

pub(crate) const INSERT_TEMPLATE: &str = "INSERT INTO templates (
        id, team_id, name, description, tool, project_id, inventory_id, credential_id,
        environment_id, no_environment, entrypoint, extra_vars, spec, created_at, update_on_launch,
        admin_saved, prompt_on_launch, prompt_fields, group_id, fact_cache, notify_recipients,
        notify_events
     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)";
pub(crate) const UPDATE_TEMPLATE: &str =
    "UPDATE templates SET name = ?3, description = ?4, tool = ?5, project_id = ?6,
        inventory_id = ?7, credential_id = ?8, environment_id = ?9, no_environment = ?10,
        entrypoint = ?11, extra_vars = ?12, spec = ?13, update_on_launch = ?14,
        admin_saved = ?15, prompt_on_launch = ?16, prompt_fields = ?17, group_id = ?18,
        fact_cache = ?19, notify_recipients = ?20, notify_events = ?21
     WHERE id = ?1 AND team_id = ?2";
pub(crate) const LIST_TEMPLATES: &str =
    "SELECT id, team_id, name, description, tool, project_id, inventory_id, credential_id,
        environment_id, no_environment, entrypoint, extra_vars, spec, created_at, update_on_launch,
        admin_saved, prompt_on_launch, prompt_fields, group_id, fact_cache,
        notify_recipients, notify_events
     FROM templates WHERE team_id = ?1 ORDER BY name";
pub(crate) const TEMPLATE_BY_ID: &str =
    "SELECT id, team_id, name, description, tool, project_id, inventory_id, credential_id,
        environment_id, no_environment, entrypoint, extra_vars, spec, created_at, update_on_launch,
        admin_saved, prompt_on_launch, prompt_fields, group_id, fact_cache,
        notify_recipients, notify_events
     FROM templates WHERE id = ?1";
pub(crate) const DELETE_TEMPLATE: &str = "DELETE FROM templates WHERE id = ?1 AND team_id = ?2";
pub(crate) const WORKFLOW_GRAPHS: &str = "SELECT name, graph FROM workflows WHERE team_id = ?1";
pub(crate) const DELETE_TEMPLATE_SCHEDULES: &str =
    "DELETE FROM schedules WHERE target_kind = 'template' AND target_id = ?1";
pub(crate) const TEMPLATE_CREDENTIAL_IDS: &str = "SELECT credential_id FROM template_credentials
     WHERE template_id = ?1 ORDER BY position, credential_id";
pub(crate) const LIST_TEMPLATE_CREDENTIAL_LINKS: &str = "SELECT tc.template_id, tc.credential_id
     FROM template_credentials tc
     JOIN templates t ON t.id = tc.template_id
     WHERE t.team_id = ?1
     ORDER BY tc.template_id, tc.position, tc.credential_id";
pub(crate) const DELETE_TEMPLATE_CREDENTIALS: &str =
    "DELETE FROM template_credentials WHERE template_id = ?1";
pub(crate) const INSERT_TEMPLATE_CREDENTIAL: &str =
    "INSERT INTO template_credentials (template_id, credential_id, position)
     VALUES (?1, ?2, ?3)";
pub(crate) const INSERT_TEMPLATE_GROUP: &str =
    "INSERT INTO template_groups (id, team_id, name, position) VALUES (?1, ?2, ?3, ?4)";
pub(crate) const UPDATE_TEMPLATE_GROUP: &str =
    "UPDATE template_groups SET name = ?3, position = ?4 WHERE id = ?1 AND team_id = ?2";
pub(crate) const UPDATE_TEMPLATE_GROUP_POSITION: &str =
    "UPDATE template_groups SET position = ?3 WHERE id = ?1 AND team_id = ?2";
pub(crate) const LIST_TEMPLATE_GROUPS: &str =
    "SELECT id, team_id, name, position FROM template_groups WHERE team_id = ?1
     ORDER BY position, name";
pub(crate) const TEMPLATE_GROUP_BY_ID: &str =
    "SELECT id, team_id, name, position FROM template_groups WHERE id = ?1";
pub(crate) const DELETE_TEMPLATE_GROUP: &str =
    "DELETE FROM template_groups WHERE id = ?1 AND team_id = ?2";

pub(crate) fn insert_template(c: &Connection, item: &Template) -> AppResult<()> {
    c.execute(
        INSERT_TEMPLATE,
        params![
            item.id,
            item.team_id,
            item.name,
            item.description,
            item.tool,
            item.project_id,
            item.inventory_id,
            item.credential_id,
            item.environment_id,
            item.no_environment as i64,
            item.entrypoint,
            item.extra_vars,
            item.spec,
            item.created_at,
            item.update_on_launch as i64,
            item.admin_saved as i64,
            item.prompt_on_launch as i64,
            item.prompt_fields,
            item.group_id,
            item.fact_cache as i64,
            item.notify_recipients,
            item.notify_events
        ],
    )?;
    Ok(())
}

pub(crate) fn update_template(c: &Connection, item: &Template) -> AppResult<()> {
    let changed = c.execute(
        UPDATE_TEMPLATE,
        params![
            item.id,
            item.team_id,
            item.name,
            item.description,
            item.tool,
            item.project_id,
            item.inventory_id,
            item.credential_id,
            item.environment_id,
            item.no_environment as i64,
            item.entrypoint,
            item.extra_vars,
            item.spec,
            item.update_on_launch as i64,
            item.admin_saved as i64,
            item.prompt_on_launch as i64,
            item.prompt_fields,
            item.group_id,
            item.fact_cache as i64,
            item.notify_recipients,
            item.notify_events
        ],
    )?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn list_templates(c: &Connection, team_id: &str) -> AppResult<Vec<Template>> {
    sql::sqlite_all(c, LIST_TEMPLATES, [team_id], |row| row_template(row))
}

pub(crate) fn template(c: &Connection, id: &str) -> AppResult<Option<Template>> {
    sql::sqlite_opt(c, TEMPLATE_BY_ID, [id], |row| row_template(row))
}

pub(crate) fn delete_template(c: &Connection, id: &str, team_id: &str) -> AppResult<()> {
    let changed = c.execute(DELETE_TEMPLATE, params![id, team_id])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    c.execute(DELETE_TEMPLATE_SCHEDULES, [id])?;
    Ok(())
}

pub(crate) fn workflows_using_template(
    c: &Connection,
    template_id: &str,
    team_id: &str,
) -> AppResult<Vec<String>> {
    let rows = sql::sqlite_all(c, WORKFLOW_GRAPHS, [team_id], |row| {
        Ok((
            SqlRow::get::<String>(row, 0)?,
            SqlRow::get::<String>(row, 1)?,
        ))
    })?;
    let mut names = Vec::new();
    for (name, graph) in rows {
        if workflow_references_template(&graph, template_id) {
            names.push(name);
        }
    }
    Ok(names)
}

pub(crate) fn workflow_references_template(graph: &str, template_id: &str) -> bool {
    match serde_json::from_str::<crate::features::workflows::Graph>(graph) {
        Ok(graph) => graph
            .nodes
            .iter()
            .any(|node| node.template_id == template_id),
        Err(_) => true,
    }
}

pub(crate) fn workflows_using_credential(
    c: &Connection,
    credential_id: &str,
    team_id: &str,
) -> AppResult<Vec<String>> {
    let rows = sql::sqlite_all(c, WORKFLOW_GRAPHS, [team_id], |row| {
        Ok((
            SqlRow::get::<String>(row, 0)?,
            SqlRow::get::<String>(row, 1)?,
        ))
    })?;
    let mut names = Vec::new();
    for (name, graph) in rows {
        if workflow_references_credential(&graph, credential_id) {
            names.push(name);
        }
    }
    Ok(names)
}

pub(crate) fn workflow_references_credential(graph: &str, credential_id: &str) -> bool {
    match serde_json::from_str::<crate::features::workflows::Graph>(graph) {
        Ok(graph) => graph
            .nodes
            .iter()
            .any(|node| node.overrides.credential_id.as_deref() == Some(credential_id)),
        Err(_) => true,
    }
}

pub(crate) fn template_credential_ids(c: &Connection, template_id: &str) -> AppResult<Vec<String>> {
    sql::sqlite_all(c, TEMPLATE_CREDENTIAL_IDS, [template_id], |row| {
        SqlRow::get(row, 0)
    })
}

pub(crate) fn list_template_credential_links(
    c: &Connection,
    team_id: &str,
) -> AppResult<Vec<(String, String)>> {
    sql::sqlite_all(c, LIST_TEMPLATE_CREDENTIAL_LINKS, [team_id], |row| {
        Ok((
            SqlRow::get::<String>(row, 0)?,
            SqlRow::get::<String>(row, 1)?,
        ))
    })
}

pub(crate) fn save_template_credentials(
    c: &Connection,
    template_id: &str,
    ids: &[String],
) -> AppResult<()> {
    c.execute(DELETE_TEMPLATE_CREDENTIALS, [template_id])?;
    for (position, id) in ids.iter().enumerate() {
        c.execute(
            INSERT_TEMPLATE_CREDENTIAL,
            params![template_id, id, position as i64],
        )?;
    }
    Ok(())
}

pub(crate) fn insert_template_group(c: &Connection, item: &TemplateGroup) -> AppResult<()> {
    let position = template_group_position(item.position)?;
    let insert = |c: &Connection| -> AppResult<()> {
        c.execute(
            INSERT_TEMPLATE_GROUP,
            params![item.id, item.team_id, item.name, position],
        )?;
        Ok(())
    };
    if c.is_autocommit() {
        let tx = c.unchecked_transaction()?;
        displace_template_group(&tx, &item.team_id, i64::from(position))?;
        insert(&tx)?;
        tx.commit()?;
    } else {
        displace_template_group(c, &item.team_id, i64::from(position))?;
        insert(c)?;
    }
    Ok(())
}

fn free_template_group_position(c: &Connection, team_id: &str) -> AppResult<i32> {
    let used: HashSet<i64> = list_template_groups(c, team_id)?
        .iter()
        .map(|group| group.position)
        .collect();
    let mut candidate = 0i64;
    while used.contains(&candidate) {
        candidate = candidate.saturating_add(1);
    }
    template_group_position(candidate)
}

fn displace_template_group(c: &Connection, team_id: &str, position: i64) -> AppResult<()> {
    if let Some(group) = list_template_groups(c, team_id)?
        .into_iter()
        .find(|group| group.position == position)
    {
        let free = free_template_group_position(c, team_id)?;
        c.execute(
            UPDATE_TEMPLATE_GROUP_POSITION,
            params![group.id, group.team_id, free],
        )?;
    }
    Ok(())
}

pub(crate) fn update_template_group(c: &Connection, item: &TemplateGroup) -> AppResult<()> {
    let position = template_group_position(item.position)?;
    let existing = template_group(c, &item.id)?.ok_or(ApiError::NotFound)?;
    if existing.team_id != item.team_id {
        return Err(ApiError::NotFound);
    }
    let tx = c.unchecked_transaction()?;
    if existing.position != i64::from(position) {
        tx.execute(
            UPDATE_TEMPLATE_GROUP_POSITION,
            params![item.id, item.team_id, -1i32],
        )?;
        displace_template_group(&tx, &item.team_id, i64::from(position))?;
    }
    let changed = tx.execute(
        UPDATE_TEMPLATE_GROUP,
        params![item.id, item.team_id, item.name, position],
    )?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn list_template_groups(c: &Connection, team_id: &str) -> AppResult<Vec<TemplateGroup>> {
    sql::sqlite_all(c, LIST_TEMPLATE_GROUPS, [team_id], |row| {
        row_template_group(row)
    })
}

pub(crate) fn template_group(c: &Connection, id: &str) -> AppResult<Option<TemplateGroup>> {
    sql::sqlite_opt(c, TEMPLATE_GROUP_BY_ID, [id], |row| row_template_group(row))
}

pub(crate) fn delete_template_group(c: &Connection, id: &str, team_id: &str) -> AppResult<()> {
    let changed = c.execute(DELETE_TEMPLATE_GROUP, params![id, team_id])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn replace_template_groups(
    c: &Connection,
    team_id: &str,
    items: &[TemplateGroupDraft],
) -> AppResult<Vec<TemplateGroup>> {
    let existing = list_template_groups(c, team_id)?;
    let existing_ids: HashSet<String> = existing.iter().map(|group| group.id.clone()).collect();
    let mut names = HashSet::new();
    for item in items {
        if !names.insert(require_name(&item.name)?) {
            return Err(ApiError::bad("that_name_is_already_used_in_this_team"));
        }
    }
    let keep: HashSet<&str> = items
        .iter()
        .filter_map(|item| item.id.as_deref())
        .filter(|id| existing_ids.contains(*id))
        .collect();
    for group in &existing {
        if !keep.contains(group.id.as_str()) {
            delete_template_group(c, &group.id, team_id)?;
        }
    }
    for (index, item) in items.iter().enumerate() {
        if let Some(id) = item.id.as_deref() {
            if existing_ids.contains(id) {
                let temp = format!("__koreograf_tmp_{index}_{}", Uuid::new_v4());
                let temp_position = -i32::try_from(index).unwrap_or(i32::MAX) - 1;
                c.execute(
                    UPDATE_TEMPLATE_GROUP,
                    params![id, team_id, temp, temp_position],
                )?;
            }
        }
    }
    let mut position = 0i64;
    for item in items {
        let name = require_name(&item.name)?;
        let stored = template_group_position(position)?;
        match item.id.as_deref() {
            Some(id) if existing_ids.contains(id) => {
                c.execute(UPDATE_TEMPLATE_GROUP, params![id, team_id, name, stored])?;
            }
            Some(_) => continue,
            None => {
                insert_template_group(
                    c,
                    &TemplateGroup {
                        id: Uuid::new_v4().to_string(),
                        team_id: team_id.to_string(),
                        name,
                        position,
                    },
                )?;
            }
        }
        position += 1;
    }
    let groups = list_template_groups(c, team_id)?;
    debug_assert!(groups.iter().enumerate().all(|(index, group)| {
        i64::try_from(index).is_ok_and(|position| position == group.position)
    }));
    Ok(groups)
}

pub(crate) fn row_template_group<R: SqlRow>(row: &R) -> AppResult<TemplateGroup> {
    Ok(TemplateGroup {
        id: row.get(0)?,
        team_id: row.get(1)?,
        name: row.get(2)?,
        position: i64::from(row.get::<i32>(3)?),
    })
}

pub(crate) fn row_template<R: SqlRow>(row: &R) -> AppResult<Template> {
    Ok(Template {
        id: row.get(0)?,
        team_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        tool: row.get(4)?,
        project_id: row.get(5)?,
        inventory_id: row.get(6)?,
        credential_id: row.get(7)?,
        environment_id: row.get(8)?,
        no_environment: row.get(9)?,
        entrypoint: row.get(10)?,
        extra_vars: row.get(11)?,
        spec: row.get(12)?,
        created_at: row.get(13)?,
        update_on_launch: row.get(14)?,
        admin_saved: row.get(15)?,
        prompt_on_launch: row.get(16)?,
        prompt_fields: row.get(17)?,
        group_id: row.get(18)?,
        fact_cache: row.get(19)?,
        notify_recipients: row.get(20)?,
        notify_events: row.get(21)?,
    })
}

pub(crate) async fn postgres_write_template_credentials<C>(
    client: &C,
    template_id: &str,
    credential_ids: &[String],
) -> AppResult<()>
where
    C: deadpool_postgres::GenericClient,
{
    client
        .execute(&sql::postgres(DELETE_TEMPLATE_CREDENTIALS), &[&template_id])
        .await?;
    for (position, credential_id) in credential_ids.iter().enumerate() {
        client
            .execute(
                &sql::postgres(INSERT_TEMPLATE_CREDENTIAL),
                &[&template_id, &credential_id, &(position as i32)],
            )
            .await?;
    }
    Ok(())
}
