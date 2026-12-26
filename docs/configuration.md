# Configuration

## Languages

The browser UI is German by default. The language menu sits at the bottom of the sidebar and on the sign-in page. Each entry shows a flag and a short code, for example DE and EN. Visible copy lives in `web/i18n/<feature>/de.json` and `web/i18n/<feature>/en.json`. The server merges them into `/i18n/de.json` and `/i18n/en.json`. The API returns a message key in `error`, and logs stay English.

Create-lists use the same pill button, for example `+ Projekt` (English: `+ Project`). The first start on a machine is also in [Installation](installation.md#run-on-a-machine).

## Environment variables

See `.env.example`. Comments in that file are English. Copy it to `.env` before `docker compose up` when you want to override a forwarded variable.

From `0.1.0-beta.1` onward, every name below keeps its meaning and its default. The [beta contract](beta.md) lists a name that has to change as a breaking change before the release that drops it.

| Variable | Default |
| --- | --- |
| `KOREOGRAF_BIND` | `0.0.0.0:8080` |
| `KOREOGRAF_DATA` | `./data` |
| `KOREOGRAF_DATA_HOST` | empty. Detected path of `KOREOGRAF_DATA` for the container daemon |
| `KOREOGRAF_WEB` | `./web` |
| `KOREOGRAF_EXAMPLES` | `./examples` |
| `KOREOGRAF_ADMIN_USER` | `admin` |
| `KOREOGRAF_ADMIN_PASSWORD` | empty, then generated once |
| `KOREOGRAF_RUNNER` | `auto` (`local` or `docker`; the image has no `local`) |
| `KOREOGRAF_CONTAINER_IMAGE` | off (the image build sets `1`) |
| `KOREOGRAF_LOCAL_RUNNER_FOR` | `admins` (`all` on a trusted network) |
| `KOREOGRAF_PROJECT_ROOTS` | empty, plus the examples directory. Comma-separated absolute directories |
| `KOREOGRAF_JOB_TIMEOUT_SECS` | `1800` (30–86400) |
| `KOREOGRAF_JOB_OUTPUT_LINES` | `8000` (100 to 100000) |
| `KOREOGRAF_JOB_LOG_RETENTION_DAYS` | `30`. Days that output and work directories of finished jobs are kept; `0` disables pruning |
| `KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS` | `90`. Days that finished workflow runs and their nodes are kept; `0` disables pruning |
| `KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS` | `30`. Days that inbound webhook deliveries and outbound mail delivery rows are kept; each team also keeps at most the newest 1000 rows; `0` disables pruning |
| `KOREOGRAF_SMTP_HOST` | empty. SMTP server host for job and workflow email notifications; empty turns email off |
| `KOREOGRAF_SMTP_PORT` | `587`. SMTP server port |
| `KOREOGRAF_SMTP_FROM` | empty. Sender address; required when `KOREOGRAF_SMTP_HOST` is set |
| `KOREOGRAF_SMTP_USERNAME` | empty. SMTP user name; empty sends without authentication |
| `KOREOGRAF_SMTP_PASSWORD_FILE` | empty. File with the SMTP password; required when `KOREOGRAF_SMTP_USERNAME` is set |
| `KOREOGRAF_SMTP_TLS` | `starttls`. `starttls`, `implicit`, or `plain`; `plain` writes a warning at start |
| `KOREOGRAF_MAX_CONCURRENT_JOBS` | `4` (1 to 64) |
| `KOREOGRAF_MAX_CONCURRENT_JOBS_PER_TEAM` | `2` (1 to 64, never above the global limit) |
| `KOREOGRAF_SEED_ENVIRONMENTS` | on. `0`, `false`, `no`, or `off` skips the curated default environments |
| `KOREOGRAF_SECRET_KEY` | empty, then `data/secret.key`. When set, must be 64 hex characters or startup fails. A present `secret.key` that is not a valid key stops startup and is not replaced. A missing file is created only when the database holds no encrypted values |
| `KOREOGRAF_METRICS_TOKEN` | empty. Only loopback clients may scrape `/metrics`. Set the token for a scrape from another host or container. When set, a scrape needs `Authorization: Bearer <token>` or an administrator session cookie |
| `KOREOGRAF_LOG_FORMAT` | empty, text on stdout. `json` for Promtail |
| `KOREOGRAF_HSTS` | false. `true` sends `Strict-Transport-Security` |
| `KOREOGRAF_COOKIE_SECURE` | `auto`. `true` sets `Secure` on the session cookie |
| `KOREOGRAF_TRUSTED_PROXY` | false. When true, `auto` reads `X-Forwarded-Proto` |
| `KOREOGRAF_PUBLIC_URL` | Empty. Public origin(s) for browser writes behind a proxy, for example `https://koreograf.example.com`. Comma- or space-separated. Empty falls back to the request `Host` and assumes `http`. A TLS-terminating proxy therefore needs this value, or `KOREOGRAF_TRUSTED_PROXY=true` with `X-Forwarded-Proto` |
| `KOREOGRAF_DATABASE_URL` | empty, SQLite in `data/koreograf.db`. A `postgres://` or `postgresql://` value selects PostgreSQL |
| `KOREOGRAF_DATABASE_PASSWORD_FILE` | empty. File with the PostgreSQL password; it overrides a password in the URL |
| `KOREOGRAF_DATABASE_CA_FILE` | empty. PEM file with the CA for PostgreSQL TLS |
| `KOREOGRAF_DATABASE_POOL_SIZE` | `8`. PostgreSQL connection pool size |
| `KOREOGRAF_RESTORE_FROM` | empty. A mounted zip restored before the port opens, when the data directory is empty |
| `KOREOGRAF_IMPORT_FROM` | empty. An old data directory copied on first start, when the data directory is empty |
| `KOREOGRAF_PATH_MAP` | empty. Comma-separated `OLD=NEW` absolute prefixes applied once during an import |
| `KOREOGRAF_IMPORT_CACHE` | off. With an import, copy the rest of the cache as well |
| `KOREOGRAF_LDAP_URL` | empty. Without it sign-in is local only. With it the bind DN, bind password, and user base are required |
| `KOREOGRAF_LDAP_MODE` | `ldap`. `ad` selects the Active Directory defaults for the user filter and the username attribute |
| `KOREOGRAF_LDAP_BIND_DN` | empty. Required when `KOREOGRAF_LDAP_URL` is set |
| `KOREOGRAF_LDAP_BIND_PASSWORD` | empty. Required when `KOREOGRAF_LDAP_URL` is set |
| `KOREOGRAF_LDAP_USER_BASE` | empty. Required when `KOREOGRAF_LDAP_URL` is set |
| `KOREOGRAF_LDAP_USER_FILTER` | `(uid={username})`, or `(sAMAccountName={username})` in `ad` mode. `{username}` is escaped |
| `KOREOGRAF_LDAP_USERNAME_ATTR` | `uid`, or `sAMAccountName` in `ad` mode |
| `KOREOGRAF_LDAP_GROUP_ATTR` | `memberOf` |
| `KOREOGRAF_LDAP_GROUP_BASE` | empty. Search base for groups when the user entry lists none; an empty value uses the user base |
| `KOREOGRAF_LDAP_STARTTLS` | false. Starts TLS on the directory connection |
| `KOREOGRAF_LDAP_TLS_INSECURE` | false. Skips certificate checks and writes a warning |
| `KOREOGRAF_LLM` | off. `1`, `true`, `yes`, or `ja` enables the assistant from the environment until an administrator saves settings |
| `KOREOGRAF_LLM_PROVIDER` | `openai`. `ollama` adds `/v1` to a bare address; every other value is `openai` |
| `KOREOGRAF_LLM_URL` | empty, then `http://127.0.0.1:11434/v1` for `ollama`. `openai` needs an address |
| `KOREOGRAF_LLM_MODEL` | empty. Required when the assistant is on |
| `KOREOGRAF_LLM_API_KEY` | empty. Key for the provider; the key file wins when both are set |
| `KOREOGRAF_LLM_API_KEY_FILE` | empty. File with the key; wins over `KOREOGRAF_LLM_API_KEY` |
| `KOREOGRAF_LLM_MAX_TOKENS` | `800` (64 to 4096). Tokens per answer |
| `KOREOGRAF_LLM_TIMEOUT_SECS` | `60` (5 to 300). Seconds for one provider request |
| `KOREOGRAF_MCP` | on. `0` turns `/mcp` off and answers 404 |
| `KOREOGRAF_HEALTHCHECK_URL` | derived from `KOREOGRAF_BIND`, for example `http://127.0.0.1:8080/healthz`. URL that `koreograf healthcheck` probes; a wildcard bind uses loopback |
| `KOREOGRAF_DOCKER_SOCKET` | `/var/run/docker.sock`. Socket whose group the container entrypoint joins and checks before it starts the server |
| `KOREOGRAF_GIT_SHA` | empty. Short git SHA the image build records; `/api/version` shows `unknown` when empty |
| `KOREOGRAF_BUILT_AT` | empty. Build date the image build records; `/api/version` leaves it out when empty |

The runner gives each job process its own `KOREOGRAF_*` names, such as `KOREOGRAF_TAGS` and `KOREOGRAF_WORK`. The server does not read those for its own configuration, and they are not part of this contract. [Jobs](jobs.md#job-environment) lists them. The `koreograf mcp` client reads `KOREOGRAF_URL`, `KOREOGRAF_TOKEN`, and `KOREOGRAF_TEAM_ID`; see [Editor MCP client](installation.md#editor-mcp-client).

## PostgreSQL

SQLite stays the default. A `postgres://` or `postgresql://` URL selects PostgreSQL instead. Both engines use the same schema and serve the same API, browser UI, scheduled runs, hooks, job output, and backup and restore. The archive stays one SQLite file plus the key. An archive from either engine therefore restores into either engine. [PostgreSQL](postgresql.md) covers requirements, creating the database and user, URL and TLS options, per-install examples, and the move from SQLite.

```bash
KOREOGRAF_DATABASE_URL='postgresql://koreograf@db.example:5432/koreograf?sslmode=require'
```

A local or Compose PostgreSQL without TLS needs `sslmode=disable`. The default `require` fails the handshake against it:

```bash
KOREOGRAF_DATABASE_URL='postgresql://koreograf@127.0.0.1:5432/koreograf?sslmode=disable'
```

`sslmode=disable` sends the password and the data unencrypted. Use it only on localhost or a private Compose network.

The URL carries the host, port, database, and user. An empty database path uses the user name. `sslmode` is `disable`, `prefer`, `require` (the default), `verify-ca`, or `verify-full`. `require` and `verify-ca` behave like `verify-full`. That mode verifies the certificate chain and the host name; it is stricter than libpq.

For an internal CA, add `sslrootcert=/etc/koreograf/postgres-ca.pem` or set `KOREOGRAF_DATABASE_CA_FILE`. The CA file must be PEM. Without a CA file, Koreograf uses the system roots.

Keep the password out of the URL with `KOREOGRAF_DATABASE_PASSWORD_FILE`, for example a Docker or Kubernetes secret. The file is read once at startup, and a trailing newline is ignored. Koreograf never writes the password to logs, API responses, `koreograf doctor` output, or error messages. When both are present, the file wins.

`KOREOGRAF_DATABASE_POOL_SIZE` sets how many PostgreSQL connections the process keeps in its pool. The default is 8, and a positive number is required. Raise it when many requests wait on the database. Keep the total across all Koreograf processes below the server's connection limit. PostgreSQL opens connections lazily, so a quiet process uses fewer.

The data directory still holds `secret.key`, the cache, git checkouts, and job directories. To move an existing SQLite installation, take a backup. Then use **Settings → Database**, or stop the server and run `koreograf db migrate --to 'postgresql://koreograf@db.example:5432/koreograf?sslmode=require'`. Both need an empty target, keep IDs, reset sequences, and check every row count. Neither prints or stores the password.

The CLI refuses while a server still holds the data directory. The UI uses maintenance mode. Backups stay portable, so the same archive restores into SQLite or PostgreSQL. See [PostgreSQL](postgresql.md#move-an-existing-sqlite-installation).

Directory sign-in is described in [Organizations, teams, LDAP, and Active Directory](authentication.md). Company CAs are mounted at `/etc/koreograf/ca`; see [Installation](installation.md#company-certificate-authorities).

Startup runs the runner preflight, logs one block, and keeps the report for the overview. `koreograf doctor` prints the same block. It exits with code 2 when the configured mode lacks a tool or runtime. The check covers `ansible-playbook` 2.14 or newer, `tofu` 1.6 or newer, `sh`, `git`, and `ssh`. It also checks a Docker or Podman CLI whose daemon answers.

The tools get two seconds; the container CLI gets ten. `GET /api/runner/preflight` is administrator-only. It runs the check fresh, refreshes the cached report, and returns binary paths and versions. It never returns an environment variable or the value of `PATH`.

The **Overview** page and `GET /api/overview` use the cached report. **Check again** under **Settings → Jobs** therefore refreshes it after a change to the machine or runner mode. `KOREOGRAF_CONTAINER_IMAGE=1` reduces the check to the container CLI and socket. The image build sets it.

`auto` looks for `docker` and `podman`. That check stops after ten seconds and then treats the runtime as unreachable. Without a runtime, a job still runs on the controller when its tool exists locally. The log says to mount the Docker socket or to set the runner mode to `docker`, so the job fails instead.

Before any work, a job in `auto` fails when its own tool is missing locally and no runtime answers. The failure line is the same text as the overview notice. `local` starts the job, and the missing tool fails the run in the job log. `local` ignores execution environments and writes that into the job log.

`docker` fails a run that has an image set when no runtime is reachable. Templates without an environment always run locally. The overview and `GET /api/runner` name the runtime that answered, or that none did. The template overlay reads `/api/runner` and warns while an environment is set and no runtime is reachable.

The container image has no local tool set and no local runner. There `auto` uses the container runtime, and a saved `local` mode becomes `docker`. A job without a reachable `/var/run/docker.sock` fails at start. The line names the socket and links to [Installation](installation.md).

`KOREOGRAF_DATA_HOST` is the absolute path the container daemon uses for `KOREOGRAF_DATA`. Leave it empty. Koreograf reads the mounts of its own container and uses that path. Set it only when the lookup is wrong. A relative path is ignored.

A path the daemon cannot see fails the job before the container starts. The daemon then does not create `jobs/` or `cache/` on its host.

`KOREOGRAF_COOKIE_SECURE` is `true`, `false`, or `auto`. The process speaks HTTP. `auto` therefore leaves `Secure` off unless `KOREOGRAF_TRUSTED_PROXY` is true and the proxy sends `X-Forwarded-Proto: https`. Set `true` when TLS ends in front of the process.

`false` never sets the flag. Koreograf treats an unknown value as `auto` and writes it to the log. The same flag is applied when the cookie is cleared.

`KOREOGRAF_LOCAL_RUNNER_FOR` is `admins` or `all`. The default is `admins`. An operator, an anonymous webhook, and a workflow started by either of those cannot start a job on the controller. An administrator can, and a workflow they start keeps that attribution.

The workflow and the inventory still have to have been saved by an administrator. A workflow or inventory an operator edited does not start a local job until an administrator saves it again. The Test button on a webhook runs as the signed-in user.

`all` is for a trusted network where those jobs must run locally. The value comes from the environment, not from Settings.

An install that already ran those jobs locally sets `KOREOGRAF_LOCAL_RUNNER_FOR=all`. An operator path project also needs that directory listed in `KOREOGRAF_PROJECT_ROOTS`. Koreograf treats an unknown value as `admins` and writes it to the log.

`KOREOGRAF_PROJECT_ROOTS` lists absolute directories separated by commas. The directory in `KOREOGRAF_EXAMPLES` is always an allowed root, so the seeded Demo project runs on a default install. An operator can add a path project or a `file://` Git URL when the directory is under one of these roots. An administrator can save a path outside them. At run time the canonical directory must still be under an allowed root. A path that was accepted when it was saved therefore does not run until its directory is listed.

Koreograf rejects `/`, `/etc`, `/proc`, `/sys`, `/dev`, `/run`, `/boot`, `/root`, `/var/run`, and the data directory for everyone. A `file://` URL is accepted for an empty host or `localhost`. Git's file protocol stays off for every other URL.

`KOREOGRAF_JOB_OUTPUT_LINES` is the number of lines kept for each of stdout and stderr. The process clamps a value outside 100 to 100000. The job keeps the first three quarters and the last quarter. Download and the job page are described in the [README](../README.md#job-output).

`KOREOGRAF_JOB_LOG_RETENTION_DAYS` is how many days the output and the work directory of a finished job are kept. The default is 30; `0` disables pruning. A prune runs at startup and then at most once every 24 hours. It removes `job_events` and `data/jobs/<id>` for jobs with a `finished_at` older than the cutoff. It leaves the `jobs` row intact.

An empty value and a value that is not a number use the default. See [Jobs](jobs.md#retention).

`KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS` is how many days a finished workflow run and its nodes are kept. The default is 90; `0` disables pruning. A prune runs at startup and then at most once every 24 hours, in bounded batches. It removes `workflow_jobs` and `workflow_nodes` for a run with a status of `successful`, `failed`, or `canceled` and a `finished_at` older than the cutoff. `pending` and `running` runs and a run without `finished_at` stay.

The `jobs` and `job_events` rows of the nodes keep following `KOREOGRAF_JOB_LOG_RETENTION_DAYS`; this prune never deletes a job. An empty value and a value that is not a number use the default. See [Workflows and webhooks](workflows-webhooks.md#retention).

`KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS` is how many days inbound webhook deliveries are kept. The default is 30; `0` disables pruning. Independently of the day cutoff, each team keeps at most the newest 1000 deliveries, so the smaller bound wins.

A prune runs at startup and then at most once every 24 hours, in bounded batches. It deletes rows older than the cutoff, rows beyond the newest 1000 per team, and rows whose hook no longer exists. It never logs a payload, and a pruned delivery is simply absent from the hook page. An empty value and a value that is not a number use the default. See [Workflows and webhooks](workflows-webhooks.md#retention).

`KOREOGRAF_MAX_CONCURRENT_JOBS` is how many jobs may run at the same time. Every path that starts a job waits here: a template launch, a relaunch, a hook, a schedule, and a workflow node. Further jobs stay `pending` and start in the order they were queued. The default is 4, and the value is clamped to 1 to 64. `1` therefore runs one job at a time. An empty value, a value that is not a number, and `0` use the default.

The queue shows in the jobs list and in `koreograf_jobs_pending` on `/metrics`.

Canceling a waiting job marks it `canceled`, and it never starts. See [Jobs](jobs.md#concurrency).

`KOREOGRAF_MAX_CONCURRENT_JOBS_PER_TEAM` is how many of those places one team may hold. The default is 2. The value is clamped to 1 to 64 and never above `KOREOGRAF_MAX_CONCURRENT_JOBS`, so the global limit stays the upper bound. A value above the global limit is clamped to it with one warning at startup. When a place frees, the oldest waiting job across all teams takes it.

A job whose team already holds its own number of places is skipped. A single-team installation with a per-team value at least as large as the global value therefore behaves exactly as before. An empty value, a value that is not a number, and `0` use the default. See [Jobs](jobs.md#concurrency).

What the database file holds, and which engine serves the backup, is in [Database and backup](backup-restore.md). Log fields are in [Logs and Prometheus](observability.md). Directory, proxy, runner, timeout, and output-line values saved in the UI are in [Organizations, teams, LDAP, and Active Directory](authentication.md#saved-settings).

`KOREOGRAF_SMTP_*` turns on email notifications when a job or workflow run ends. `KOREOGRAF_SMTP_FROM` must be a valid address. `KOREOGRAF_SMTP_PASSWORD_FILE` reads the password once at startup. It ignores a trailing newline. Koreograf never writes the password to logs, API responses, or the UI. The default `KOREOGRAF_SMTP_TLS=starttls` requires STARTTLS. `implicit` uses TLS from the first byte. `plain` is only for a trusted relay and logs a warning at startup. Server certificates are checked against the native store and the company CAs in `/etc/koreograf/ca`. A template or workflow lists recipient addresses and when to send: `failed` (the default), `succeeded`, or `both`. Links in the mail use the first `KOREOGRAF_PUBLIC_URL` origin. Without it the link uses `http://localhost:<port>` from `KOREOGRAF_BIND`. Administrators can send a test mail under **Settings → Email**. Each send records one row in `mail_deliveries` with the time, recipients, result, and SMTP error. Those rows follow `KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS` and the per-team row bound. Without `KOREOGRAF_SMTP_HOST`, the recipient fields show a hint and nothing is sent. See [Jobs](jobs.md#email-notifications).

## Docker Compose

`docker-compose.yml` fixes four values inside the container. A different value in `.env` or in the shell does not change them.

| Variable | Value in the container |
| --- | --- |
| `KOREOGRAF_BIND` | `0.0.0.0:8080` |
| `KOREOGRAF_DATA` | `/var/lib/koreograf` |
| `KOREOGRAF_WEB` | `/opt/koreograf/web` |
| `KOREOGRAF_EXAMPLES` | `/opt/koreograf/examples` |

Compose forwards the other names from `.env` into the container. The names include `KOREOGRAF_DATA_HOST`, `KOREOGRAF_LOG_FORMAT`, `KOREOGRAF_HSTS`, `KOREOGRAF_COOKIE_SECURE`, `KOREOGRAF_TRUSTED_PROXY`, `KOREOGRAF_PUBLIC_URL`, `KOREOGRAF_METRICS_TOKEN`, `KOREOGRAF_DATABASE_URL`, `KOREOGRAF_RESTORE_FROM`, `KOREOGRAF_IMPORT_FROM`, `KOREOGRAF_PATH_MAP`, and `KOREOGRAF_IMPORT_CACHE`. Compose also forwards `KOREOGRAF_SEED_ENVIRONMENTS`, `KOREOGRAF_JOB_LOG_RETENTION_DAYS`, `KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS`, `KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS`, and the `KOREOGRAF_SMTP_*` names. The proxy names `HTTP_PROXY`, `HTTPS_PROXY`, and `NO_PROXY` are forwarded too, together with the lowercase `http_proxy`, `https_proxy`, and `no_proxy`.

Log format and the database URL are passed through even when they are empty. A proxy name is passed only when `.env` or the shell sets it, and an unset proxy is left out of the container. An empty `https_proxy` would turn off `HTTPS_PROXY` for git and for Python, so do not set a proxy name to an empty string.

The `docker-compose.postgres.yml` overlay adds `KOREOGRAF_DATABASE_PASSWORD_FILE` and `KOREOGRAF_DATABASE_POOL_SIZE` with the values the bundled database needs. See [PostgreSQL](postgresql.md#docker-compose).

Compose also reads the shell. A proxy exported in the shell is forwarded even when the line in `.env` is commented out. Leave those variables unset in the shell when the container should not use them. The container does not copy a proxy that is configured only on the Docker daemon.
