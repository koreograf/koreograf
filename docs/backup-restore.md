# Database and backup

SQLite (`data/koreograf.db`, WAL, one writer and a small read pool) stays the default. An empty `KOREOGRAF_DATABASE_URL`, or a value of `sqlite:`, means that file. A `postgres://` or `postgresql://` URL selects PostgreSQL instead. Both engines use the same schema and serve the same API and UI.

The same backup works on both engines. A backup is always one SQLite file plus the key, not a raw copy of the data directory. An archive from either engine therefore restores into either engine. [PostgreSQL](postgresql.md) covers the URL, password file, TLS options, and the move from SQLite. [Configuration](configuration.md#postgresql) lists the variables.

## SQLite connections

SQLite runs with WAL and one writer connection behind a mutex. Reads take one of eight read-only connections from a pool instead of the writer. Every connection gets the same busy timeout, foreign keys, and journal mode. The readers also set `query_only`. A slow query does not hold the writer, and a write cannot make a plain read wait.

The pool hands out one connection per read and returns it when the query ends. The query runs under `block_in_place`. A multi-threaded Tokio runtime then replaces the worker while it blocks, and the other requests keep running. Writes take the single writer connection inside `block_in_place` too, so a waiting write does not stop a worker. A retention transaction deletes at most 20,000 event rows and releases the writer between batches. A restore drains the pool before it replaces the database. No reader then sees a half-written file.

An administrator opens **Backup** in the sidebar. In the German UI the link is **Sicherung**.

- **Download** writes `koreograf-backup.zip`. Inside are `manifest.json`, a consistent database, and `secret.key`. The database is `koreograf.db`, copied through the SQLite backup API on SQLite and exported row by row on PostgreSQL. Without the key, credentials cannot be read after a restore. Startup does not replace a damaged or missing `secret.key` once the database holds encrypted values. The manifest keeps a versioned `format`, the engine, the creating version, and `includes`/`omits` lists.
- **Include OpenTofu state** is off by default. When it is on, the zip also contains `cache/<team>/tofu-state/<template>/`. That state can contain secrets such as provider values or resource attributes. A remote backend is still the better setup when state must leave the host.
- **Left out** are the other parts of the cache, git checkouts, and job directories. The next run fetches collections and roles again, and git projects are cloned again. A template that does not update on launch needs a project sync after a restore. Projects that use a local path need that same path on the target machine. A matching `KOREOGRAF_PROJECT_ROOTS` entry also works.
- **Restore** replaces the installation on SQLite or PostgreSQL. Finish running jobs first. Restore enters maintenance mode before it checks for work: new template launches, workflow launches, hooks, and schedules are refused, and a queued job does not start. A workflow that is already running waits before it starts the next node, and a due schedule stays due until maintenance mode ends. Restore refuses while a job or workflow run is pending or running, or while a process is still listed. The request sends the zip body and the header `X-Restore-Confirm: ERSETZEN`. Maintenance mode ends when the restore finishes or fails. A new sign-in is required afterwards. On PostgreSQL the replacement runs in one transaction. It rolls back when a row cannot be written.

  The previous installation stays as `restore-previous.zip` in the data directory (mode `0600`). It can be restored the same way on either engine. An unknown manifest `format` is refused before anything is replaced. Restore writes the new key beside `secret.key`, replaces the database, then moves the key and the cipher into place. If a step after the database replacement fails, the previous database and the previous key are put back, and the response is `the_restore_failed_and_the_previous_state_is_in_place`. Restore replaces the OpenTofu state directories under `cache/<team>/tofu-state/` only when the backup includes state. A backup without state leaves the existing state untouched.
- **Restore on start** uses `KOREOGRAF_RESTORE_FROM=/restore/koreograf-backup.zip` when the data directory is empty. It restores before the port opens, logs the result, and renames the file to `koreograf-backup.zip.applied`. A restart then does not apply it twice. Mount that directory writable. A non-empty data directory ignores the variable with a warning and overwrites nothing. The API keeps the confirm header.
- **Import an existing data directory** uses `KOREOGRAF_IMPORT_FROM=/import` on the first start with an empty data directory. Koreograf validates `koreograf.db` and `secret.key`. It copies the database with the SQLite backup API, so an active WAL file stays consistent. It copies the key and the OpenTofu state, and writes a report. A cleanly stopped installation without a WAL file is read through a read-only immutable URI. Both a running and a stopped old service therefore work.

  The import writes into a hidden staging directory. It moves the result into place only after the database, key, state, and report are complete. A failed run leaves the data directory empty, and the next start retries. `KOREOGRAF_IMPORT_CACHE=1` also copies the rest of the cache. The source directory is only read; nothing is written to it. A non-empty data directory ignores the variable.
- The import refuses a database with a schema newer than this build. Older databases are migrated when they can be read.
- Stored path-project sources and `KOREOGRAF_PROJECT_ROOTS` that do not exist in the container are listed in the log. The Overview page lists them too, as paths that need a mount or a change. `KOREOGRAF_PATH_MAP=/home/user/projects=/projects` rewrites matching path-project sources once during the import. It stores the mapping in the database. There is no guessing; a path that is not in the map stays unchanged.
- Files written into the data directory belong to uid 10001 when the container starts as root through the entrypoint. In the published image the server itself already runs as uid 10001.
- The file is secret: it contains users, hooks, and the key for every credential. The upload and total backup limit is 256 MiB. A larger upload answers 413 with the limit. A corrupt database in the zip answers 400 before anything is replaced. A download that would exceed the limit fails. It does not produce a backup that restore refuses.

`GET /api/admin/backup` and `POST /api/admin/backup` are limited to the local administrator. A read-only API token, personal or service-account, cannot download the backup. The zip holds `secret.key`, so that request answers 403 `token_is_read_only`. `GET /api/admin/backup?tofu_state=true` includes the OpenTofu state.

## Schema versions and upgrades

Koreograf applies schema changes from numbered migrations in `migrations/sqlite/` and `migrations/postgres/`. The files are embedded into the binary and applied in order. Each one runs in a transaction together with its version update. SQLite stores the version in `PRAGMA user_version`. PostgreSQL stores it in `schema_meta` under `schema_version`.

Version `1` is the numbered baseline (`0001_baseline.sql`). That is the schema of the 0.1.0-alpha releases. A fresh database starts at `0` and applies the baseline. A database that reports version `1` without the numbered baseline marker predates the numbered migrations. This build refuses to start it with an error that names the minimum upgrade release. Start it once on a release between `0.1.0-alpha.13` and this one first.

That release applies its own upgrade and records the baseline marker. This build then upgrades the database normally. A database with a version newer than the running build refuses to start. An older binary therefore cannot damage newer data.

A migration that fails rolls back, and the stored version stays unchanged. The next start retries it.

Backups and imports follow the same rule. An older backup is migrated after it is unpacked. A backup from a newer build is refused before anything is replaced. This is forward-only and part of the [beta contract](beta.md). A beta or later build migrates a database or backup from the last alpha release and from every earlier beta. It refuses a newer schema.

A downgrade is not supported; restore a backup instead.

`koreograf db migrate` applies the PostgreSQL migrations to the empty target before copying. The target then ends on the same schema version as the SQLite source. `tests/upgrade.rs` opens databases created by 0.1.0-alpha.12 and 0.1.0-alpha.15 on both engines. It checks that users, teams, templates, jobs, host results, workflows, activity, API tokens, hook deliveries, and inventories with variables survive the upgrade. Sessions do not survive. Migration `0022_hashed_session_tokens` deletes them, so every user signs in again.

The alpha.15 fixture is the checked path from the last alpha into later builds. The alpha.12 test stays for an older alpha that already records the baseline marker. A beta fixture joins it when the beta line starts.

## Copy SQLite data to PostgreSQL

The full guide is [PostgreSQL](postgresql.md#move-an-existing-sqlite-installation). `koreograf db migrate --to postgres://…` and **Settings → Database** copy the current SQLite database into an empty PostgreSQL database. The CLI needs the server stopped. The UI runs the same checks and copy in maintenance mode. Both open `koreograf.db` read-only, so the SQLite file is never changed.

Before writing, the copy checks several points. The target must be reachable with the existing TLS settings (`KOREOGRAF_DATABASE_CA_FILE`, `KOREOGRAF_DATABASE_PASSWORD_FILE`, and `sslmode`). The user must be able to create tables. The server must be PostgreSQL 13 or newer. The SQLite schema must be current. Every table in the target schema must be empty.

A target that only has the schema with zero rows is accepted.

The copy keeps every primary key and copies encrypted secrets as stored. `secret.key` stays in the data directory and is not written to PostgreSQL. Row counts are checked per table. Identity sequences are reset, and the schema version is recorded in the same transaction. On failure the transaction rolls back.

The command then says the target can be reused; an empty schema left by the failed run is fine for the next attempt. Run the current build once against the SQLite file first if it reports an older schema.

On success the command prints the `KOREOGRAF_DATABASE_URL` value without the password. Restart Koreograf with it. Keep the password in `KOREOGRAF_DATABASE_PASSWORD_FILE`. To roll back, stop the server and set `KOREOGRAF_DATABASE_URL` back to empty. Start again from the unchanged `koreograf.db`; the PostgreSQL data is no longer used. [PostgreSQL](postgresql.md) shows the per-install switch and verification steps.
