use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use proptest::collection::vec;
use proptest::prelude::*;
use rusqlite::{params, Connection};
use tokio::runtime::Runtime;

use super::{routes, store};
use crate::backend::{Backend, PostgresBackend, SqliteBackend};
use crate::config::DatabaseConfig;

const STREAMS: &[&str] = &["stdout", "stderr", "system", "ansible", "tofu"];
const STATUSES: &[&str] = &["successful", "failed", "canceled", "running", "pending"];

struct Postgres {
    runtime: Runtime,
    backend: PostgresBackend,
}

static DATABASE: LazyLock<Mutex<Connection>> = LazyLock::new(|| Mutex::new(memory()));
static PRUNE_DATABASE: LazyLock<Mutex<Connection>> = LazyLock::new(|| Mutex::new(memory()));
static BACKEND: LazyLock<SqliteBackend> =
    LazyLock::new(|| SqliteBackend::in_memory().expect("in-memory backend"));
static POSTGRES: LazyLock<Option<Postgres>> = LazyLock::new(|| {
    let url = std::env::var("KOREOGRAF_TEST_POSTGRES_URL").ok()?;
    if url.trim().is_empty() {
        return None;
    }
    let DatabaseConfig::Postgres(config) =
        crate::config::parse_database_config(&url, None, None).ok()?
    else {
        return None;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .ok()?;
    let backend = runtime.block_on(async { PostgresBackend::open(&config).ok() })?;
    Some(Postgres { runtime, backend })
});
static NEXT_JOB: AtomicUsize = AtomicUsize::new(0);

fn memory() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory database");
    crate::db::ensure_schema(&conn).expect("schema");
    conn
}

fn job_id() -> String {
    format!("job-{}", NEXT_JOB.fetch_add(1, Ordering::Relaxed))
}

fn database() -> std::sync::MutexGuard<'static, Connection> {
    DATABASE.lock().unwrap_or_else(|error| error.into_inner())
}

fn prune_database() -> std::sync::MutexGuard<'static, Connection> {
    PRUNE_DATABASE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn insert_job(conn: &Connection, id: &str, status: &str, created: &str, finished: Option<&str>) {
    conn.execute(
        "INSERT INTO jobs (
            id, team_id, name, tool, status, extra_vars, launched_by, trigger,
            started_at, finished_at, created_at
         ) VALUES (?1, 'team', 'Property', 'shell', ?2, '{}', 'admin', 'manual', ?3, ?4, ?3)",
        params![id, status, created, finished],
    )
    .expect("job row");
}

fn event_count(conn: &Connection, id: &str) -> usize {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM job_events WHERE job_id = ?1",
            [id],
            |row| row.get(0),
        )
        .expect("event count");
    usize::try_from(count).expect("event count fits")
}

fn event_lines(conn: &Connection, id: &str) -> Vec<String> {
    let mut statement = conn
        .prepare("SELECT line FROM job_events WHERE job_id = ?1 ORDER BY id")
        .expect("event query");
    statement
        .query_map([id], |row| row.get(0))
        .expect("event rows")
        .map(|row| row.expect("event line"))
        .collect()
}

proptest! {
    #[test]
    fn events_after_walks_every_event_once(
        initial in 0usize..120,
        page in 1i64..25,
        inserts in vec(0usize..3, 0..12),
    ) {
        let conn = database();
        let job = job_id();
        let mut next = 0usize;
        for _ in 0..initial {
            store::insert_event(&conn, &job, "stdout", &format!("line-{next}"))
                .expect("initial event");
            next += 1;
        }

        let mut cursor = 0i64;
        let mut seen = Vec::new();
        let mut pages = 0usize;
        let mut schedule = inserts.into_iter();
        loop {
            let rows = store::events_after(&conn, &job, cursor, page).expect("page");
            if rows.is_empty() {
                break;
            }
            prop_assert!(rows.len() as i64 <= page);
            for row in &rows {
                if let Some(previous) = seen.last() {
                    prop_assert!(row.id > *previous);
                }
                seen.push(row.id);
                prop_assert_eq!(row.line.as_str(), format!("line-{}", seen.len() - 1));
            }
            cursor = rows.last().expect("non-empty page").id;
            if let Some(count) = schedule.next() {
                for _ in 0..count {
                    store::insert_event(&conn, &job, "stdout", &format!("line-{next}"))
                        .expect("interleaved event");
                    next += 1;
                }
            }
            pages += 1;
            prop_assert!(pages < 10_000);
        }

        prop_assert_eq!(seen.len(), next);
        let expected: Vec<String> = (0..next).map(|index| format!("line-{index}")).collect();
        prop_assert_eq!(event_lines(&conn, &job), expected);
    }

    #[test]
    fn events_all_after_keeps_structured_and_raw_events(
        streams in vec(0u8..5, 0..100),
        page in 1i64..20,
    ) {
        let conn = database();
        let job = job_id();
        for (index, stream) in streams.iter().enumerate() {
            store::insert_event(
                &conn,
                &job,
                STREAMS[usize::from(*stream) % STREAMS.len()],
                &format!("line-{index}"),
            )
            .expect("event");
        }

        let mut cursor = 0i64;
        let mut lines = Vec::new();
        loop {
            let rows = store::events_all_after(&conn, &job, cursor, page).expect("page");
            if rows.is_empty() {
                break;
            }
            for row in &rows {
                lines.push(row.line.clone());
            }
            cursor = rows.last().expect("non-empty page").id;
        }

        let expected: Vec<String> = (0..streams.len())
            .map(|index| format!("line-{index}"))
            .collect();
        prop_assert_eq!(lines, expected);
    }

    #[test]
    fn the_page_keeps_a_prefix_and_a_suffix(count in 0usize..2_600) {
        let job = job_id();
        {
            let conn = BACKEND.sqlite().expect("sqlite").lock().expect("lock");
            let tx = conn.unchecked_transaction().expect("transaction");
            for index in 0..count {
                store::insert_event(&tx, &job, "stdout", &format!("line-{index}"))
                    .expect("event");
            }
            tx.commit().expect("commit");
        }

        let shown = routes::events_for_page(&*BACKEND, &job).expect("page");
        let gap = shown.iter().position(|event| event.stream == "gap");
        let omitted = gap
            .map(|index| shown[index].line.parse::<usize>().expect("omitted count"))
            .unwrap_or(0);
        let head_end = gap.unwrap_or(shown.len());
        let head = &shown[..head_end];
        let tail = gap.map(|index| &shown[index + 1..]).unwrap_or(&[]);

        prop_assert_eq!(head.len() + omitted + tail.len(), count);
        for (index, event) in head.iter().enumerate() {
            prop_assert_eq!(event.line.as_str(), format!("line-{index}"));
        }
        let tail_start = count.saturating_sub(tail.len());
        for (index, event) in tail.iter().enumerate() {
            prop_assert_eq!(event.line.as_str(), format!("line-{}", tail_start + index));
        }
        prop_assert!(shown.len() <= 2_001);
    }

    #[test]
    fn prune_removes_only_old_finished_job_events(
        specs in vec((0u8..5, 0u8..40, 0u8..8, any::<bool>()), 0..10),
        limit in 1i64..5,
        cutoff_days in 1u64..30,
    ) {
        let mut conn = prune_database();
        conn.execute("DELETE FROM job_events", []).expect("clear events");
        conn.execute("DELETE FROM jobs", []).expect("clear jobs");
        let prefix = job_id();
        let cutoff = crate::db::minus_days(cutoff_days).expect("cutoff");
        let mut expected: BTreeMap<String, (usize, bool)> = BTreeMap::new();
        for (index, (status, age, events, finished)) in specs.iter().enumerate() {
            let id = format!("{prefix}-{index}");
            let created = crate::db::minus_days(u64::from(*age)).expect("created");
            let finished_at = (*finished).then_some(created.as_str());
            insert_job(
                &conn,
                &id,
                STATUSES[usize::from(*status) % STATUSES.len()],
                &created,
                finished_at,
            );
            for line in 0..*events {
                store::insert_event(&conn, &id, "stdout", &format!("line-{line}"))
                    .expect("event");
            }
            let old = u64::from(*age) > cutoff_days;
            let removed = *finished
                && old
                && matches!(
                    STATUSES[usize::from(*status) % STATUSES.len()],
                    "successful" | "failed" | "canceled"
                )
                && *events > 0;
            expected.insert(id, (usize::from(*events), removed));
        }

        let mut calls = 0usize;
        let mut jobs = 0usize;
        let mut events = 0usize;
        loop {
            let batch = store::prune_job_logs(&mut conn, &cutoff, limit).expect("batch");
            if batch.job_ids.is_empty() {
                prop_assert_eq!(batch.events, 0);
                break;
            }
            prop_assert!(batch.job_ids.len() as i64 <= limit);
            for id in &batch.job_ids {
                let (count, removed) = expected.get(id).expect("known job");
                prop_assert!(*removed);
                prop_assert_eq!(event_count(&conn, id), 0);
                jobs += 1;
                events += count;
            }
            calls += 1;
            prop_assert!(calls <= specs.len() + 2);
        }

        let expected_jobs = expected.values().filter(|(_, removed)| *removed).count();
        let expected_events: usize = expected
            .values()
            .filter(|(_, removed)| *removed)
            .map(|(count, _)| *count)
            .sum();
        prop_assert_eq!(jobs, expected_jobs);
        prop_assert_eq!(events, expected_events);
        for (id, (count, removed)) in &expected {
            let left = event_count(&conn, id);
            if *removed {
                prop_assert_eq!(left, 0);
            } else {
                prop_assert_eq!(left, *count);
            }
        }

        let again = store::prune_job_logs(&mut conn, &cutoff, limit).expect("second pass");
        prop_assert!(again.job_ids.is_empty());
        prop_assert_eq!(again.events, 0);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    #[test]
    fn postgres_events_after_walks_every_event_once(
        initial in 0usize..40,
        page in 1i64..15,
    ) {
        if let Some(database) = POSTGRES.as_ref() {
            let job = format!("prop-postgres-{}", job_id());
            let (lines, expected, pages) = database.runtime.block_on(async {
                for index in 0..initial {
                    database
                        .backend
                        .insert_event(&job, "stdout", &format!("line-{index}"))
                        .expect("insert");
                }
                let mut cursor = 0i64;
                let mut lines = Vec::new();
                let mut pages = 0usize;
                loop {
                    let rows = database
                        .backend
                        .events_after(&job, cursor, page)
                        .expect("page");
                    if rows.is_empty() {
                        break;
                    }
                    for row in &rows {
                        lines.push(row.line.clone());
                    }
                    cursor = rows.last().expect("non-empty page").id;
                    pages += 1;
                    if pages > 10_000 {
                        break;
                    }
                }
                let expected: Vec<String> =
                    (0..initial).map(|index| format!("line-{index}")).collect();
                (lines, expected, pages)
            });
            prop_assert_eq!(lines, expected);
            prop_assert!(pages < 10_000);
        }
    }
}
