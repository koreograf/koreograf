use rusqlite::{params, Connection};

use crate::db::{Inventory, InventorySource, InventorySync};
use crate::error::{ApiError, AppResult};
use crate::store::sql::{self, SqlRow};

pub(crate) const INSERT_INVENTORY: &str = "INSERT INTO inventories (
        id, team_id, name, body, created_at, source_kind, source_json, credential_id, admin_saved,
        vars_json
     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
pub(crate) const UPDATE_INVENTORY: &str =
    "UPDATE inventories SET name = ?3, body = ?4 WHERE id = ?1 AND team_id = ?2";
pub(crate) const LIST_INVENTORIES: &str =
    "SELECT id, team_id, name, body, created_at, source_kind, source_json, credential_id, admin_saved,
     last_sync_at, last_sync_status, last_sync_by, vars_json
     FROM inventories WHERE team_id = ?1 ORDER BY name";
pub(crate) const INVENTORY_BY_ID: &str =
    "SELECT id, team_id, name, body, created_at, source_kind, source_json, credential_id, admin_saved,
     last_sync_at, last_sync_status, last_sync_by, vars_json
     FROM inventories WHERE id = ?1";
pub(crate) const COUNT_INVENTORIES: &str = "SELECT COUNT(*) FROM inventories WHERE team_id = ?1";
pub(crate) const FAILED_INVENTORY_SYNCS: &str = "SELECT id, name, source_kind, last_sync_at
     FROM inventories WHERE team_id = ?1 AND last_sync_status = 'failed' ORDER BY name";
pub(crate) const SET_INVENTORY_ADMIN_SAVED: &str =
    "UPDATE inventories SET admin_saved = ?2 WHERE id = ?1";
pub(crate) const SET_INVENTORY_BODY: &str =
    "UPDATE inventories SET body = ?3 WHERE id = ?1 AND team_id = ?2";
pub(crate) const UPDATE_INVENTORY_SUMMARY: &str = "UPDATE inventories
     SET body = ?2, source_kind = ?3, source_json = ?4, credential_id = ?5,
         vars_json = ?6
     WHERE id = ?1";
pub(crate) const SET_INVENTORY_SYNC_SUCCESS: &str = "UPDATE inventories
     SET last_sync_at = ?2, last_sync_status = 'success', last_sync_by = ?3
     WHERE id = ?1";
pub(crate) const SET_INVENTORY_SYNC_FAILED: &str = "UPDATE inventories
     SET last_sync_status = 'failed', last_sync_by = ?2
     WHERE id = ?1";

pub(crate) const INSERT_SOURCE: &str = "INSERT INTO inventory_sources (
        id, inventory_id, name, kind, source_json, credential_id, body, position, created_at,
        vars_json
     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
pub(crate) const LIST_SOURCES: &str =
    "SELECT id, inventory_id, name, kind, source_json, credential_id, body, position, created_at,
     vars_json
     FROM inventory_sources WHERE inventory_id = ?1 ORDER BY position, created_at";
pub(crate) const SOURCE_BY_ID: &str =
    "SELECT id, inventory_id, name, kind, source_json, credential_id, body, position, created_at,
     vars_json
     FROM inventory_sources WHERE id = ?1";
pub(crate) const SET_SOURCE_BODY: &str = "UPDATE inventory_sources SET body = ?2 WHERE id = ?1";
pub(crate) const SET_SOURCE_VARS: &str =
    "UPDATE inventory_sources SET vars_json = ?2 WHERE id = ?1";
pub(crate) const UPDATE_SOURCE: &str = "UPDATE inventory_sources
     SET name = ?2, source_json = ?3, credential_id = ?4, body = ?5, vars_json = ?6
     WHERE id = ?1";
pub(crate) const DELETE_SOURCE: &str =
    "DELETE FROM inventory_sources WHERE id = ?1 AND inventory_id = ?2";

pub(crate) const DELETE_INVENTORY: &str = "DELETE FROM inventories WHERE id = ?1 AND team_id = ?2";
pub(crate) const TEMPLATES_USING_INVENTORY: &str = "SELECT name FROM templates
     WHERE inventory_id = ?1 AND team_id = ?2 ORDER BY name";
pub(crate) const WORKFLOW_GRAPHS: &str = "SELECT name, graph FROM workflows WHERE team_id = ?1";

pub(crate) const LIST_CONSTRUCTED_INPUTS: &str =
    "SELECT input_inventory_id FROM constructed_inventory_inputs
     WHERE inventory_id = ?1 ORDER BY position";
pub(crate) const DELETE_CONSTRUCTED_INPUTS: &str =
    "DELETE FROM constructed_inventory_inputs WHERE inventory_id = ?1";
pub(crate) const INSERT_CONSTRUCTED_INPUT: &str =
    "INSERT INTO constructed_inventory_inputs (inventory_id, input_inventory_id, position)
     VALUES (?1, ?2, ?3)";
pub(crate) const CONSTRUCTED_USING_INVENTORY: &str = "SELECT i.name
     FROM constructed_inventory_inputs c
     JOIN inventories i ON i.id = c.inventory_id
     WHERE c.input_inventory_id = ?1 AND i.team_id = ?2 ORDER BY i.name";

pub(crate) fn insert_inventory(c: &Connection, item: &Inventory) -> AppResult<()> {
    c.execute(
        INSERT_INVENTORY,
        params![
            item.id,
            item.team_id,
            item.name,
            item.body,
            item.created_at,
            item.source_kind,
            item.source_json,
            item.credential_id,
            item.admin_saved as i64,
            item.vars_json
        ],
    )?;
    Ok(())
}

pub(crate) fn update_inventory(
    c: &Connection,
    id: &str,
    team_id: &str,
    name: &str,
    body: &str,
) -> AppResult<()> {
    let changed = c.execute(UPDATE_INVENTORY, params![id, team_id, name, body])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn list_inventories(c: &Connection, team_id: &str) -> AppResult<Vec<Inventory>> {
    sql::sqlite_all(c, LIST_INVENTORIES, [team_id], |row| row_inventory(row))
}

pub(crate) fn inventory(c: &Connection, id: &str) -> AppResult<Option<Inventory>> {
    sql::sqlite_opt(c, INVENTORY_BY_ID, [id], |row| row_inventory(row))
}

pub(crate) fn count_inventories(c: &Connection, team_id: &str) -> AppResult<i64> {
    sql::sqlite_opt(c, COUNT_INVENTORIES, [team_id], |row| SqlRow::get(row, 0))
        .map(|count| count.unwrap_or(0))
}

pub(crate) fn failed_inventory_syncs(
    c: &Connection,
    team_id: &str,
) -> AppResult<Vec<InventorySync>> {
    sql::sqlite_all(c, FAILED_INVENTORY_SYNCS, [team_id], |row| {
        row_inventory_sync(row)
    })
}

pub(crate) fn set_inventory_admin_saved(
    c: &Connection,
    id: &str,
    admin_saved: bool,
) -> AppResult<()> {
    c.execute(SET_INVENTORY_ADMIN_SAVED, params![id, admin_saved as i64])?;
    Ok(())
}

pub(crate) fn set_inventory_body(
    c: &Connection,
    id: &str,
    team_id: &str,
    body: &str,
) -> AppResult<()> {
    let changed = c.execute(SET_INVENTORY_BODY, params![id, team_id, body])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn insert_inventory_source(c: &Connection, item: &InventorySource) -> AppResult<()> {
    c.execute(
        INSERT_SOURCE,
        params![
            item.id,
            item.inventory_id,
            item.name,
            item.kind,
            item.source_json,
            item.credential_id,
            item.body,
            item.position,
            item.created_at,
            item.vars_json
        ],
    )?;
    Ok(())
}

pub(crate) fn list_inventory_sources(
    c: &Connection,
    inventory_id: &str,
) -> AppResult<Vec<InventorySource>> {
    sql::sqlite_all(c, LIST_SOURCES, [inventory_id], |row| {
        row_inventory_source(row)
    })
}

pub(crate) fn inventory_source(c: &Connection, id: &str) -> AppResult<Option<InventorySource>> {
    sql::sqlite_opt(c, SOURCE_BY_ID, [id], |row| row_inventory_source(row))
}

pub(crate) fn set_inventory_source_body(c: &Connection, id: &str, body: &str) -> AppResult<()> {
    c.execute(SET_SOURCE_BODY, params![id, body])?;
    Ok(())
}

pub(crate) fn set_inventory_source_vars(
    c: &Connection,
    id: &str,
    vars_json: &str,
) -> AppResult<()> {
    c.execute(SET_SOURCE_VARS, params![id, vars_json])?;
    Ok(())
}

pub(crate) fn update_inventory_source(
    c: &Connection,
    id: &str,
    name: &str,
    source_json: &str,
    credential_id: Option<&str>,
    body: &str,
    vars_json: &str,
) -> AppResult<()> {
    let changed = c.execute(
        UPDATE_SOURCE,
        params![id, name, source_json, credential_id, body, vars_json],
    )?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn delete_inventory_source(
    c: &Connection,
    id: &str,
    inventory_id: &str,
) -> AppResult<()> {
    let changed = c.execute(DELETE_SOURCE, params![id, inventory_id])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn set_inventory_sync_success(
    c: &Connection,
    id: &str,
    at: &str,
    by: &str,
) -> AppResult<()> {
    let changed = c.execute(SET_INVENTORY_SYNC_SUCCESS, params![id, at, by])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn set_inventory_sync_failed(c: &Connection, id: &str, by: &str) -> AppResult<()> {
    let changed = c.execute(SET_INVENTORY_SYNC_FAILED, params![id, by])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub(crate) fn refresh_inventory_summary(c: &Connection, inventory_id: &str) -> AppResult<()> {
    let sources = list_inventory_sources(c, inventory_id)?;
    let (kind, source_json, credential_id, body, vars_json) = summary(&sources);
    c.execute(
        UPDATE_INVENTORY_SUMMARY,
        params![
            inventory_id,
            body,
            kind,
            source_json,
            credential_id,
            vars_json
        ],
    )?;
    Ok(())
}

pub(crate) fn summary(
    sources: &[InventorySource],
) -> (String, String, Option<String>, String, String) {
    match sources {
        [] => (
            "ini".to_string(),
            "{}".to_string(),
            None,
            String::new(),
            "[]".to_string(),
        ),
        [one] => (
            one.kind.clone(),
            one.source_json.clone(),
            one.credential_id.clone(),
            one.body.clone(),
            one.vars_json.clone(),
        ),
        many => {
            let body = many
                .iter()
                .map(|source| source.body.trim_end_matches(['\n', '\r']))
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            (
                "mixed".to_string(),
                "{}".to_string(),
                None,
                body,
                "[]".to_string(),
            )
        }
    }
}

pub(crate) fn templates_using_inventory(
    c: &Connection,
    inventory_id: &str,
    team_id: &str,
) -> AppResult<Vec<String>> {
    sql::sqlite_all(
        c,
        TEMPLATES_USING_INVENTORY,
        params![inventory_id, team_id],
        |row| SqlRow::get(row, 0),
    )
}

pub(crate) fn workflows_using_inventory(
    c: &Connection,
    inventory_id: &str,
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
        if workflow_references_inventory(&graph, inventory_id) {
            names.push(name);
        }
    }
    Ok(names)
}

pub(crate) fn workflow_references_inventory(graph: &str, inventory_id: &str) -> bool {
    match serde_json::from_str::<crate::features::workflows::Graph>(graph) {
        Ok(graph) => graph
            .nodes
            .iter()
            .any(|node| node.overrides.inventory_id.as_deref() == Some(inventory_id)),
        Err(_) => true,
    }
}

pub(crate) fn constructed_inputs(c: &Connection, inventory_id: &str) -> AppResult<Vec<String>> {
    sql::sqlite_all(c, LIST_CONSTRUCTED_INPUTS, [inventory_id], |row| {
        SqlRow::get(row, 0)
    })
}

pub(crate) fn set_constructed_inputs(
    c: &Connection,
    inventory_id: &str,
    input_ids: &[String],
) -> AppResult<()> {
    c.execute(DELETE_CONSTRUCTED_INPUTS, [inventory_id])?;
    for (position, input_id) in input_ids.iter().enumerate() {
        let position = i64::try_from(position).unwrap_or(i64::MAX);
        c.execute(
            INSERT_CONSTRUCTED_INPUT,
            params![inventory_id, input_id, position],
        )?;
    }
    Ok(())
}

pub(crate) fn constructed_using_inventory(
    c: &Connection,
    inventory_id: &str,
    team_id: &str,
) -> AppResult<Vec<String>> {
    sql::sqlite_all(
        c,
        CONSTRUCTED_USING_INVENTORY,
        params![inventory_id, team_id],
        |row| SqlRow::get(row, 0),
    )
}

pub(crate) fn delete_inventory(c: &mut Connection, id: &str, team_id: &str) -> AppResult<()> {
    let tx = c.transaction()?;
    let changed = tx.execute(DELETE_INVENTORY, params![id, team_id])?;
    if changed == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn row_inventory<R: SqlRow>(row: &R) -> AppResult<Inventory> {
    Ok(Inventory {
        id: row.get(0)?,
        team_id: row.get(1)?,
        name: row.get(2)?,
        body: row.get(3)?,
        created_at: row.get(4)?,
        source_kind: row.get(5)?,
        source_json: row.get(6)?,
        credential_id: row.get(7)?,
        admin_saved: row.get(8)?,
        last_sync_at: row.get(9)?,
        last_sync_status: row.get(10)?,
        last_sync_by: row.get(11)?,
        vars_json: row.get(12)?,
    })
}

pub(crate) fn row_inventory_sync<R: SqlRow>(row: &R) -> AppResult<InventorySync> {
    Ok(InventorySync {
        id: row.get(0)?,
        name: row.get(1)?,
        source_kind: row.get(2)?,
        last_sync_at: row.get(3)?,
    })
}

pub(crate) fn row_inventory_source<R: SqlRow>(row: &R) -> AppResult<InventorySource> {
    Ok(InventorySource {
        id: row.get(0)?,
        inventory_id: row.get(1)?,
        name: row.get(2)?,
        kind: row.get(3)?,
        source_json: row.get(4)?,
        credential_id: row.get(5)?,
        body: row.get(6)?,
        position: i64::from(row.get::<i32>(7)?),
        created_at: row.get(8)?,
        vars_json: row.get(9)?,
    })
}

pub(crate) async fn postgres_insert_source<C>(client: &C, source: &InventorySource) -> AppResult<()>
where
    C: deadpool_postgres::GenericClient,
{
    client
        .execute(
            &sql::postgres(INSERT_SOURCE),
            &[
                &source.id,
                &source.inventory_id,
                &source.name,
                &source.kind,
                &source.source_json,
                &source.credential_id,
                &source.body,
                &(source.position as i32),
                &source.created_at,
                &source.vars_json,
            ],
        )
        .await?;
    Ok(())
}

pub(crate) async fn postgres_constructed_inputs<C>(
    client: &C,
    inventory_id: &str,
) -> AppResult<Vec<String>>
where
    C: deadpool_postgres::GenericClient,
{
    let rows = client
        .query(&sql::postgres(LIST_CONSTRUCTED_INPUTS), &[&inventory_id])
        .await?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

pub(crate) async fn postgres_set_constructed_inputs<C>(
    client: &C,
    inventory_id: &str,
    input_ids: &[String],
) -> AppResult<()>
where
    C: deadpool_postgres::GenericClient,
{
    client
        .execute(&sql::postgres(DELETE_CONSTRUCTED_INPUTS), &[&inventory_id])
        .await?;
    for (position, input_id) in input_ids.iter().enumerate() {
        let position = i32::try_from(position).unwrap_or(i32::MAX);
        client
            .execute(
                &sql::postgres(INSERT_CONSTRUCTED_INPUT),
                &[&inventory_id, input_id, &position],
            )
            .await?;
    }
    Ok(())
}

pub(crate) async fn postgres_constructed_using_inventory<C>(
    client: &C,
    inventory_id: &str,
    team_id: &str,
) -> AppResult<Vec<String>>
where
    C: deadpool_postgres::GenericClient,
{
    let rows = client
        .query(
            &sql::postgres(CONSTRUCTED_USING_INVENTORY),
            &[&inventory_id, &team_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

pub(crate) async fn postgres_refresh_summary<C>(client: &C, inventory_id: &str) -> AppResult<()>
where
    C: deadpool_postgres::GenericClient,
{
    let rows = client
        .query(&sql::postgres(LIST_SOURCES), &[&inventory_id])
        .await?;
    let sources = rows
        .iter()
        .map(row_inventory_source)
        .collect::<AppResult<Vec<_>>>()?;
    let (kind, source_json, credential_id, body, vars_json) = summary(&sources);
    client
        .execute(
            &sql::postgres(UPDATE_INVENTORY_SUMMARY),
            &[
                &inventory_id,
                &body,
                &kind,
                &source_json,
                &credential_id,
                &vars_json,
            ],
        )
        .await?;
    Ok(())
}
