# API

## Versioning

`/api/v1` is the stable HTTP API path during the beta. The [beta contract](beta.md) states this promise. Every route below uses that prefix. The unversioned `/api` prefix answers the same requests as an alias. It is deprecated and planned for removal in `1.0.0`. Webhook ingest `/hooks/{id}/{token}`, `/mcp`, `/metrics`, and `/healthz` stay outside the API prefix and are unchanged.

`GET /api/v1/version` does not need a session. It returns the version compiled from `Cargo.toml`. The browser UI reads this route for the build line on the sign-in page and in the sidebar. The session cookie is `koreograf_session`. It is HttpOnly, SameSite=Lax, and valid for seven days. A request can instead use `Authorization: Bearer <token>` with a personal or service-account API token. When both are present, the bearer token wins. `Secure` is added when `KOREOGRAF_COOKIE_SECURE` is `true`. It is also added when the setting is `auto` and a trusted proxy sends `X-Forwarded-Proto: https`. The default is `auto` with that proxy off, so a plain HTTP sign-in still receives the cookie. Team routes need `X-Team-Id`. Job events use the team membership stored on the job, because `EventSource` cannot set custom headers. The stream is `GET /api/v1/jobs/{id}/events?after=`.

`POST /mcp` serves Streamable HTTP MCP on the same bind address as the API. It needs `Authorization: Bearer <API token>` with a personal or service-account token. A missing or unknown token answers 401 with `sign_in_is_required`. An expired token answers 401 `token_expired`. There is no anonymous session or cookie fallback. A read token can initialize, list the tools, and call read tools. A write tool answers `token_is_read_only` from the API guard and changes nothing, as it does over stdio. A read token's `initialize` and `tools/list` calls do not update `last_used_at`. The first accepted tool call does. `KOREOGRAF_MCP=0` turns the route off with 404. The tools match the stdio subcommand and the HTTP API. They include the `team_id` argument and `X-Team-Id`. They can launch what the token's role can already launch. `extra_vars` remain in the JSON and can contain secrets.

## Walkthrough

These commands assume a fresh Compose stack from the [quick start](../README.md#docker-compose), `curl`, and `jq`. Read the password before signing in. The server removes the file after the first successful sign-in of `admin`. The playbook is the demo in this repository. The HTTP calls succeed even when that playbook later fails.

```bash
BASE=http://127.0.0.1:8080
PASS=$(docker compose cp koreograf:/var/lib/koreograf/initial-admin-password - | tar -xO)
JAR=/tmp/koreograf.cookies
rm -f "$JAR"

LOGIN=$(curl -fsS -c "$JAR" -H 'content-type: application/json' \
  --data "$(jq -n --arg username admin --arg password "$PASS" '{username:$username, password:$password}')" \
  "$BASE/api/v1/login")
TEAM=$(jq -r '.teams[] | select(.name=="Plattform") | .id' <<<"$LOGIN")

api() {
  curl -fsS -b "$JAR" -H "X-Team-Id: $TEAM" -H 'content-type: application/json' "$@"
}

PROJECT=$(api -X POST "$BASE/api/v1/projects" --data "$(jq -n '{
  name: "Koreograf",
  source_type: "git",
  source: "https://github.com/koreograf/koreograf.git",
  revision: "v0.1.0-alpha.4"
}')")
PROJECT_ID=$(jq -r .id <<<"$PROJECT")
api -X POST "$BASE/api/v1/projects/$PROJECT_ID/sync"

INVENTORY=$(api -X POST "$BASE/api/v1/inventories" --data "$(jq -n '{
  name: "Local",
  body: "localhost ansible_connection=local\n"
}')")
INVENTORY_ID=$(jq -r .id <<<"$INVENTORY")

CREDENTIAL=$(api -X POST "$BASE/api/v1/credentials" --data "$(jq -n '{
  name: "Deploy key",
  kind: "ssh",
  secret: {username: "deploy", private_key: "replace-with-a-private-key"}
}')")
CREDENTIAL_ID=$(jq -r .id <<<"$CREDENTIAL")

TEMPLATE=$(api -X POST "$BASE/api/v1/templates" --data "$(jq -n \
  --arg project_id "$PROJECT_ID" \
  --arg inventory_id "$INVENTORY_ID" \
  --arg credential_id "$CREDENTIAL_ID" '{
  name: "Demo site",
  tool: "ansible",
  project_id: $project_id,
  inventory_id: $inventory_id,
  credential_ids: [$credential_id],
  entrypoint: "examples/demo/site.yml",
  extra_vars: {},
  spec: {job_type: "run"},
  update_on_launch: false
}')")
TEMPLATE_ID=$(jq -r .id <<<"$TEMPLATE")

JOB=$(api -X POST "$BASE/api/v1/templates/$TEMPLATE_ID/launch" --data '{"extra_vars":{}}')
JOB_ID=$(jq -r .id <<<"$JOB")

for _ in $(seq 1 60); do
  STATUS=$(curl -fsS -b "$JAR" "$BASE/api/v1/jobs/$JOB_ID" | jq -r .status)
  case "$STATUS" in
    successful|failed|canceled) break ;;
  esac
  sleep 2
done

curl -fsS -N -b "$JAR" "$BASE/api/v1/jobs/$JOB_ID/events?after=0"
curl -fsS -b "$JAR" "$BASE/api/v1/jobs/$JOB_ID/output"
```

`/output` is the kept log. It holds the first three quarters of the line limit and the last quarter, for stdout and for stderr. The default limit is 8000 lines. The download stops at 8 MiB. `GET /api/v1/jobs/{id}` includes `output_capped`. It is true when the download would stop at that cap. The response also includes a `gap` event with the omitted line count when the page leaves out the middle.

`GET /api/v1/jobs` lists the selected team's jobs, newest first. `limit` defaults to 25 and is capped at 100. `offset` skips rows. `q` searches the name, tool, status, and trigger. `status`, `tool`, `trigger`, and `template_id` filter exact values. `since` and `until` are RFC 3339 bounds on `created_at`, `started_at`, or `finished_at`. A job matches when any of the three falls inside the window. The response is `{"items": [...], "total": N, "total_capped": false}`. `total` counts the matches up to 10,000. `total_capped` is true when more than 10,000 jobs match. `offset` stops at that cap, so a page past it is empty. The bare array this route returned before is gone. Clients read `items`.

`GET /api/v1/activity` lists the selected team's activity entries, newest first. `actor`, `action`, and `object_type` filter exact values. `since` and `until` are RFC 3339 bounds on `created_at`. Paging uses `limit` (default 25, capped at 100) and `offset`. The response is `{"items": [...], "total": N}`. Each entry has `id`, `team_id`, `actor`, `action`, `object_type`, `object_id`, `object_name`, `result`, `created_at`, and `actor_created_by` (a username or `null`). `action` is one of `sync`, `create`, `update`, `delete`, `launch`, `cancel`, or `relaunch`. `result` is `success` or `failed`. `actor` is the username, or the existing system principal used for `launched_by` such as `schedule` or `hook:<name>`. `actor_created_by` names the human who created a service account. The activity view can then show it next to the service-account actor. Entries are append-only and visible to viewers of the team. They never contain credential material, tokens, passwords, private keys, `extra_vars`, raw error bodies, or credentials embedded in a source URL. Each team keeps its newest 10,000 entries. Older rows are pruned after each insert.

`GET /api/v1/me/tokens` lists the caller's personal API tokens without secrets. `POST /api/v1/me/tokens` takes `name`, an optional `scope`, and an optional `expires_in_days`. It returns the secret once. `scope` is `read` or `write`. When it is omitted, a new token is `write`. Any other value is 400 `token_scope_is_read_or_write`. The lifetime accepts `1` to `3650` days. When the field is omitted, a new token expires after 90 days. `0` or `null` creates a token without expiry. An out-of-range value is 400 `token_lifetime_out_of_range`. Existing tokens keep their write access and `null` expiry, so an upgrade does not lock anyone out. `DELETE /api/v1/me/tokens/{id}` revokes one token owned by the caller. Another user's id is 404. The secret starts with `koro_`, and the database stores only a hash. Names follow the same 120-character limit as other names.

`POST /api/v1/login` takes `username` and `password` and returns 200 with the session cookie. A rejected sign-in returns 401 and `invalid_username_or_password` for a wrong password, an unknown user, an empty password, and a directory failure. After five failures for one username and client address within a minute, the next attempt returns 429 `too_many_sign_in_attempts`. It carries `Retry-After` in seconds and `vars.seconds`. This applies to every username, even with the right password. A request without a session still returns `sign_in_is_required`. Creating a credential needs an owner. Launch returns 202 and needs a JSON object. `extra_vars` is that object, or `{}`.

On a machine without Compose, read `data/initial-admin-password` instead of `docker compose cp`. Use the same JSON.

## Errors

API errors are `{"error": "<key>"}` with optional `vars`. A missing team role is 403 `you_are_not_allowed_to_do_this`. An id that is unknown or belongs to another team is 404 `not_found`. Those responses do not say that an object belongs to another team. A client cannot tell a foreign id from a missing one. A non-administrator who saves a path project gets 400 `the_project_path_is_not_allowed` for both a missing directory and a disallowed path. Administrators keep the clearer `the_project_path_is_not_a_directory` for a missing directory. Sensitive and data paths remain `the_project_path_is_not_allowed`.

## Session responses

`GET /api/v1/me`, `PUT /api/v1/me`, and a successful `POST /api/v1/login` return one profile object. It has `id`, `username`, `display_name`, `auth_source`, `email`, `is_admin`, `teams`, and `memberships`. `email` is a string or `null`. Each team has `id`, `name`, `description`, `ldap_group` (string or `null`), `organization_id`, `organization_name`, and `role`. Each membership has `team_id`, `team_name`, `organization_id`, `organization_name`, `role`, and `source`. A local account that sets `password` must also send `current_password`. A missing or wrong value is 400 `current_password_is_wrong`. An LDAP account keeps its password in the directory.

`GET /api/v1/users` returns an array of account summaries. Each summary has `id`, `username`, `display_name`, `auth_source`, `email`, `is_admin`, `disabled`, `created_at`, and `team_count`. `POST /api/v1/users` returns 201 with that summary. `GET /api/v1/users/{id}` and `PUT /api/v1/users/{id}` return the summary plus `memberships`. `team_count` matches the length of that list. A display name is trimmed, cannot be empty, and may have at most 100 characters. A longer one is 400 `display_name_needs_at_most_100_characters`. A new password needs at least 8 characters.

`GET /api/v1/me/tokens` returns an array with `id`, `name`, `prefix`, `scope`, `created_at`, `last_used_at`, `expires_at`, and the derived `expired`. `expires_at` is an RFC 3339 timestamp or `null` for a token without expiry. `POST /api/v1/me/tokens` returns 201 with those fields without `expired`, plus the one-time `secret`. `last_used_at` is `null` until the token is used and moves at most once per minute. A `read` token may use `GET`, `HEAD`, and `OPTIONS`. Any other method answers 403 `token_is_read_only` before the route and does not update `last_used_at`. `GET /api/v1/admin/backup` and `GET /api/v1/runner/preflight` also answer that 403 for a read token, because the backup holds `secret.key` and the preflight refreshes cached state. A request with an expired bearer token answers 401 `token_expired` before any team or admin check. It does not update `last_used_at`. An unknown token still answers 401 `sign_in_is_required`.

`GET /api/v1/me/sessions` returns the caller's browser sessions, newest activity first. Each session has `id`, `created_at`, `last_seen_at` (a string or `null`), `expires_at`, `user_agent` (a string or `null`), `source` (a string or `null`), and `current`. `user_agent` is the sign-in `User-Agent` header shortened to 512 characters. `source` is the recorded client address. A session created before those columns has `null` for both. Activity is `last_seen_at`, falling back to `created_at`. `current` is true for the session named by the request cookie and false for every session in a bearer request. Expired sessions are not listed. Without a query the route returns the plain array as before. `limit` and `offset` page the list and answer `sessions` plus `total`. The browser UI asks for 10 rows per page with `limit=10`, and `limit` is capped at 100. `DELETE /api/v1/me/sessions?others=1` answers 204 and ends every other session of the caller while keeping the current one. `DELETE /api/v1/me/sessions/{id}` answers 204 for a session owned by the caller and 404 for another user's id. Revoking the current session also sends the cleared `koreograf_session` cookie, so the next request is 401. A session row keeps only a SHA-256 hash of the cookie token in the database. No response, log line, or activity entry contains the token or its hash.

Every response under `/api` carries `Cache-Control: no-store`, including `GET /api/v1/me`, the session and token lists, and an error.

## Service accounts

A service account is a user with `auth_source` `service`. It has no password and no session. `POST /api/v1/login` with its username answers 401 `invalid_username_or_password` for any password. A team owner or an instance administrator creates one with `POST /api/v1/service-accounts`:

```json
{"username": "ci-deploy", "display_name": "CI deploy", "teams": [{"team_id": "<id>", "role": "operator"}]}
```

`teams` needs at least one entry, and a role is `viewer`, `operator`, or `owner`. The role must not exceed the caller's role in that team. An administrator may grant any role. `is_admin` is accepted only as `false`. A true value is 400 `a_service_account_is_never_an_administrator`. The route answers 201 with the account and its `memberships`. A caller below the owner role of every listed team is 403. The same accounts appear under `/api/v1/users`. `PUT /api/v1/users/{id}` can change the display name and `disabled`, but refuses `is_admin: true` and any password.

`GET /api/v1/service-accounts` lists accounts the caller may manage. An administrator sees all, and a team owner sees the accounts that belong to a team they own. Each entry has `id`, `username`, `display_name`, `auth_source`, `disabled`, `created_at`, `created_by` (a user id or `null`), `created_by_username` (a username or `null`), and `team_count`. `GET /api/v1/service-accounts/{id}` adds `memberships`. `DELETE /api/v1/service-accounts/{id}` is administrator-only and removes the account, its memberships, and its tokens. Only an administrator can disable or delete the account. A team owner can remove it from a team. A team owner removes the account from a team with the existing `DELETE /api/v1/teams/{id}/members/{user_id}`.

Tokens use the same `api_tokens` table and rules as personal tokens. `GET /api/v1/service-accounts/{id}/tokens` lists them. `POST` takes the same `name`, `scope`, and `expires_in_days` as `POST /api/v1/me/tokens` and returns 201 with the one-time `secret`. `DELETE /api/v1/service-accounts/{id}/tokens/{token_id}` answers 204. The default lifetime is 90 days. `0` or `null` means no expiry, and the secret is stored only as a hash. To rotate, create a new token and revoke the old one. Token routes are visible to an administrator and to a team owner of every team the account belongs to. A service-account bearer token is 403 on every service-account and personal-token management route. A non-administrator can only add the account to another team when they already own every team it belongs to.

Disabling the account through `PUT /api/v1/users/{id}` makes its tokens answer 401, and deleting the account cascades the token rows. A personal token on a disabled human account behaves the same way. Deleting the human who created a service account only clears `created_by`. The account and its tokens keep working. LDAP sign-in and group sync never update, disable, or delete a service account.

## Catalog responses

`GET /api/v1/teams` returns an array with `id`, `name`, `description`, `ldap_group` (string or `null`), `organization_id`, `organization_name`, `role`, and `created_at`. `POST /api/v1/teams` returns 201 and `PUT /api/v1/teams/{id}` returns 200 with the same object without `role`. `GET /api/v1/teams/{id}/members` returns an array with `user_id`, `username`, `display_name`, `role`, and `source`. `POST` adds one member and returns 201 with `user_id` and `role`. `DELETE /api/v1/teams/{id}/members/{user_id}` removes another member. A caller cannot remove their own membership, including an administrator. That answers 400 `you_cannot_remove_yourself_from_the_team`.

`GET /api/v1/organizations` returns an array with `id`, `name`, `description`, and `created_at`. `GET /api/v1/organizations/{id}` adds `teams`, an array of the team objects above without `role`. `POST /api/v1/organizations` returns 201 and `PUT /api/v1/organizations/{id}` returns 200 with the object without `teams`.

`GET /api/v1/projects` returns an array, and `GET /api/v1/projects/{id}` returns one project. Each project has `id`, `team_id`, `organization_id`, `organization_name`, `name`, `source_type`, `source`, `revision`, `credential_id` (string or `null`), `created_at`, `team_ids`, `last_sync_at`, `last_sync_commit`, `last_sync_status`, and `last_sync_by`. `source` masks credentials in a git address. `credential_id` is `null` when the project belongs to another team. `POST /api/v1/projects` returns 201 with that object. When `PUT` changes `source_type`, `source`, or `revision`, the response adds `sync`. Otherwise it has no `sync` key. `POST /api/v1/projects/{id}/sync` returns `{ "path": "..." }`.

`GET /api/v1/inventories` returns an array of summaries. Each summary has `id`, `team_id`, `name`, `created_at`, `source_kind`, `source`, `credential_id` (string or `null`), `source_count`, `sources`, `host_count`, `group_count`, `last_sync_at`, `last_sync_status`, and `last_sync_by`. Each entry in `sources` has `id`, `name`, `kind`, `source`, `credential_id` (string or `null`), and `host_count`, but no `body`. `GET /api/v1/inventories/{id}` returns one summary. `PUT /api/v1/inventories/{id}` and `POST /api/v1/inventories` return 200 or 201 with the summary plus `body` and `hosts`. Each entry in `sources` then also has `body`. `POST /api/v1/inventories/import` and `POST /api/v1/inventories/netbox` return 201 with that detail.

`GET /api/v1/credentials` returns an array with `id`, `name`, `kind`, `created_at`, and `usages`. `GET /api/v1/credentials/{id}` and `PUT /api/v1/credentials/{id}` return `id`, `name`, `kind`, `created_at`, `fields`, `set`, and `usages`. `POST /api/v1/credentials` returns 201 with `id`, `name`, and `kind`. Every usage has `inventory_id`, `inventory_name`, `source_id`, `source_name`, `project_id`, and `project_name`. The inventory fields are `null` for a project usage, and the project fields are `null` for a source usage.

`GET /api/v1/environments` returns an array. `GET /api/v1/environments/{id}` returns one environment with `id`, `team_id` (string or `null`), `organization_id` (string or `null`), `name`, `tool`, `image`, `pull_policy`, `network`, `description`, `created_at`, `scope`, `organization_name`, and `team_name`. `POST /api/v1/environments` returns 201 and `PUT /api/v1/environments/{id}` returns 200 with that object.

`GET /api/v1/overview` returns `runner_mode`, `runtime` (string or `null`), `preflight` (the preflight object for an administrator, otherwise `null`), `import` (object or `null`), `ldap`, `cache_bytes`, `jobs`, `deliveries`, `workflow_id`, `workflow_name`, `hook_id`, and `hook_name`. Each value is a string or `null`. `counts` is the compact team-scoped onboarding count: `projects`, `inventories`, and `templates`, each a non-negative integer. The response also returns `glance` with these entries:

- `jobs`: `running`, `pending`, `oldest_pending_at`, `failed_24h`, `successful_24h`, `finished_24h`, `items`, and `failed_items`.
- `concurrency`: `team_running`, `team_limit`, `global_running`, and `global_limit`.
- `schedules`: `next_run_at`, `missed_count`, and `items`.
- `hosts`: `failed`, `stale`, `stale_after_days`, and `items`.
- `syncs`: `projects` and `inventories`.
- `workflows`: `running`, `failed`, `failed_window_hours`, and `items`.
- `recent_templates`: at most five entries with `id`, `name`, `tool`, and `last_launched_at`.

Every list is scoped by `X-Team-Id`. `concurrency.global_running` is the one instance-wide count. `jobs.items` lists running jobs before pending jobs. It lists the newest running job first and the oldest pending job first, within the same limit. `jobs.failed_24h`, `jobs.successful_24h`, and `jobs.finished_24h` count jobs whose `finished_at` is in the last 24 hours. `finished_24h` includes successful, failed, and canceled jobs. `jobs.failed_items` lists at most five failed or canceled jobs from that window, newest finish first. It includes jobs that are not among the newest `items`. Each job entry has `id`, `name`, `status`, `tool`, `created_at`, and `finished_at` (string or `null`). A viewer receives `[redacted]` for secret-looking keys in each job's `extra_vars` and `parameters.extra_vars`, as on a job. Operators and owners receive the stored values. Each sync entry has `id`, `name`, `kind`, and `last_sync_at`. The `kind` is a project source type such as `git`, or an inventory source kind such as `project` or `netbox`. `hosts.stale_after_days` is seven. A host is stale when its latest result is older than that. Only hosts whose inventory still exists are counted and listed. Per-host history keeps its rows after the inventory is deleted. `workflows.failed` counts failed runs that finished in the last `failed_window_hours` (24). `recent_templates` lists distinct templates from the team's finished jobs in the last 30 days, newest finish first. `last_launched_at` is that finish time. When fewer than three are available, the list fills with the team's newest templates. Those entries carry `last_launched_at: null`. The overview treats a pending job as needing attention once it has waited 30 minutes. The glance reads database rows and the cache, never `/metrics`. `runtime` and `cache_bytes` can be up to 60 seconds old.

`GET /api/v1/dashboard` returns `range_days`, `timezone`, `from`, `to`, `series`, `totals`, `by_template`, and `cache`. A `days=1` request returns 24 hourly entries. Every other range returns one entry per day. Each series entry has `date`, `started`, `successful`, `failed`, and `canceled`. Hourly entries also carry `hour` (0–23). The daily form omits it. `totals` has `started`, `finished`, `successful`, `failed`, `canceled`, and `mean_duration` (whole seconds) for the range. `by_template` lists the team's templates with finished jobs in the range. Each entry has `name`, `runs`, `failed`, and `avg_duration` (whole seconds). The list is sorted by failures, then runs, then name. `cache` has `collections`, `roles`, and `tofu_bytes`. `GET /api/v1/cache` returns `collections_bytes`, `roles_bytes`, `tofu_bytes`, `collections`, `roles`, and `note`. Each collection or role entry has `name` and `version`. The cache values can be up to 60 seconds old. `GET /api/v1/cache/entries` needs an owner and returns `entries`, `note`, and `refreshing`. Each entry has `kind` (`collection`, `role`, or `provider`), `name`, `version`, `commit`, `path` (relative to `data/cache/<team>/`), `size`, and `modified_at`. `refreshing` is true until the first background scan is complete. Until then, `entries` can be empty. `DELETE /api/v1/cache/entries/{path}` needs an owner and removes that one entry with the same busy-job, symlink, maintenance, and activity rules as `DELETE /api/v1/cache`. Unknown entries answer 404 `not_found`. Traversal, absolute paths, encoded separators, symlinks, and paths outside the disposable roots answer 400 `invalid_cache_entry`. `GET /api/v1/plugins` returns an array with `id` and `summary`.

## Work responses

`GET /api/v1/templates` returns an array, and `GET /api/v1/templates/{id}` returns one template. A template of another team answers 404. `POST /api/v1/templates` returns 201 and `PUT /api/v1/templates/{id}` returns 200 with one template. The template has `id`, `team_id`, `name`, `description`, `tool`, `project_id` (string or `null`), `inventory_id` (string or `null`), `credential_id` (string or `null`), `credential_ids`, `environment_id` (string or `null`), `no_environment`, `entrypoint`, `extra_vars` (object), `spec` (object), `created_at`, `update_on_launch`, `prompt_on_launch`, `prompt_fields` (array), `group_id` (string or `null`), and `fact_cache` (boolean). A viewer receives `[redacted]` instead of an `extra_vars` value whose key looks secret, at any depth and case-insensitively. Operators and owners receive the stored value. The keys are names containing `password`, `passwd`, `secret`, `token`, `api_key`, `private_key`, `passphrase`, or `authorization`, plus `pass` and `ansible_*pass*`. Names ending in `_id`, `_ids`, or `_name` are exempt. A template belongs to at most one group. Sending `group_id` replaces the group. `null` makes the template ungrouped. Omitting it keeps the current group on `PUT` and means none on `POST`. `credential_ids` is the list of attached credentials. Without links it holds the single `credential_id`, or an empty array. `prompt_fields` lists the fields the launch dialog may replace. A non-empty list is authoritative. An empty array with `prompt_on_launch` false offers no override fields. `DELETE /api/v1/templates/{id}` answers 204, or 409 `template_is_in_use` with the names of the workflows and hooks that still use it in `vars.names`.

A missing group or a group of another team answers 400 `template_group_is_missing`.

`GET /api/v1/template-groups` returns the team's groups ordered by `position` then `name`. `GET /api/v1/template-groups/{id}` returns one group and answers 404 for another team. A group has `id`, `team_id`, `name`, and `position`. `POST /api/v1/template-groups` answers 201. `PUT /api/v1/template-groups/{id}` replaces `name` and `position` and answers 200. `DELETE /api/v1/template-groups/{id}` answers 204. `PUT /api/v1/template-groups` takes `{"groups": [{"id": "…", "name": "…"}, {"name": "…"}]}` as the complete ordered list. It saves the list in one transaction. Omitted groups are deleted, and kept groups are renamed and positioned in list order. Entries without an `id` are created, and an `id` that is already gone is skipped. A duplicate name in the list, on create, or on update answers 400 `that_name_is_already_used_in_this_team`. A rejected batch stores nothing. Deleting a group clears `group_id` on its templates. The templates stay and become ungrouped. Group names are case-sensitive, so `Kubernetes` and `kubernetes` may both exist in one team. `position` is an integer from `0` to `2147483647`. It defaults to `0` on create and keeps its value when a `PUT` omits it. A stored negative left by an older release becomes `0` on that update. A value outside that range, including a negative one, answers 400 `position_is_out_of_range` and stores nothing. The create and update response reports the stored position, so it matches a later `GET`. Listing needs Viewer. Writing needs Operator.

`POST /api/v1/templates/{id}/launch` and `POST /api/v1/jobs/{id}/relaunch` answer 202 with a job. `POST /api/v1/jobs/{id}/cancel` answers 200 with the job for a pending or running job. It answers 409 `job_is_not_running` for a job that is already `successful`, `failed`, or `canceled`. A job has `id`, `team_id`, `template_id` (string or `null`), `workflow_job_id` (string or `null`), `workflow_node_id` (string or `null`), `name`, `tool`, `status`, `extra_vars` (object), `launched_by`, `trigger`, `started_at` (string or `null`), `finished_at` (string or `null`), `created_at`, `parameters` (object), and `failed_hosts` (array of strings). A viewer receives `[redacted]` for secret-looking `extra_vars` keys as on a template, including `parameters.extra_vars`. Operators and owners receive the stored values. A relaunch copies the stored `parameters`, refreshes the inventory and credentials against the current database, and stores `parameters.source_job_id` on the new row. A source that is `pending` or `running` answers 400 `only_a_failed_or_canceled_job_can_be_relaunched`. `successful`, `failed`, and `canceled` are accepted. `GET /api/v1/jobs/{id}` adds `events`, `ansible_events`, `tofu_events`, and `output_capped` (boolean). Each event has `id` (number), `ts`, `stream`, and `line`. `ansible_events` is an array of `{"id": …, "ts": …, "event": {…}}` for an Ansible job. It is an empty array for every other job or a job without structured capture. `tofu_events` has the same shape for an OpenTofu job and is empty for every other job or a job without structured capture. The `event` object is the structured format in [Jobs](jobs.md#structured-ansible-output) or [Jobs](jobs.md#structured-opentofu-output). The `ansible` and `tofu` rows are not part of `events`. `GET /api/v1/jobs` returns `{"items": [...], "total": N, "total_capped": false}` with the job objects without `events`, `ansible_events`, `tofu_events`, and `output_capped`. `total` is a number capped at 10,000. `total_capped` is true when more than 10,000 jobs match. A page past the cap is empty. `GET /api/v1/jobs/{id}/events` sends `log` events whose data has `id` (number), `ts`, `stream`, and `line`. It sends `ansible` events whose data has `id` (number), `ts`, and the structured `event` object, and `tofu` events with the same shape. It sends one `end` event whose data has `status` and `finished_at` (string or `null`). `GET /api/v1/jobs/{id}/output` contains only the `stdout`, `stderr`, and `system` lines.

`GET /api/v1/jobs/{id}/ansible?host=<name>` returns the stored task detail for one host of an Ansible job. It has `host`, `events`, `truncated`, and `reason` (a key or `null`). It reads `ansible-events.jsonl` from the job work directory, so it can show a host whose result was past the 2,000-event structured cap. Every `events` entry is one structured event in the format above. A `host_result` for that host comes with its `task_start` header once, and no other host appears. The response holds at most 500 events and 1 MiB. It sets `truncated` when more matched events exist. A missing or pruned sidecar answers an empty `events` array with `reason` `ansible_events_unavailable`. A sidecar without that host answers `host_not_in_ansible_events`. When the bounded scan reaches its limit before the first match, the reason is `ansible_events_scan_limited` and `truncated` is true. These are 200 responses. At most four sidecar reads run at once. The route is Viewer-gated. It reads the sidecar without following a symlink. It applies the same field bounds, `no_log` censoring, and work-path scrub as the live capture. A missing `host` query answers 400 `invalid_query_parameter`. An unknown or invalid job id answers 404 `not_found`.

`GET /api/v1/workflows` returns an array. Each workflow also carries `last_run_id`, `last_run_status`, and `last_run_at` when it has a run. The three fields are omitted otherwise. `GET /api/v1/workflows/{id}`, `POST /api/v1/workflows`, and `PUT /api/v1/workflows/{id}` return one workflow with `id`, `team_id`, `name`, `description`, `graph` (object), `created_at`, and `version` (number). `version` starts at 1 and grows by one on every save. Send the version you loaded in `PUT`. A stale version answers 409 `workflow_changed` with the current `version` in `vars` and writes nothing. A `PUT` without `version` is accepted for older clients and writes without that check. A viewer receives `[redacted]` for secret-looking keys in a node's `overrides.extra_vars` in `graph`, as on a template `extra_vars`. Operators and owners receive the stored values. `DELETE /api/v1/workflows/{id}` answers 204, or 409 `workflow_is_in_use` with the names of the hooks that still use it in `vars.names`. Before the delete, Koreograf cancels every `pending` or `running` run of that workflow and stops every open job linked to its runs, including a relaunch whose original run has finished. `POST /api/v1/workflows/{id}/launch` answers 202. `GET /api/v1/workflow-jobs/{id}` answers 200 with a workflow job. The job has `id`, `workflow_id` (string or `null`), `team_id`, `name`, `status`, `extra_vars` (object), `launched_by`, `trigger`, `created_at`, `finished_at` (string or `null`), `graph` (object), and `nodes`. `graph` is the graph stored when the run started. A later save of the workflow does not change it. An empty stored graph stays empty. A run from before that snapshot uses the current workflow graph when the workflow still exists. A viewer receives `[redacted]` for secret-looking keys in the run's `extra_vars` and in the node `overrides.extra_vars` of `graph`. Operators and owners receive the stored values. Each node has `node_id`, `phase`, `job_id` (string or `null`), `job_name` (string or `null`), `tool` (string or `null`), `started_at` (string or `null`), `finished_at` (string or `null`), and `job_created_at` (string or `null`).

`GET /api/v1/workflow-jobs?workflow_id={id}` returns the runs of that workflow as an array of summaries, newest first. Each summary has `id`, `workflow_id`, `team_id`, `name`, `status`, `launched_by`, `trigger`, `created_at`, and `finished_at`. Omitting `workflow_id` lists the runs of the team. The list is capped at 100. `POST /api/v1/workflow-jobs/{id}/cancel` cancels a running run and its child jobs. It then answers 200 with the run. `POST /api/v1/workflow-jobs/{id}/relaunch` takes `{}`, starts the whole run again from the current workflow and the stored extra variables, and answers 202 with the new run. A run that has not finished answers 400 `only_a_finished_workflow_run_can_be_relaunched`. Relaunching from the failed nodes only is not supported.

`GET /api/v1/hooks` returns an array. `POST /api/v1/hooks` returns 201 and `PUT /api/v1/hooks/{id}` returns 200 with one hook. The hook has `id`, `team_id`, `name`, `token`, `match_alertname`, `match_status`, `template_id` (string or `null`), `workflow_id` (string or `null`), `extra_vars` (object), `enabled`, and `created_at`. `token` is a non-empty string for a caller who may operate the team and an empty string for a viewer. A viewer receives `[redacted]` for secret-looking keys in `extra_vars`. Operators and owners receive the stored values. `DELETE /api/v1/hooks/{id}` answers 204. A template or workflow that a hook still uses cannot be deleted until that hook is deleted or retargeted. `POST /api/v1/hooks/{id}/test` answers 202. `POST /hooks/{id}/{token}` answers 200 with `status`, `summary`, `job_id` (string or `null`), and `workflow_job_id` (string or `null`). A template target sets `job_id`, and a workflow target sets `workflow_job_id`. `GET /api/v1/hooks/deliveries` returns the newest deliveries of the header team, newest first and at most 30. Each delivery has `id`, `hook_id`, `hook_name`, `status`, `summary`, `job_id` (string or `null`), `workflow_job_id` (string or `null`), and `created_at`. `GET /api/v1/hooks/{id}/deliveries` returns the same list and ignores `{id}`.

## Request bodies

Names are at most 120 characters after trimming. A name needs at least one character that is neither whitespace nor invisible. A value that is empty, whitespace, or only invisible characters answers 400 `name_is_missing_or_too_long`. Control characters, bidirectional controls, and invisible format characters answer 400 `the_name_has_invalid_characters`. The rejected set is U+00AD, U+061C, U+115F, U+1160, U+180E, U+200B to U+200F, U+202A to U+202E, U+2060 to U+206F, U+2800, U+3164, U+FEFF, and U+FFA0. Default-ignorable code points never count as the visible character, even though text next to them may keep them. Those points are U+034F, U+17B4, U+17B5, U+180B to U+180F, U+1BCA0 to U+1BCA3, U+1D173 to U+1D17A, U+FE00 to U+FE0F, U+FFF0 to U+FFFB, and U+E0000 to U+E0FFF. Letters, digits, accents, and emoji stay valid. A lone U+FE0F or tag character is not a name. A presentation selector after ❤ and a tag sequence such as the Scotland subdivision flag keep working. U+200D is rejected everywhere, so an emoji ZWJ sequence such as 👨‍👩‍👧 is invalid. A single emoji, a skin-tone modifier, a keycap sequence, and a regional-indicator flag stay valid. A record that already stores a rejected character keeps its value and stays readable. Its next update has to replace that character. Descriptions keep their rule: bidirectional controls answer 400 `the_value_contains_invalid_characters`. Invisible format characters are allowed, because prose with a zero-width character does not create a blank-looking label or two records that look identical. Empty optional strings are omitted.

### Projects

| Field | Required | Notes |
| --- | --- | --- |
| `name` | yes | |
| `source_type` | yes | `path` or `git` |
| `source` | yes | Directory inside the server, or a git address |
| `revision` | no | Branch, tag, or commit. Empty follows the default branch |
| `organization_id` | no | Defaults to the organization of `X-Team-Id` |
| `team_ids` | no | Empty gives the project to every team in the organization |
| `credential_id` | no | One `scm` credential of the same team or of an assigned team. Git projects use it for Sync and update on launch |

`PUT /api/v1/projects/{id}` accepts `name`, `source_type`, `source`, `revision`, `organization_id`, `team_ids`, and `credential_id`. An omitted field keeps its value. An empty `credential_id` clears it. The name, source type, source, and revision use the same validation as `POST`. Only an administrator can move a project to another organization. When `source_type`, `source`, or `revision` changes, the old checkout is discarded and a git project is synced again. That response is the project plus `sync`: `{"ok": true, "path": "..."}` or `{"ok": false, "error": "...", "vars": {...}}`. A failed sync keeps the new values and answers 200. The error is in `sync`. Path projects are described in [Jobs](jobs.md#path-projects).

### Inventories

| Field | Required | Notes |
| --- | --- | --- |
| `name` | yes | |
| `body` | no | Static INI or YAML text when `sources` is omitted |
| `sources` | no | Replaces `body`. Each item is one source |

A source has `kind` `ini`, `project`, or `netbox`.

| Kind | Fields |
| --- | --- |
| `ini` | `name`, `body` (the inventory text) |
| `project` | `name`, `project_id`, `path` relative to that project |
| `netbox` | `name`, required `credential_id` (a NetBox credential of the same team), and optionally `validate_certs` (default true), `group_by`, `group_names_raw` (default false), `load_config_context` (default false), `max_hosts` (default 2000, at most 10000), `query_filters`, `virtual_machines` (default true). The address always comes from the credential. A credential needs a `url`; one without it is rejected with 400 `netbox_needs_an_address`. `api_endpoint` is deprecated: it may be empty or must match the credential address, otherwise 400 `netbox_endpoint_must_match_credential`. `token` is deprecated and no longer creates a credential; a request with a token and no `credential_id` answers 400 `netbox_token_needs_a_credential`. With a credential, only an owner may change `validate_certs` |

A static `ini` or `yaml` body is limited to 10000 hosts, 10000 groups, and 1000000 bytes. The limit applies to `POST /api/v1/inventories`, `PUT /api/v1/inventories/{id}`, and a static source added or updated through `/api/v1/inventories/{id}/sources`. A body over the host limit answers 400 `inventory_has_too_many_hosts` with the limit in `vars.max`. A body over the group limit answers 400 `inventory_has_too_many_groups` with the limit in `vars.max`. A body over the byte limit answers 400 `inventory_body_is_too_large` with the limit in `vars.max_bytes`. A YAML body that does not parse answers 400 `inventory_yaml_is_invalid` with the 1-based line in `vars.line`. An INI body that does not parse answers 400 `inventory_ini_is_invalid` with the same line key. Nothing is stored for a rejected body. A static NetBox filter without a value answers 400 `filter_line_is_invalid` with the row in `vars.line`.

`PUT /api/v1/inventories/{id}/sources/{source_id}` takes the fields of the stored kind. An omitted field keeps its value. For `ini` that is `name` and `body`. For `project` that is `name`, `project_id`, and `path`. For `netbox` that is `name`, `credential_id`, `validate_certs`, `group_by`, `group_names_raw`, `load_config_context`, `max_hosts`, `query_filters`, and `virtual_machines`. A stored `ca_file` from an older release is ignored. A non-empty `credential_id` switches the source to that credential. `api_endpoint` and `token` are still accepted for older clients but deprecated. A non-empty `api_endpoint` must match the credential address, and `token` never creates a credential. A used credential pins the source to its URL, so a mismatched `api_endpoint` answers 400 `netbox_endpoint_must_match_credential`. Only an owner may change `validate_certs` then. The token is never returned. A field of another kind or an unknown field answers 400. The source keeps its id and position. A changed project or NetBox source is fetched again before the response. Its `sync` carries `ok`, `before`, and `after` host counts (numbers) next to `collisions`, `warnings`, and `dropped_vars` (arrays of strings). A failed fetch keeps the previous contents and answers with the error. `PUT /api/v1/inventories/{id}` changes the name and may replace the body of a single static source.

`POST /api/v1/inventories/{id}/sources` and `DELETE /api/v1/inventories/{id}/sources/{source_id}` return 200 with the inventory detail. `POST /api/v1/inventories/{id}/sources/{source_id}/sync` and `POST /api/v1/inventories/{id}/sync` return the detail plus `collisions`, `warnings`, and `dropped_vars`. They update the inventory-level `last_sync_at`, `last_sync_status`, and `last_sync_by`. A failed sync records `failed` and the actor and keeps the previous successful time. `GET /api/v1/inventories/{id}/sources/{source_id}` returns one source with `id`, `inventory_id`, `name`, `kind`, `source`, `credential_id` (string or `null`), `host_count` (number), and `body`.

`POST /api/v1/inventories/import` takes `project_id`, `path`, and an optional `name`. `POST /api/v1/inventories/netbox` takes the same NetBox fields as a source, with `name` required and `credential_id` required. `POST /api/v1/inventories/netbox/preview` and `POST /api/v1/inventories/netbox/test` take `credential_id` and use the credential address and token. The browser never sends a token. Test returns `version`. Preview returns `host_count` (number), `groups` with `name` and `host_count` (number), `sample_host` with `name` and `vars` (object) or `null`, and `collisions`, `warnings`, and `dropped_vars` (arrays of strings). A `max_hosts` above 10000 or below 1 answers 400 `netbox_host_limit_is_out_of_range`. Reaching the limit during a fetch answers 400 `the_netbox_host_limit_of_was_reached_raise_max_hosts` with the limit in `vars.limit`.

Every inventory source that uses a NetBox credential uses the same credential row. The source does not store the address. Changing `url` or `token` in `PUT /api/v1/credentials/{id}` applies to every source that references it on the next sync, preview, and connection test. A source saved by an older release with its own `api_endpoint` keeps working. The stored value is ignored and the credential address is used. An older auto-created `<name> Token` credential stays a normal credential with its name. It can be renamed. Deleting an inventory removes its sources and leaves every credential it referenced in place.

### Credentials

`POST /api/v1/credentials` takes `name`, `kind`, and `secret`. A NetBox credential needs a `token` and a `url`. The URL is `http` or `https`. A NetBox URL passes the same address policy on credential create and update, inventory source create and update, preview, and connection test. Loopback (`127.0.0.0/8`, `::1`), link-local and cloud metadata (`169.254.0.0/16`, `100.64.0.0/10`, `fe80::/10`, `fd00:ec2::254`), unspecified, multicast, broadcast, and IPv4-mapped forms of those answer 400 `netbox_endpoint_is_blocked`. The request is not made. The policy checks literal addresses and hostnames after a bounded DNS lookup. RFC1918 ranges and IPv6 unique-local addresses (`fc00::/7`) stay allowed because an internal NetBox is a supported deployment. A stored credential from an older release without a URL is disabled until an owner adds one. One credential of each kind can be attached to a template. Vault may repeat when each `vault_id` is unique, and only one vault credential may omit the id. `credential_ids` on a template is the list. `credential_id` is the single-id form.

| Kind | `secret` fields |
| --- | --- |
| `ssh` | `private_key` or `password`, one of them required. Optional `username`, `passphrase`, `become_method` (`sudo`, `su`, `pbrun`, `pfexec`, `doas`, `dzdo`, `ksu`, `runas`), `become_username`, `become_password` |
| `vault` | `password` required. Optional `vault_id` |
| `scm` | `private_key` or `password`. Optional `username`, `passphrase`. Used by a project's Sync, update on launch, and the Galaxy step of its Ansible jobs. Without a username, a token uses `oauth2` for GitLab and `x-access-token` for GitHub |
| `net` | `username` or `password`. Optional `private_key`, `authorize_password` |
| `aws` | `access_key`, `secret_key`. Optional `security_token` |
| `azure` | `subscription_id`, `client_id`, `secret`, `tenant` |
| `gce` | `service_account`, a JSON object encoded as a string |
| `vmware` | `host`, `username`, `password` |
| `openstack` | `auth_url` (`https`), `project`, `username`, `password`. Optional `domain` |
| `registry` | `host`, `username`, `password` |
| `github`, `gitlab` | `token` |
| `galaxy` | `token`. Optional `url` |
| `kubernetes` | `host` (`https`), `token`. Optional `verify_ssl` |
| `insights` | `username`, `password` |
| `env` | An object of variable names to values |
| `netbox` | `token`, `url` (`http` or `https`). The inventory source takes the address and token from this credential |

`PUT /api/v1/credentials/{id}` takes `name`, an optional `secret` object, and optional `clear` (names of secret fields to drop). Omitting a stored secret keeps it. `GET /api/v1/credentials` and `GET /api/v1/credentials/{id}` include `usages`, a list of objects. Each object has `inventory_id`, `inventory_name`, `source_id`, `source_name`, `project_id`, `project_name`, `template_id`, and `template_name`. Each key is present and is a string or `null`. A source usage has `null` project and template fields. A project usage has `null` inventory and template fields. A template usage has `null` inventory, source, and project fields. `DELETE /api/v1/credentials/{id}` answers 409 `credential_is_in_use` with the names in `vars.names` while any source, project, template, or workflow node override still uses it.

### Environments

| Field | Required | Notes |
| --- | --- | --- |
| `name` | yes | |
| `image` | yes | An OCI reference `registry/repository[:tag][@digest]` with a lowercase repository that must contain the binaries for `tool` |
| `tool` | on create | `ansible`, `opentofu`, or `shell`. An existing legacy `any` row may be saved unchanged |
| `pull_policy` | no | `if_not_present` (default), `always`, or `never` |
| `network` | no | Empty keeps the container default |
| `description` | no | |
| `scope` | no | `team` (default), `organization`, or `global` |

`GET /api/v1/environments` and `GET /api/v1/environments/{id}` include `tool`. An image that is not an OCI reference answers 400 `image_is_not_a_reference` with `vars.field` set to `image`. A new environment without one of the three tools answers 400 `choose_a_tool_for_the_environment`. A legacy `any` environment keeps that tool only when the image is unchanged. A create or an image change needs one of the three. A template may only use an environment whose tool is `any` or matches the template's tool. The API rejects a mismatch with `the_execution_environment_is_for_another_tool`.

On the first start the database gets one global environment per tool and the matching defaults, unless `KOREOGRAF_SEED_ENVIRONMENTS` is off. The step is idempotent and records that it ran, so a renamed or deleted seeded environment is not created again. A launch that needs a container and finds no default answers 400 `no_default_execution_environment` with `vars.tool`.

### Templates

| Field | Required | Notes |
| --- | --- | --- |
| `name` | yes | |
| `description` | no | |
| `tool` | yes | `ansible`, `opentofu`, or `shell` |
| `project_id` | no | |
| `inventory_id` | no | |
| `credential_id` | no | One id. Ignored when `credential_ids` is present |
| `credential_ids` | no | |
| `environment_id` | no | Must match `tool`, or be a legacy `any` environment. Empty means the tool default |
| `no_environment` | no | Default false. True with an empty `environment_id` runs on the controller when this machine has the tool; otherwise the tool default applies |
| `entrypoint` | for ansible and opentofu | Playbook path, or the OpenTofu module directory |
| `extra_vars` | no | Object. Default `{}` |
| `spec` | no | Object. Default `{}` |
| `update_on_launch` | no | Default true. Git projects only |
| `prompt_on_launch` | no | Default false. With an empty `prompt_fields`, the launch dialog asks for every field the tool supports: inventory, credentials, limit, tags, skip tags, job type, verbosity, and extra variables for Ansible; credentials, the action, and extra variables for OpenTofu; credentials and extra variables for Shell |
| `prompt_fields` | no | Default `[]`. Array of fields the launch dialog may replace: `inventory`, `credentials`, `extra_vars`, `limit`, `tags`, `skip_tags`, `job_type`, `verbosity`, and `action`. An unknown name answers 400 `unknown_prompt_field` with `vars.field`; known keys that do not fit the tool are ignored. `action` is OpenTofu-only, the Ansible spec keys and `inventory` are Ansible-only, and Shell accepts only `credentials` and `extra_vars`. A non-empty list is authoritative even when `prompt_on_launch` is true, so the launch dialog offers exactly that subset |
| `group_id` | no | Group id in this team, or `null` for ungrouped. The field replaces the group, and an omitted field keeps it on `PUT` |
| `fact_cache` | no | Default false. Ansible only. True keeps gathered facts per team and inventory under `data/cache/<team>/facts/<inventory>` and loads them into `hostvars` for hosts outside `--limit`. Entries expire after 86400 seconds |

A `PUT` replaces the stored template. `no_environment` and `fact_cache` fall back to false when the body omits them. A migrated template that runs on the controller therefore needs `"no_environment": true` sent explicitly. Omitting the field switches that template to the tool default. In the container image `no_environment` is ignored and the tool default runs.

Ansible `spec`: `job_type` `run` or `check`, `tags`, `skip_tags`, `limit`, `diff` (boolean), `verbosity` from 0 to 4, `forks` from 1 to 50.

OpenTofu `spec`: `action` `plan` or `apply`.

Shell: `entrypoint` or `spec.script`. The script is written as `inline.sh`.

### Hooks

| Field | Required | Notes |
| --- | --- | --- |
| `name` | yes | |
| `match_alertname` | yes | |
| `match_status` | no | Default `firing` |
| `template_id` | no | One of template or workflow |
| `workflow_id` | no | |
| `extra_vars` | no | Object merged into the launch |

`PUT /api/v1/hooks/{id}` replaces those fields and keeps the token and the created time.

### Launch

`POST /api/v1/templates/{id}/launch` and `POST /api/v1/workflows/{id}/launch` take `{"extra_vars": {}}`. The value is an object. An optional `trigger` is `manual` (the default) or `assistant`. Any other value answers 400 `launch_trigger_is_unknown`. A template launch may also send `inventory_id`, `credential_ids`, an Ansible `spec` with `job_type`, `tags`, `skip_tags`, `limit`, and `verbosity`. For an OpenTofu template it may send a `spec` with `action` of `plan` or `apply`. Omit a field to keep the template value. An empty `inventory_id` clears it. An empty string in those Ansible spec fields clears that field. An OpenTofu `action` is never cleared. Any value other than `plan` or `apply` answers 400 `action_is_plan_or_apply`. Ansible fields on an OpenTofu launch, `action` on any other tool, and a known field that does not fit the tool answer 400 `launch_fields_are_only_for_ansible`. An unknown spec key such as `job_tags` answers 400 `unknown_launch_field` with the key in `vars.field`. Non-empty `extra_vars` and those override fields are accepted only in three cases. The template's non-empty `prompt_fields` contains that field, `prompt_on_launch` is on with an empty list, or the body sets `launch_with_options: true`. The flag is an explicit operator choice and unlocks every field the tool supports. Otherwise the answer is 400 `prompt_on_launch_is_off` when nothing is prompted. It is 400 `field_is_not_prompted` when some fields are prompted but this one is not. The template row's Launch with options action sends that flag. An empty body or empty `extra_vars` keeps the template. When accepted, `extra_vars` is merged onto the template values. Hooks and other trigger payloads still merge their extra vars without that flag. The template row is not changed. Workflow launch ignores those override fields and uses the graph.

`POST /api/v1/jobs/{id}/relaunch` takes the same override fields plus `only_failed_hosts`. The stored job parameters are the base instead of the template. An omitted field keeps the stored value, and an accepted `extra_vars` object merges onto the stored variables. The prompt rules use the current template, so a field that is not prompted there answers the same 400 keys as a launch. `only_failed_hosts` is Ansible-only and answers 400 `only_ansible_jobs_have_failed_hosts` for another tool. It answers 400 `no_failed_hosts_are_stored_for_this_job` when the job stored none. An empty body or empty `extra_vars` repeats the stored parameters.

| Method | Path |
| --- | --- |
| POST | `/api/v1/login`, `/api/v1/logout` |
| GET, POST | `/api/v1/users` |
| GET, PUT, DELETE | `/api/v1/users/{id}` |
| GET, PUT | `/api/v1/me` |
| GET | `/api/v1/overview`, `/api/v1/dashboard`, `/api/v1/runner`, `/api/v1/runner/preflight`, `/api/v1/teams` |
| POST | `/api/v1/teams` |
| PUT | `/api/v1/teams/{id}` |
| GET, POST | `/api/v1/teams/{id}/members` |
| DELETE | `/api/v1/teams/{id}/members/{user_id}` |
| GET, POST | `/api/v1/organizations` |
| GET, PUT | `/api/v1/organizations/{id}` |
| GET, POST | `/api/v1/projects`, `/api/v1/inventories`, `/api/v1/credentials`, `/api/v1/environments` |
| GET | `/api/v1/projects/{id}`, `/api/v1/inventories/{id}`, `/api/v1/credentials/{id}`, `/api/v1/environments/{id}` |
| PUT | `/api/v1/projects/{id}`, `/api/v1/inventories/{id}`, `/api/v1/credentials/{id}`, `/api/v1/environments/{id}` |
| DELETE | `/api/v1/projects/{id}`, `/api/v1/inventories/{id}`, `/api/v1/credentials/{id}`, `/api/v1/environments/{id}` |
| GET | `/api/v1/projects/{id}/contents` |
| POST | `/api/v1/projects/{id}/sync` |
| POST | `/api/v1/inventories/import`, `/api/v1/inventories/netbox`, `/api/v1/inventories/netbox/preview` |
| POST | `/api/v1/inventories/{id}/sync` |
| GET | `/api/v1/inventories/{id}/hosts` |
| GET | `/api/v1/inventories/{id}/hosts/{name}` |
| GET | `/api/v1/inventories/{id}/groups` |
| GET | `/api/v1/inventories/{id}/groups/{name}` |
| POST | `/api/v1/inventories/{id}/sources` |
| GET, PUT, DELETE | `/api/v1/inventories/{id}/sources/{source_id}` |
| POST | `/api/v1/inventories/{id}/sources/{source_id}/sync` |
| GET | `/api/v1/cache`, `/api/v1/cache/entries`, `/api/v1/plugins` |
| DELETE | `/api/v1/cache/entries/{path}` |
| GET, POST | `/api/v1/templates`, `/api/v1/workflows`, `/api/v1/hooks`, `/api/v1/jobs` |
| GET, PUT, DELETE | `/api/v1/templates/{id}` |
| GET, POST, PUT | `/api/v1/template-groups` |
| GET, PUT, DELETE | `/api/v1/template-groups/{id}` |
| PUT, DELETE | `/api/v1/workflows/{id}`, `/api/v1/hooks/{id}` |
| POST | `/api/v1/templates/{id}/launch`, `/api/v1/workflows/{id}/launch` |
| GET, POST | `/api/v1/templates/{id}/schedules`, `/api/v1/workflows/{id}/schedules` |
| GET | `/api/v1/schedules` |
| POST | `/api/v1/schedules/preview` |
| PUT, DELETE | `/api/v1/schedules/{id}` |
| POST | `/api/v1/schedules/{id}/enabled`, `/api/v1/schedules/{id}/missed` |
| GET | `/api/v1/jobs/{id}`, `/api/v1/jobs/{id}/output`, `/api/v1/jobs/{id}/ansible`, `/api/v1/workflows/{id}`, `/api/v1/workflow-jobs`, `/api/v1/workflow-jobs/{id}` |
| POST | `/api/v1/jobs/{id}/cancel`, `/api/v1/jobs/{id}/relaunch`, `/api/v1/workflow-jobs/{id}/cancel`, `/api/v1/workflow-jobs/{id}/relaunch`, `/api/v1/hooks/{id}/test` |
| GET | `/api/v1/hooks/deliveries`, `/api/v1/hooks/{id}/deliveries` |
| POST | `/hooks/{id}/{token}` |
| GET | `/healthz`, `/metrics` |
| GET, POST | `/api/v1/admin/backup` |
| GET | `/api/v1/maintenance` |
| GET | `/api/v1/admin/database/status` |
| POST | `/api/v1/admin/database/check`, `/api/v1/admin/database/migrate` |
| GET, PUT | `/api/v1/settings` |
| GET | `/api/v1/assistant` |
| POST | `/api/v1/assistant/chat`, `/api/v1/assistant/confirm`, `/api/v1/assistant/cancel` |

`GET /api/v1/maintenance` needs no session. It returns `active` (a boolean) and `since` (a timestamp string or `null`). While maintenance mode is active it also returns `reason` (`migration` or `restore`). While a database migration or a backup restore runs, every other mutating request answers 503 `maintenance_mode_is_active`. `GET`, `HEAD`, `OPTIONS`, `/api/v1/login`, and `/api/v1/logout` stay available.

`GET /api/v1/admin/database/status` is administrator-only. It returns `engine`, `supported` (true while the process runs on SQLite), `maintenance` (`active`, `since`, and `reason` as on the maintenance route), and `migration`. The `migration` object has `running`, `done`, `failed`, `started_at`, `finished_at` (strings or `null`), `target_host`, `url`, `rows`, `error` (string or `null`), `tables` (`table`, `rows`, `done`), and `audit` (`user`, `at`, `host`, or `null`). `url` never carries the password. `POST /api/v1/admin/database/check` takes `host`, `port`, `database`, `user`, `password`, `sslmode`, and an optional `ca_file`. It runs the same checks as `koreograf db migrate`. It returns `all_passed`, `id` (a string when every check passed, otherwise `null`), and `checks` (`id`, `ok`, `key`). It stores the target only in memory. `POST /api/v1/admin/database/migrate` takes that `id`. It refuses while a check failed, a job or workflow run is `pending` or `running`, or the job queue is not empty, enters maintenance mode under the same lock a launch holds through the job insert, copies in the background, and answers 202 `{"started": true}`. Progress comes from the status route. The password is never in a response, a log line, or the audit entry.

`GET /api/v1/admin/backup?tofu_state=true` adds `cache/<team>/tofu-state/` to the zip. Without the query parameter the state stays out. `POST /api/v1/admin/backup` still needs `X-Restore-Confirm: ERSETZEN`. Restore enters maintenance mode, refuses new starts, and leaves maintenance mode when it ends. It answers `restored` (true), `engine`, and `previous` (the file name of the copy it replaced), and clears the session cookie. The upload limit is 256 MiB. A larger body answers 413 `the_backup_is_too_large` with `vars.limit`. A corrupt database inside the zip answers 400 `the_database_in_the_backup_is_damaged`. If the database was replaced and the key swap then fails, the previous database and key are restored and the response is 400 `the_restore_failed_and_the_previous_state_is_in_place`. `GET /api/v1/overview` includes `import` with `source`, `path_map`, `missing_paths`, and the copied state count for an administrator after an import. It returns `null` otherwise.

`GET /api/v1/inventories` returns one summary per inventory with `id`, `team_id`, `name`, `created_at`, `source_kind`, `source`, `credential_id`, `source_count`, `host_count`, `group_count`, and `sources` metadata. A summary has no `hosts` array and no source `body`. This is a breaking change for clients from the alpha line that read `hosts` from the list.

`GET /api/v1/inventories/{id}` returns the same summary. It has no `hosts` array and no source `body`. `GET /api/v1/inventories/{id}/hosts` returns a page of parsed hosts with `id`, `total`, `page`, `page_size`, `groups`, and `hosts`. Each host has `name`, `groups`, and `vars`. `vars` is an object of names to values. `page` starts at 1. `page_size` defaults to 50 and is capped at 200. `limit` is an alias, and `offset` starts at zero. `search` matches the host name, group names, variable names, and variable values. `group` keeps hosts in that exact group. `sort` is `name` (default), `address` (the `ansible_host` value), or `groups`. A leading `-` reverses the order.

`GET /api/v1/inventories/{id}/hosts/{name}` returns one host with its `groups` (including parents from `:children`), its `source`, and `vars` as an array of `{name, value, origin}`. `source` has `id` (a string for a source row and `null` for a static body, plus `name` and `kind`). The value and origin follow Ansible precedence. `all` is lowest, a child group overrides its parent groups, unrelated groups merge, and host variables win. The origin is `host`, `all`, or the group name. A vaulted `group_vars` or `host_vars` file adds `{name, value, origin, masked: true}`. `name` is the file path, and the value is only the mask, never the ciphertext. `netbox_id` and `netbox_url` are always present and are a string or `null`. The host vars carry the `netbox_type` recorded at sync (`device` or `virtual_machine`). A NetBox source with a numeric id and the type `device` points `netbox_url` at `{api_endpoint}/dcim/devices/{id}/`. The type `virtual_machine` points it at `{api_endpoint}/virtualization/virtual-machines/{id}/`. A host synced before the type was stored has `netbox_url` `null` until the next sync. An unknown host answers 404.

`GET /api/v1/inventories/{id}/groups` returns `id`, `total`, `page`, `page_size`, and a page of `groups`. `page` starts at 1. `page_size` defaults to 50 and is capped at 200. `limit` is an alias, and `offset` starts at zero. `search` matches the group name. Each group has `name`, `host_count` (including child groups), `children`, and `vars`. `GET /api/v1/inventories/{id}/groups/{name}` returns `id`, `name`, `children`, `children_total`, `children_matching`, `children_page`, `children_page_size`, `group_total`, `parents`, `vars`, `effective_vars`, `host_count`, `total`, `page`, `page_size`, and a page of `hosts` with the paging and sort of the hosts endpoint. `children` is one page of the child groups. `children_page` starts at 1, and `children_page_size` defaults to 50 and is capped at 200. `children_search` matches the child group name. `children_matching` is the count after that search, and `children_total` is the count before it. `effective_vars` is the inherited view (`all`, parents, then the group itself) with an `origin` and a `masked` flag for a vaulted file. `search` matches the host name, groups, and variables. An unknown group answers 404. The browser UI masks variables whose names look secret and offers no reveal.

`GET /api/v1/inventories/{id}/sources/{source_id}` returns one source including its raw `body`. Groups with `:vars` or `:children` are not hosts. A git sync that fails answers with the last lines from git. `contents` answers with `playbooks` (array of strings) and `inventories`. Each inventory entry has `path`, `format`, `plugin` (string or `null`), `api_endpoint` (string or `null`), `group_by`, `query_filters`, `validate_certs` (boolean or `null`), and `virtual_machines` (boolean or `null`). The NetBox fetch happens before the save.

Launches answer 202 and need a JSON object, at least `{}`. An array is rejected. `extra_vars` is an object. A request without a JSON content type is `json_body_required`. An empty body, broken JSON, a non-object, or a field of the wrong type is `json_body_invalid`. An unknown field is `json_field_is_not_supported` with the field name in `vars.field`. Every endpoint that reads a JSON request body rejects a field its request type does not use. A body over 2 MiB is `request_too_large` with status 413. `POST /hooks/{id}/{token}` is the only endpoint that accepts any JSON value, including arbitrary fields.

Every mutating `/api/v1/` request whose `Origin` or `Referer` does not match the request origin is refused with 403 `cross_origin_request_is_not_allowed`. The request origin is `KOREOGRAF_PUBLIC_URL` when set. Otherwise it is the `Host` header with an assumed `http` scheme. It adds `X-Forwarded-Host`/`X-Forwarded-Proto` when `KOREOGRAF_TRUSTED_PROXY` is on. A TLS-terminating proxy therefore needs the public URL or the trusted-proxy setting. Scheme, host and port are compared. A header that is present but unparsable, or `null`, is refused.

A header that is present must match on every mutating request, signed in or not. The missing-header refusal applies only to requests authenticated with the session cookie. A browser sends `Origin` on a cross-site write, and a client that omits both cannot prove the same origin. A request authenticated with a Bearer API token is not checked for missing headers. Token clients often send neither. When a Bearer token and a session cookie are both present, the bearer token wins everywhere, so the request is treated as a token client. `POST /hooks/{id}/{token}` is outside `/api` and is not covered.

`GET /api/v1/assistant` returns `enabled` (true), `model`, and `provider` (`openai` or `ollama`). It answers 404 `assistant_is_not_enabled` while the assistant is off. It answers 503 `assistant_is_not_configured` while it is enabled but incomplete. `POST /api/v1/assistant/chat` takes `message`, an optional `history` of `role` and `content`, and an optional `context` of `type` and an optional `id`. The types are `job`, `workflow`, `run`, `template`, `inventory`, `host`, `group`, `project`, and `environment`. A type without an id sends the matching list view. The server loads that page through the caller's session and team, redacts it like job output, and appends it to the prompt as untrusted data. An unreadable or missing page answers 404 `assistant_context_is_unavailable`. An unknown type answers 400 `assistant_context_is_unknown`, and copied body text is rejected as an unknown field. The former `job_id` field is removed. Send `context` with `type` `job` and the record `id` instead. A body that still carries `job_id` is rejected as an unknown field. The route returns `answer`, plus `pending_action` (`id`, `tool`, `target`, `team`, `arguments`) only when a write waits for confirmation. `arguments` carries the target `id`, `team_id`, the redacted `extra_vars`, and `limit` or `tags` when the call set them. Secret-looking values are `[redacted]`. `POST /api/v1/assistant/confirm` takes `id` and returns `ok` (true). An optional `without_values: true` drops the assistant-supplied `extra_vars`, so a launch uses only the template values. The job still records `trigger` `assistant`. `POST /api/v1/assistant/cancel` takes `id` and returns `ok` (true). An unknown id answers 404 `assistant_action_is_unknown` from either route. The API key and the prompt never appear in a response.

`GET /api/v1/settings` returns `source` (`env` or `saved`), `ldap`, `proxy`, `runner`, `job_timeout_secs`, `job_output_lines`, the three `default_environment_*` ids, and `llm`. `ldap` has `url`, `mode`, `bind_dn`, `bind_password_set`, `user_base`, `user_filter`, `username_attr`, `group_attr`, `group_base`, `starttls`, and `tls_insecure`. `proxy` has `url`, `username`, `password_set`, `no_proxy`, and `unsupported_env`. `llm` has `enabled`, `provider`, `base_url`, `model`, and `api_key_set`. Every field is always present, and no value is `null`. `bind_password_set`, `password_set`, and `api_key_set` are booleans, never the stored secret. `PUT /api/v1/settings` takes a complete body. It ignores the read-only fields that `GET /api/v1/settings` returns (`source`, `ldap.bind_password_set`, `proxy.password_set`, `proxy.unsupported_env`, `llm.api_key_set`), so the GET body can be sent back unchanged. `ldap`, `proxy`, `runner`, and `job_timeout_secs` are required. A body that leaves one of them out answers 400 with `the_settings_body_is_incomplete` and the missing names in `fields`. `job_output_lines` is optional. An `ldap.user_filter` that does not parse as an LDAP filter answers 400 with `the_ldap_filter_is_invalid` and `ldap_user_filter` in `field`. The stored filter stays unchanged. `default_environment_ansible`, `default_environment_opentofu`, and `default_environment_shell` are optional environment ids. Empty means no default. A non-empty id must be global and match that tool, or be legacy `any`. Otherwise the API answers `the_default_environment_is_missing`, `the_default_environment_must_be_global`, or `the_default_environment_is_for_another_tool`. `llm` is optional. An omitted object keeps the stored assistant settings. A successful `PUT` returns the same object as `GET`. `GET /api/v1/settings` includes the three ids, and deleting the referenced environment clears the setting. An edit that changes that environment's tool or moves it out of the global scope clears the setting too. `GET /api/v1/runner/preflight` is administrator-only. It reruns the runner check, refreshes the cached report, and returns `mode`, `container_image`, `ok`, `tools`, `runtime`, `missing`, and English `messages`. Each tool has `id`, `kind`, `template_tool`, `minimum`, `required`, `found`, `path`, `version`, `meets_minimum`, and `reason`. A `kind` of `project` marks `git`. The other tools are template tools, and `ssh` belongs to Ansible. A runtime has `binary`, `found`, `responding`, `path`, `version`, and `reason`. The response never includes an environment variable or the value of `PATH`. `GET /api/v1/overview` includes the cached report as `preflight` for an administrator and `null` for everyone else. Startup and this endpoint refresh that cache.

`GET /api/v1/runner` includes the same three ids for the template overlay, plus `container_image`, `runtime`, and `local_tools` (`ansible`, `opentofu`, `shell`). The overlay hides **No environment** when `container_image` is true or the matching `local_tools` value is false. `{ "reset": true }` needs no other fields and clears the defaults.

A schedule object has `id`, `name`, `target_kind` (`template` or `workflow`), `target_id`, `timezone`, `start_date`, `start_time`, `frequency`, `weekdays` (array of `MO` through `SU`), `end_kind`, `end_count` (number or `null`), `end_date` (string or `null`), `enabled`, `next_run_at` (string or `null`), `missed_at` (string or `null`), `created_by`, `updated_by`, and `launch_block` (string or `null`). The lists for one template or workflow return an array of these objects. `GET /api/v1/schedules` lists every schedule of the selected team and adds `target_name`. Creating one answers 201, changing one answers 200, and deleting one answers 204 with no body. `POST /api/v1/schedules/preview` returns `{"occurrences": [...]}` with up to five upcoming UTC instants. A schedule belongs to one template or one workflow. Creating one needs `name`, an IANA `timezone`, `start_date` (`YYYY-MM-DD`), `start_time` (`HH:MM`), and `frequency` (`once`, `hourly`, `daily`, `weekly`, `monthly`). Weekly also needs `weekdays` (`MO` through `SU`). `end_kind` is `never`, `after` with `end_count` from 1 to 999, or `on_date`. The clock time stays in that zone across daylight saving. The preview does not save anything. A viewer can list. An operator can create, change, delete, and pause. `POST /api/v1/schedules/{id}/enabled` takes `{ "enabled": true }`. `POST /api/v1/schedules/{id}/missed` takes `{ "accept": true }` to start the last missed time once, or `{ "accept": false }` to clear it. A failed start leaves that missed time in place. Creating a schedule sets `created_by` and `updated_by` to the signed-in user. Changing one sets `updated_by` to the editing user and leaves `created_by` as it was. Automatic runs start as `updated_by` only when that user may still start jobs for the team. Otherwise no job starts, the time stays missed, and `launch_block` is `schedule_needs_a_new_owner`. Times that passed while the process was stopped are not replayed.
