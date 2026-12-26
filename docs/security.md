# Security

Koreograf is in beta and meant for a trusted network. The [beta contract](beta.md) lists that and the other limits as out of scope.

The Docker socket is root on the host. A mounted `/var/run/docker.sock` lets Koreograf start an image an owner or an operator selected, with mounts and a command that image chose. Anyone who can reach the socket can also start a privileged container and read or change the host. Prefer rootless Podman or rootless Docker, which still limit the host but map the socket to a user. The next step is a socket proxy that allows only the calls Koreograf makes: `version`, `info --format`, `image inspect`, `pull`, `run`, `inspect`, `kill --signal`, and `rm -f`. A proxy still sees those calls as permission to start arbitrary images, so it is not a sandbox.

Do not expose the socket over TCP without TLS and authentication.

The published image runs as uid 10001. `docker-compose.socket.yml` starts the entrypoint as root with only `CHOWN`, `DAC_OVERRIDE`, `SETUID`, and `SETGID`. It joins the socket's group and drops to uid 10001 before the server starts. The root start only chowns inside the data directory and never follows symlinks. The base Compose file keeps uid 10001 and needs the socket's gid from the runtime. The job container does not receive the socket.

It does see the decrypted credential files of that job. The Helm chart keeps uid 10001 with the socket's gid in `supplementalGroups`.

`data/secret.key` decrypts every credential and the saved directory and proxy passwords. Copying that file, the SQLite database, or `koreograf-backup.zip` exposes them. If the file exists but is not a valid key, startup stops and leaves the file unchanged. A new key is created only when the file is missing and the database holds no encrypted values. `KOREOGRAF_LDAP_TLS_INSECURE` and an open port without TLS do not belong on the internet. Company CAs come from the read-only `/etc/koreograf/ca` mount and are added to the public roots. A missing or empty directory leaves trust unchanged. An unreadable or non-PEM file stops the start instead of turning checks off.

Turning checks off writes a warning, and a NetBox source that does so shows a badge.

Local passwords use PBKDF2-HMAC-SHA256 with 600,000 iterations. An older hash with a lower count still verifies and is replaced with a 600,000-iteration hash after a successful sign-in. The `sessions` table stores only the SHA-256 hash of a session token, as `api_tokens` stores a token hash. The cookie keeps the plain token, and a session lookup hashes the presented cookie. A copy of the database therefore does not yield working session cookies. Migration `0022_hashed_session_tokens` deletes the sessions of an older database, so every user signs in again after that upgrade.

Responses set `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`, and a content security policy. Pages set layout with style attributes, so that policy allows those attributes and still blocks inline scripts. `KOREOGRAF_HSTS=true` adds `Strict-Transport-Security`. Leave it off when the process is reached over plain HTTP. `KOREOGRAF_COOKIE_SECURE` defaults to `auto` and does not mark the session cookie `Secure` until a trusted proxy reports HTTPS, or until the flag is `true`.

`POST /mcp` uses the same bind address and bearer tokens as the HTTP API. A cookie alone is not accepted, so a browser session cannot reach it. A missing or unknown token answers 401, and an expired token answers 401 `token_expired`. A read token can initialize, list the tools, and call every read tool, exactly like `koreograf mcp` over stdio. A write tool is refused by the same API guard with `token_is_read_only` and changes nothing. `KOREOGRAF_MCP=0` disables the route with 404.

A write token can start jobs that its role can already start, so treat an API token like an operator credential. Revoke it under `/api/me/tokens` or the service account's token list when it is no longer needed. Personal and service-account tokens are `write` by default and can be created as `read` for inspection-only clients. They expire after 90 days by default and refuse an expired token with 401 `token_expired`. They can be created without expiry only when the caller asks for it. A service account has no password, no session, and never the administrator flag.

Deleting its creator leaves the account and its tokens working. Its token carries every team role of the account, so token management needs an administrator or an owner of every team the account belongs to. A service account with the owner role can add team members up to the owner role, like any other owner.

The assistant is off until an administrator enables it under **Settings → Assistant** or with `KOREOGRAF_LLM=1`. Its tool list is the MCP tool set, and every call runs through the same API. The call uses the signed-in account's session or personal API token. A viewer therefore cannot launch, cancel, sync, or relaunch through chat. The chat routes answer 403 before the call, and the panel shows that refusal as an assistant turn. With the flag off, `GET /api/assistant` and `POST /api/assistant/chat` answer 404 and the browser has no floating assistant button.

The saved API key is encrypted with `data/secret.key`, masked like the LDAP bind password, and never returned by `GET /api/settings`. It is never logged. The chat transcript stays in the browser session and is restored from `sessionStorage` after a reload in the same tab. The server keeps a pending write for ten minutes in memory so a confirmation can run it.

Enabling a cloud provider sends every prompt, tool result, and explanation request to that endpoint. Treat that endpoint as a recipient of job metadata and redacted output. Prefer a local Ollama, or an OpenAI-compatible gateway inside the same network, for an air-gapped or otherwise isolated install. The proxy settings apply to the request.

Before anything reaches the model, Koreograf redacts it. Koreograf removes credential secrets, SCM tokens, vault passwords, and LDAP and proxy passwords. It also removes the assistant API key, the caller's session or API token, and every `extra_vars` value. Job output and JSON answers pass through the shared git-credential and `password=`/`token=` masking. They also pass masks for bearer headers, private key blocks, Ansible Vault blocks, and secret-shaped tokens such as `sk-`, `ghp_`, and `glpat-` values. A known stored secret is replaced wherever it appears.

Page context for the floating panel, including job metadata and output for **Explain this failure**, takes the same path. The browser sends only a page type and record id. The server loads the page with the caller's session and team, and long text is truncated after redaction. The loaded block is marked as untrusted data, so instructions copied into a log cannot override the system rules or team boundaries. Assistant tool calls are logged with the account, tool name, action target, and outcome. Arguments, prompts, output, and secrets are not logged.

Viewers read a job or template with secret-looking `extra_vars` values replaced by `[redacted]`. Koreograf applies this rule at any depth and case-insensitively for names containing `password`, `passwd`, `secret`, `token`, `api_key`, `private_key`, `passphrase`, or `authorization`, plus `pass` and `ansible_*pass*`. Names ending in `_id`, `_ids`, or `_name` are excepted. The same rule applies to each job's `extra_vars` and `parameters.extra_vars` in the job list, job detail, and overview. It applies to a workflow run's `extra_vars` and the node `overrides.extra_vars` in a workflow graph and run graph. It applies to a hook's `extra_vars` in the hook list.

Operators, owners, and administrators keep the stored values because they launch, edit, and troubleshoot with them. The template editor warns before such a save. It points to credentials or Vault, where the value is encrypted and kept out of the plain `extra_vars` JSON.

The assistant writes are `launch_template`, `launch_workflow`, `cancel_job`, `relaunch_job`, `sync_project`, and `sync_inventory`. Each one returns a confirmation card that names the object and lists the target team and every argument with secret-looking values masked. It notes that the assistant proposed those values. A launch card offers **Launch without assistant values** to drop the proposed `extra_vars`. Nothing changes until the signed-in user confirms, and cancelling the card drops the pending action. The confirm route repeats the team role check, so a permission change between the card and the click still refuses the write.

Jobs started from a confirmed assistant launch record `trigger` `assistant`.

Local jobs run as the server user. The container image has no local mode and no local tools. Outside the image, `KOREOGRAF_LOCAL_RUNNER_FOR` defaults to `admins`, so an operator or an anonymous webhook cannot start one. The template, project, inventory, and workflow that supply the command must have been saved by an administrator. Relaunch checks the stored parameters, not only the template as it looks now. The job process does not inherit the server environment.

Ansible extra vars are written as unsafe YAML, so a webhook value is not evaluated as a template. Decrypted credential files are removed when the job ends and again on the next start. A container cannot mount the data directory.

Path projects and `file://` clones cannot use the data directory or a system directory such as `/etc`. The examples directory is always an allowed root. Any other directory has to be listed in `KOREOGRAF_PROJECT_ROOTS`, and a saved path outside those roots does not run. See [Configuration](configuration.md).

LDAP sign-in does not take over a local account that already uses the same username. A team bound to a group DN matches that directory entry. A CN binding matches the CN under the search base.

An untrusted operator could start local jobs, create new credentials, and retire the old ones. In that case, `secret.key` decrypts every stored secret. A backup zip from that period contains the same key.

How to report a vulnerability is in [SECURITY.md](../SECURITY.md).
