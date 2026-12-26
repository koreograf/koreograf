# Organizations, teams, LDAP, and Active Directory

An organization owns the projects. Each team belongs to exactly one organization. A project is available to every team in its organization until an administrator assigns teams. Once `team_ids` is set, only those teams see the project. An assigned team must belong to the project's organization.

An operator cannot move a project to an organization other than the selected team's organization. An administrator can. A new team without `organization_id` goes into an organization of the same name. If that organization does not exist, Koreograf creates it. Inventories and credentials stay on the team.

The roles are `viewer`, `operator`, and `owner`. The local administrator bypasses the role check, so an LDAP outage cannot lock everyone out. Sign-in checks the local password first, then LDAP.

Koreograf does not re-check an LDAP session against the directory while the session lives. A user removed from the directory or from a group stays signed in until the session expires. The next sign-in and the next directory sync see the change. Revoking the session ends it immediately.

An API token of an LDAP account is different. Each request with that token looks the user up in the directory with the service account. If the directory no longer has the user, Koreograf rejects the token with 401 `sign_in_is_required` and removes that user's LDAP memberships. If the user is still present, Koreograf updates the LDAP memberships from the current groups before the request continues. A manual membership stays. Local accounts, including the administrator, do not contact the directory. A directory outage answers 503 `directory_is_unreachable` for an LDAP token and does not block a local administrator.

## Sign-in throttling

Five failed sign-ins for the same normalized username and source address within one minute lock that pair for one minute. The next `POST /api/login` answers `429` with a `Retry-After` header and does not contact the directory. The body keeps `invalid_username_or_password`, so the browser still shows the generic sign-in failure. A correct password from another source still signs in. A successful sign-in clears the counter for its pair. The counters live in memory, are bounded, and reset on restart.

The source is the direct TCP peer. It is the first `X-Forwarded-For` address when `KOREOGRAF_TRUSTED_PROXY=true`. Koreograf does not throttle a source that it cannot determine. All such clients would share one bucket, and an attacker could lock out every account through it. A failure log names the normalized username and the client IP. It never contains the password.

Koreograf does not count directory outages as failed credentials.

LDAP memberships have source `ldap` and role `operator`. A viewer or owner role is a manual membership on a team that the directory does not fill for that user. `POST /api/teams/{id}/members` rejects a role change on an existing directory membership with `the_membership_comes_from_ldap_or_active_directory`. One user has one membership per team, so the directory row cannot also be a manual row. When the group disappears, Koreograf removes only that membership. A manual membership stays, and the next directory sync does not replace it.

Removing the member is still allowed. The directory can add that membership back as `operator`.

A team stores an LDAP group as a CN or a DN. A value that contains `=` is a DN and matches only a directory DN. Anything else is a CN and matches only that CN. Comparison ignores case and spaces around commas, plus signs, and equals signs. Equivalent escapes match. For example, `\2C` and `\,` are the same comma, and `\3D` and `\=` are the same equals sign.

A comma, plus, or equals sign inside a value stays inside that value. `Plattform` and `cn=Plattform,ou=groups,dc=example,dc=com` are both valid. The CN comes from the first RDN. It matches only when that RDN is a single `cn` attribute.

| Variable | LDAP | Active Directory |
| --- | --- | --- |
| `KOREOGRAF_LDAP_URL` | `ldap://ldap.example.com` | `ldap://dc.example.com` |
| `KOREOGRAF_LDAP_MODE` | `ldap` | `ad` |
| `KOREOGRAF_LDAP_BIND_DN` | `cn=reader,dc=example,dc=com` | `cn=reader,cn=Users,dc=example,dc=com` |
| `KOREOGRAF_LDAP_BIND_PASSWORD` | service account password | service account password |
| `KOREOGRAF_LDAP_USER_BASE` | `ou=people,dc=example,dc=com` | `cn=Users,dc=example,dc=com` |
| `KOREOGRAF_LDAP_USER_FILTER` | `(uid={username})` | `(sAMAccountName={username})` |
| `KOREOGRAF_LDAP_USERNAME_ATTR` | `uid` | `sAMAccountName` |
| `KOREOGRAF_LDAP_GROUP_ATTR` | `memberOf` | `memberOf` |
| `KOREOGRAF_LDAP_GROUP_BASE` | `ou=groups,dc=example,dc=com` | empty, or the same base as the users |

`KOREOGRAF_LDAP_BIND_DN`, `KOREOGRAF_LDAP_BIND_PASSWORD`, and `KOREOGRAF_LDAP_USER_BASE` are required once `KOREOGRAF_LDAP_URL` is set. If any of them is empty, sign-in stops with `ldap_is_not_fully_configured` before any search. An empty bind password is an unauthenticated bind. Some directories accept it and continue as anonymous, so Koreograf rejects it instead. The password can also be stored under [Saved settings](#saved-settings). Koreograf encrypts it, and the API never returns it.

Saving a directory with a bind DN and an empty password is rejected the same way. `KOREOGRAF_LDAP_GROUP_BASE` has no default.

Empty filters and attributes use the default for the selected mode. The defaults and meanings of every variable are in [Configuration](configuration.md#environment-variables). `KOREOGRAF_LDAP_STARTTLS=true` turns on StartTLS. `KOREOGRAF_LDAP_TLS_INSECURE=true` skips certificate checks only while it is set. Koreograf writes a warning at startup and again when that setting is saved. Company CAs come from the mounted `/etc/koreograf/ca` directory described in [Installation](installation.md#company-certificate-authorities).

Koreograf adds them to the public roots. The service account binds with `KOREOGRAF_LDAP_BIND_DN` and searches under `KOREOGRAF_LDAP_USER_BASE`. Koreograf then binds with that user's password. `{username}` in the filter is escaped. Koreograf rejects a saved filter that does not parse as an LDAP filter before it stores the filter. A stored filter that fails to parse makes sign-in answer with the configuration key `the_ldap_filter_is_invalid` instead of `directory_is_unreachable`.

`KOREOGRAF_LDAP_USERNAME_ATTR` is the Koreograf username and the `memberUid` value in a `posixGroup` search. Sign-in reads the first value of that attribute on the entry. It trims and lowercases the value. The filter can accept another name. `(|(uid={username})(mail={username}))` lets the same person sign in as `alice` or `alice@example.com`. Both use the `uid` on the entry.

If the attribute is missing, the entered login is the account name. The log has one warning.

The service account needs read access to the user base and to the group base. Users do not. Put the group rule before a general `to *` rule. A base that the service account cannot read comes back as `noSuchObject` (LDAP result 32), which looks like a wrong base. Active Directory needs no extra grant when the service account is a normal domain user. Add these rules before your existing rules.

They are not a complete server policy by themselves. The first rule lets the service account bind when it lives outside `ou=people`:

```text
olcAccess: {0}to attrs=userPassword
  by anonymous auth
  by self write
  by * none
olcAccess: {1}to dn.subtree="ou=groups,dc=example,dc=com"
  by dn.exact="cn=reader,dc=example,dc=com" read
  by * none
olcAccess: {2}to dn.subtree="ou=people,dc=example,dc=com" attrs=userPassword
  by anonymous auth
  by self write
  by * none
olcAccess: {3}to dn.subtree="ou=people,dc=example,dc=com"
  by dn.exact="cn=reader,dc=example,dc=com" read
  by self read
  by * none
```

Groups come from `KOREOGRAF_LDAP_GROUP_ATTR` on the user entry. When that value is empty and the attribute is not `memberOf`, Koreograf reads `memberOf` as well. Koreograf uses a non-empty list as it is. Koreograf does not also search the group base in that case. `memberOf` values are DNs, and a team matches either the DN or the CN inside it.

Koreograf binds again as the service account and searches when the user entry has no groups. The search base is `KOREOGRAF_LDAP_GROUP_BASE`, or `KOREOGRAF_LDAP_USER_BASE` when the group base is empty. The search matches `groupOfNames` whose `member` is the user DN. It matches `posixGroup` whose `memberUid` is the directory account name (`KOREOGRAF_LDAP_USERNAME_ATTR`). It matches `group` whose `member` is the user DN. It matches `groupOfUniqueNames` whose `uniqueMember` is the user DN.

Each group that the search finds is the entry's DN. Attributes on the group entry are not the group name. Set a team to the CN of that DN or to the full DN. The CN is taken from the first RDN only when that RDN is a single `cn`. A later `cn`, or a multi-valued first RDN, does not match a CN team. A `uniqueMember` with a trailing nameAndOptionalUID (`#'0101'B`) is not matched.

A failed search, or an empty result while `KOREOGRAF_LDAP_GROUP_BASE` is set, is a warning in the log. The password is not in that warning. Sign-in still succeeds. The user has no directory teams until a later sign-in can read the groups.

## Saved settings

An administrator can change the directory, the HTTP proxy, the runner, the job timeout, and the output line limit under **Settings** (German: **Einstellungen**). `GET` and `PUT /api/settings` are administrator-only. The response never includes the bind password or the proxy password. It only says whether one is stored. An empty password keeps the stored value. To remove a password, use `clear` with `ldap_bind_password` or `proxy_password`.

`PUT` with `{"reset": true}` drops the saved values and returns to the environment variables. It sets each default execution environment to the existing global environment for that tool. A template that relied on a default keeps launching without a new save.

The environment variables apply until the first save. After that, the saved values apply immediately: the next sign-in, the next git sync, the next NetBox fetch, and the next job. A restart is not required. One proxy address serves both HTTP and HTTPS. It covers git over HTTP and HTTPS, NetBox, and the cleaned job environment. Galaxy and git inside an execution environment can use it.

SSH git does not. An image pull uses the proxy of the container daemon, not this setting. The proxy password is not written to the log. A saved empty proxy address turns the proxy off for those calls. This includes a proxy that was set on the process. Before the first save, git and NetBox still follow `http_proxy`, `https_proxy`, and `no_proxy` from the process.

A job copies those variables into its environment.

The job timeout is 30 to 86400 seconds. The runner mode is `auto`, `docker`, or `local`. The output line limit is 100 to 100000 lines for each of stdout and stderr. The default is 8000. The job keeps the first three quarters and the last quarter. A save that leaves the limit out keeps the current value.

`GET /api/jobs/{id}/output` downloads that kept log and stops at 8 MiB.

## API tokens

A signed-in user creates and revokes personal API tokens under **My account** (German: **Mein Konto**). `GET /api/me/tokens` lists the caller's tokens with the name, prefix, `scope`, `created_at`, `last_used_at`, `expires_at`, and the derived `expired`. A request with a token moves `last_used_at` at most once per minute. `POST /api/me/tokens` takes a `name`, an optional `scope` (`read` or `write`, default `write`), and an optional `expires_in_days` from 1 to 3650. The default is 90 days. `0` or `null` creates a token without expiry. Existing tokens without a value stay valid.

A scope other than `read` or `write` is 400 `token_scope_is_read_or_write`. The response returns the secret once. `DELETE /api/me/tokens/{id}` revokes one token owned by the caller, including an expired one. Another user's id is 404. An expired token answers 401 `token_expired` without updating `last_used_at`. An administrator cannot read or mint another user's tokens.

The secret starts with `koro_` and is stored only as a hash. Send it as `Authorization: Bearer <token>`. The token authenticates the same user as the session cookie. The role checks stay the same. When both a bearer token and a cookie are present, the bearer token wins. A bad token is 401 and does not fall back to the cookie.

Team routes still need `X-Team-Id`. A disabled or deleted user cannot use a token. Deleting a user deletes the tokens. Revoking a token does not delete the sessions. A password change ends the user's other sessions but keeps every personal token valid. Revoke a token when it must also stop.

A `read` token may use `GET`, `HEAD`, and `OPTIONS`. Every other method answers 403 `token_is_read_only` before the route and without updating `last_used_at`. `POST /mcp` follows the same rule as `koreograf mcp` over stdio. A read token may initialize, list the tools, and call read tools. A write tool reaches the API guard, answers 403 `token_is_read_only`, and changes nothing. A read token's `initialize` and `tools/list` calls do not update `last_used_at`. An LDAP account's token still re-checks the directory on those calls.

The first accepted tool call does. A safe route with a protected side effect rejects the read token too. `GET /api/admin/backup` would return `secret.key` and the database. `GET /api/runner/preflight` refreshes the cached report. Both answer the same 403 key even for an administrator. A `write` token keeps the user's full permissions.

The token scope does not change session-cookie authentication.

## Service accounts

A service account is a user with `auth_source` `service`. It exists for a CI pipeline or another integration that needs its own API token. It has no password and no session. `POST /api/login` with its username answers 401 `invalid_username_or_password` for every password. It also cannot call `POST /api/me/tokens`. Its token cannot create, list, or revoke tokens.

The personal token routes stay as they are for human users.

A team owner creates a service account under **Service accounts** (German: **Dienstkonten**). An instance administrator can also create one. The create request names the account and at least one team with a role. The role must not be higher than the creator's role in that team. Only an administrator may grant any role. A service account is never an administrator, so `is_admin: true` is refused.

The account is shown under **Users** too. An administrator can disable or delete it there. The creator is stored in `users.created_by`. Deleting the creator clears that reference. It leaves the account, its memberships, and its tokens untouched. Disabling the creator does the same.

LDAP sign-in and group sync never update, disable, or delete a service account.

Only an instance administrator and a team owner of every team the account belongs to can see the account. These users can also manage its tokens. Requiring all of its teams keeps an owner from minting a token that carries the account's roles in a team they do not own. A non-administrator can add the account to another team only when they already own every team it belongs to. An administrator can add it to any team. The routes are `GET` and `POST /api/v1/service-accounts`, `GET` and `DELETE /api/v1/service-accounts/{id}`, and `GET`, `POST`, and `DELETE /api/v1/service-accounts/{id}/tokens`.

Tokens use the same `api_tokens` table and the same hash-only storage. They use the same `read` and `write` scopes, a default lifetime of 90 days, and `0` or `null` for no expiry. Rotation is a new token followed by revoking the old one. A service-account token authenticates as the account for team roles, MCP over HTTP, and `koreograf mcp` over stdio, including the read-only rule. Activity entries for actions with the token name the service account as `actor`. Account and token creation and revocation name the human who performed them.

The activity view shows the account's creator next to the service-account actor.

Disabling the service account makes its tokens answer 401. Deleting it removes the token rows. Only an instance administrator can disable or delete the account. A team owner can remove it from a team with `DELETE /api/v1/teams/{id}/members/{user_id}`. Deleting or disabling any human, including the creator, does not affect the account.

## Browser sessions

A successful sign-in creates a session row with a private UUID `id`, `created_at`, `last_seen_at`, `expires_at`, `user_agent`, `source`, and a SHA-256 hash of the cookie token. `user_agent` is the `User-Agent` header shortened to 512 characters. `source` is the client address that the sign-in recorded. Both are `null` for a row that predates the columns. The plain token stays only in the cookie and is never returned. The database keeps its hash, like `api_tokens`. A request through a session moves `last_seen_at` at most once per minute. The migration to hashed session tokens deletes the sessions of an older database, so users sign in again after that upgrade.

The list therefore follows activity without a write on every call. Koreograf purges expired sessions at startup, and they are never listed.

`GET /api/v1/me/sessions` lists the caller's sessions, newest activity first. Each row has `id`, `created_at`, `last_seen_at`, `expires_at`, `user_agent`, `source`, and `current`. Without a query it returns the full array. `limit` and `offset` page it and answer `sessions` and `total`. `limit` defaults to 10 when only `offset` is sent and is capped at 100. `current` is true for the browser that made the request.

`DELETE /api/v1/me/sessions?others=1` ends every other session and keeps the caller signed in. `DELETE /api/v1/me/sessions/{id}` ends one session owned by the caller. Another user's id is 404. Ending the current session also clears the cookie, so the next request is 401. Ending another session leaves the caller signed in. Disabling an account still deletes all of its sessions.

Changing a local password deletes every other session of that user. A browser signed in with the old password is then 401 on its next request. The session that made the change stays valid. An administrator who sets another user's password ends all of that user's sessions.

**My account** (German: **Mein Konto**) lists the sessions. A device column names the browser and system. The table also shows the shortened source and the timestamps, and it marks the current session. It shows 10 sessions per page and keeps the page in the address. The other rows offer **End session**. **End all other sessions** ends every other row at once after confirmation.

## Users and permissions

An administrator sees every account under **Users** (German: **Benutzerkonten**). `GET /api/users` lists them. `GET /api/users/{id}` returns the account and its memberships. The password hash is never returned.

Every signed-in user opens **My account** (German: **Mein Konto**) from their name in the sidebar. `GET /api/me` returns the account, the real team memberships with organization and role, and the email when one is stored. A local user can change the display name, the email, and the password there. Setting a new password requires the current one, and the form asks for it. A display name may have at most 100 characters. A new password needs at least 8.

An LDAP email comes from the directory attribute `mail` at sign-in. The user does not edit it here.

`PUT /api/users/{id}` changes the display name, the administrator flag, and whether the account is disabled. The username stays as it is, because LDAP matches on it. A local account can take a new password in the same request. An empty password leaves the current one. A display name may have at most 100 characters. A new password needs at least 8.

An LDAP account keeps its password in the directory.

Disabling an account ends that user's sessions. A password change ends the user's other sessions and keeps the current one. The next sign-in, after a correct password, answers `Das Konto ist deaktiviert.` You cannot disable or delete your own account. The last active administrator cannot be demoted, disabled, or deleted.

There is no per-object role. A viewer sees projects, inventories, templates, jobs, and workflows. An operator launches jobs and edits those objects, plus workflows and webhooks. A local job on the controller stays with an administrator. The default refuses the local job. A local job also requires an administrator to have last saved the template, its project, and its inventory.

When the launch comes from a workflow, that workflow must be administrator-saved too. A node override, including a shell script, is part of the workflow. Relaunch checks the stored parameters. A stored command that is not the current template runs only when an administrator last saved the workflow that stored it. A project path outside the allowed roots does not run, including one an administrator saved. The examples directory is always allowed.

Set `KOREOGRAF_LOCAL_RUNNER_FOR=all` only on a trusted network. An owner also manages credentials, environments, and team members. The administrator flag skips the team-role check. It can also manage organizations, teams, users, settings, and backup.

`POST /api/teams/{id}/members` sets a manual role. The same call adds a user to a team they are not in yet.
