use rusqlite::{params, Connection};

use crate::db::{self, MailDelivery, NewMailDelivery};
use crate::error::AppResult;
use crate::store::sql::{self, SqlRow};

pub(crate) const INSERT_MAIL_DELIVERY: &str = "INSERT INTO mail_deliveries (
        id, team_id, kind, target_id, template_name, recipients, status, error, created_at
     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";

pub(crate) const LIST_MAIL_DELIVERIES: &str = "SELECT id, team_id, kind, target_id,
        template_name, recipients, status, error, created_at
     FROM mail_deliveries
     WHERE (?1 = '' OR team_id = ?1)
     ORDER BY created_at DESC, id DESC LIMIT ?2";

pub(crate) const PRUNE_EXPIRED_MAIL_DELIVERIES: &str = "DELETE FROM mail_deliveries
     WHERE id IN (
        SELECT id FROM mail_deliveries
        WHERE created_at < ?1
        ORDER BY created_at, id
        LIMIT ?2
     )";

pub(crate) const PRUNE_OVER_LIMIT_MAIL_DELIVERIES: &str = "DELETE FROM mail_deliveries
     WHERE id IN (
        SELECT id FROM (
            SELECT id, ROW_NUMBER() OVER (
                PARTITION BY team_id ORDER BY created_at DESC, id DESC
            ) AS rn
            FROM mail_deliveries
        ) ranked
        WHERE rn > ?1
        ORDER BY rn DESC
        LIMIT ?2
     )";

pub(crate) fn insert_mail_delivery(c: &Connection, item: &NewMailDelivery<'_>) -> AppResult<()> {
    c.execute(
        INSERT_MAIL_DELIVERY,
        params![
            item.id,
            item.team_id,
            item.kind,
            item.target_id,
            item.template_name,
            item.recipients,
            item.status,
            item.error,
            db::now()
        ],
    )?;
    Ok(())
}

pub(crate) fn list_mail_deliveries(
    c: &Connection,
    team_id: &str,
    limit: i64,
) -> AppResult<Vec<MailDelivery>> {
    sql::sqlite_all(
        c,
        LIST_MAIL_DELIVERIES,
        params![team_id, limit],
        sqlite_row_mail_delivery,
    )
}

pub(crate) fn prune_mail_deliveries(
    c: &mut Connection,
    cutoff: &str,
    keep: i64,
    limit: i64,
) -> AppResult<usize> {
    let tx = c.transaction()?;
    let mut removed = tx.execute(PRUNE_EXPIRED_MAIL_DELIVERIES, params![cutoff, limit])?;
    let remaining = limit.saturating_sub(i64::try_from(removed).unwrap_or(limit));
    if remaining > 0 {
        removed = removed.saturating_add(
            tx.execute(PRUNE_OVER_LIMIT_MAIL_DELIVERIES, params![keep, remaining])?,
        );
    }
    tx.commit()?;
    Ok(removed)
}

pub(crate) fn row_mail_delivery<R: SqlRow>(row: &R) -> AppResult<MailDelivery> {
    let recipients: String = row.get(5)?;
    Ok(MailDelivery {
        id: row.get(0)?,
        team_id: row.get(1)?,
        kind: row.get(2)?,
        target_id: row.get(3)?,
        template_name: row.get(4)?,
        recipients: serde_json::from_str(&recipients).unwrap_or_default(),
        status: row.get(6)?,
        error: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn sqlite_row_mail_delivery(row: &rusqlite::Row<'_>) -> AppResult<MailDelivery> {
    row_mail_delivery(row)
}
