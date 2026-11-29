use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use tokio_postgres::Client;

use crate::config::{parse_database_config, DatabaseConfig, PostgresConfig};
use crate::db;

const KNOWN_INDEX_DIFFERENCES: &[&str] = &[
    "idx_users_username_nocase",
    "idx_template_groups_team_position",
];

#[derive(Debug, PartialEq, Eq)]
struct Schema {
    tables: Vec<TableSchema>,
}

#[derive(Debug, PartialEq, Eq)]
struct TableSchema {
    name: String,
    columns: Vec<ColumnSchema>,
    indexes: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ColumnSchema {
    name: String,
    nullable: bool,
}

#[test]
fn both_migration_sets_have_the_same_versions_and_names() {
    let sqlite: Vec<(u32, &str)> = db::SQLITE_MIGRATIONS
        .iter()
        .map(|migration| (migration.version, migration.name))
        .collect();
    let postgres: Vec<(u32, &str)> = db::POSTGRES_MIGRATIONS
        .iter()
        .map(|migration| (migration.version, migration.name))
        .collect();
    assert_eq!(sqlite, postgres);
    let versions: Vec<u32> = sqlite.iter().map(|(version, _)| *version).collect();
    assert_eq!(
        versions,
        (1..=db::SCHEMA_VERSION).collect::<Vec<_>>(),
        "a migration version is missing or out of order"
    );
}

#[test]
fn both_backends_create_the_same_schema() {
    let Ok(url) = std::env::var("KOREOGRAF_TEST_POSTGRES_URL") else {
        eprintln!("skipping PostgreSQL schema parity: KOREOGRAF_TEST_POSTGRES_URL is not set");
        return;
    };
    if url.trim().is_empty() {
        eprintln!("skipping PostgreSQL schema parity: KOREOGRAF_TEST_POSTGRES_URL is empty");
        return;
    }
    let config = match parse_database_config(&url, None, None).expect("postgres url") {
        DatabaseConfig::Postgres(config) => config,
        DatabaseConfig::Sqlite => panic!("the schema parity URL is not PostgreSQL"),
    };
    let sqlite = Connection::open_in_memory().expect("sqlite database");
    db::ensure_schema(&sqlite).expect("sqlite schema");
    let sqlite_schema = sqlite_schema(&sqlite).expect("sqlite schema");

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("postgres runtime");
    let postgres_schema = runtime.block_on(fresh_postgres_schema(config));

    assert_schema_eq(&sqlite_schema, &postgres_schema);
}

fn assert_schema_eq(sqlite: &Schema, postgres: &Schema) {
    let sqlite_tables: Vec<&str> = sqlite
        .tables
        .iter()
        .map(|table| table.name.as_str())
        .collect();
    let postgres_tables: Vec<&str> = postgres
        .tables
        .iter()
        .map(|table| table.name.as_str())
        .collect();
    assert_eq!(sqlite_tables, postgres_tables, "the table sets differ");
    for (sqlite, postgres) in sqlite.tables.iter().zip(&postgres.tables) {
        assert_eq!(
            sqlite.columns, postgres.columns,
            "the columns of {} differ",
            sqlite.name
        );
        assert_eq!(
            sqlite.indexes, postgres.indexes,
            "the indexes of {} differ",
            sqlite.name
        );
    }
}

async fn fresh_postgres_schema(config: PostgresConfig) -> Schema {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let name = format!("koreograf_schema_{}_{nanos}", std::process::id());
    let mut admin = config.clone();
    admin.database = "postgres".into();
    let admin = crate::backend::connect_client(&admin)
        .await
        .expect("postgres admin connection");
    admin
        .batch_execute(&format!("CREATE DATABASE \"{name}\""))
        .await
        .expect("create schema database");

    let mut target = config;
    target.database = name.clone();
    let client = crate::backend::connect_client(&target)
        .await
        .expect("postgres schema connection");
    db::ensure_postgres_schema(&client)
        .await
        .expect("postgres schema");
    let schema = postgres_schema(&client).await.expect("postgres schema");

    drop(client);
    admin
        .batch_execute(&format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"))
        .await
        .expect("drop schema database");
    schema
}

fn sqlite_schema(conn: &Connection) -> rusqlite::Result<Schema> {
    let mut statement = conn.prepare(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         ORDER BY name",
    )?;
    let names: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut tables = Vec::with_capacity(names.len());
    for name in names {
        let mut columns_statement =
            conn.prepare(&format!("PRAGMA table_info({})", quote(&name)))?;
        let mut columns = columns_statement
            .query_map([], |row| {
                let column: String = row.get(1)?;
                let not_null: i64 = row.get(3)?;
                let primary: i64 = row.get(5)?;
                Ok(ColumnSchema {
                    name: column,
                    nullable: not_null == 0 && primary == 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        columns.sort_by(|left, right| left.name.cmp(&right.name));
        let mut index_statement = conn.prepare(&format!("PRAGMA index_list({})", quote(&name)))?;
        let mut indexes: Vec<String> = index_statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<_>>()?;
        indexes.retain(|index| comparable_index(index));
        indexes.sort();
        tables.push(TableSchema {
            name,
            columns,
            indexes,
        });
    }
    Ok(Schema { tables })
}

async fn postgres_schema(client: &Client) -> Result<Schema, tokio_postgres::Error> {
    let rows = client
        .query(
            "SELECT table_name FROM information_schema.tables
             WHERE table_schema = current_schema() AND table_type = 'BASE TABLE'
             ORDER BY table_name",
            &[],
        )
        .await?;
    let names: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    let mut tables = Vec::with_capacity(names.len());
    for name in names {
        let rows = client
            .query(
                "SELECT column_name, is_nullable FROM information_schema.columns
                 WHERE table_schema = current_schema() AND table_name = $1
                 ORDER BY ordinal_position",
                &[&name],
            )
            .await?;
        let mut columns: Vec<ColumnSchema> = rows
            .iter()
            .map(|row| {
                let column: String = row.get(0);
                let nullable: String = row.get(1);
                ColumnSchema {
                    name: column,
                    nullable: nullable == "YES",
                }
            })
            .collect();
        columns.sort_by(|left, right| left.name.cmp(&right.name));
        let rows = client
            .query(
                "SELECT indexname FROM pg_indexes
                 WHERE schemaname = current_schema() AND tablename = $1
                 ORDER BY indexname",
                &[&name],
            )
            .await?;
        let mut indexes: Vec<String> = rows
            .iter()
            .map(|row| row.get::<_, String>(0))
            .filter(|index| comparable_index(index))
            .collect();
        indexes.sort();
        tables.push(TableSchema {
            name,
            columns,
            indexes,
        });
    }
    Ok(Schema { tables })
}

fn comparable_index(name: &str) -> bool {
    name.starts_with("idx_") && !KNOWN_INDEX_DIFFERENCES.contains(&name)
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
