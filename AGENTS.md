# Agents

Koreograf is a Rust prototype: one binary with an HTTP API, a browser UI, and a job runner. Read `README.md` and `docs/` before changing behavior. This file is for coding agents working in the repository.

## Start here

- `git remote -v` shows `origin` → `https://github.com/koreograf/koreograf.git`. The repository has a remote, and work lands through pull requests.
- `git fetch origin`, then `git switch -c <prefix>/<topic> origin/main`. Never commit or push to `main`.
- Read the Git section before the first change; it has the pull request and review loop.

## Coding rules

Read [`docs/coding-rules.md`](docs/coding-rules.md) before you change code. It states the rules for control flow, function size, results, invariants, unsafe code, macros, and review.

## Language

- `README.md`, `docs/`, code identifiers, and commit messages are English.
- Commit messages follow Conventional Commits. The subject is imperative, starts with a lowercase letter, has no trailing period, and stays within 72 characters. commitlint enforces that on pull requests.
- Read `docs/ui-style-guide.md` before you change the browser UI. Its checklist applies to every UI pull request.
- The browser UI defaults to German. Visible copy lives in `web/i18n/<feature>/de.json` and `web/i18n/<feature>/en.json`, with `web/i18n/core/` for shared strings and `web/i18n/api/` for keys the server returns. The server merges them at startup and serves `/i18n/de.json` and `/i18n/en.json`. The UI looks up a key with `t()` or `h()`. A new visible string is the same key in both files. Smoke tests check that the catalogs match and that every `t()`, `h()`, and `renderLogin()` string in `web/js/` is a catalog key.
- A new UI language is one object in `LANGUAGES` (`id`, `code`, `name`, `country`) plus `<id>.json` in every `web/i18n/<feature>/` directory with the same keys. Add that country's SVG to `FLAG_SVG`; a missing flag shows the country code. The sidebar and the sign-in page share the list. English uses the UK flag.
- API errors are `{ "error": "<key>" }` plus optional `vars`. Build one that includes user data with `error::message` or `ApiError::bad_vars`. Logs and job output stay English prose. Do not put a catalog key in a line the job view shows raw.
- Comments in `.env.example` are English. Comments in the Helm chart are still German. Leave the chart comments unless asked to translate them.

## Layout

Domain code lives in `src/features/<domain>/` as `mod.rs`, `routes.rs`, `model.rs`, `service.rs`, `store.rs`, and `tests.rs`; shared infrastructure stays at the crate root (`config.rs`, `error.rs`, `crypto.rs`), and `src/http/` holds the router, middleware, asset serving, and request helpers. `src/features/mod.rs` lists the domains in one sorted list, and a new domain adds one line there.

## Invariants

[`docs/invariants.md`](docs/invariants.md) lists the rules the code relies on, the symbol that enforces each one, and the test that covers it. A change that touches one of these areas updates the table, including the enforcing symbol and the test; a new implicit rule adds a row.

## Browser UI

- `web/js/core/` is shared infrastructure (`state.js`, `dom.js`, `i18n.js`, `api.js`, `dialog.js`, `router.js`, `forms.js`, and similar helpers). `web/js/main.js` boots the UI: it imports `features/index.js`, initialises the language, and calls `boot()`.
- Each feature owns one file under `web/js/features/`, or one folder when it has several parts (`web/js/features/workflows/`). The current modules are account, assistant, backup, credentials, dashboard, database, environments, hooks, inventories, jobs, organizations, projects, schedules, settings, team, templates, users, and workflows.
- A feature module registers its own routes with `registerRoute` and is added as one sorted `import "./<feature>.js";` line in `web/js/features/index.js`. A shared file changes only for a helper that two features genuinely use together; that helper moves to `web/js/core/` instead of staying in one feature or being duplicated.
- Tests go to `web/tests/<feature>.test.js` and run with `node --test web/tests/`.
- The browser code has no bundler: `web/index.html` loads `web/js/main.js` as a native ES module, and the modules import each other by relative path. The Rust suites read every file under `web/js/` when they scan the UI source, so keys, classes, and scripts must stay visible there.

## Git

- One issue, one branch from the latest `origin/main`: `feat/`, `fix/`, `docs/`, or `chore/`, lowercase with hyphens. Do not commit or push to `main`.
- Commit messages stay English Conventional Commits, as under Language. Do not use `git add -A`. Do not commit `data/`, secrets, or build output.
- Push the branch and open a pull request that references the issue with `Closes #N`, for example `gh pr create --base main`. The title follows the same Conventional Commit rules and becomes the squash commit. Use `feat!:` or `BREAKING CHANGE:` only for a deliberate breaking change.
- Drive the pull request to merge-ready: run the full local checks, wait until every CI check is green, put the ready checks and the UI checklist (for UI changes) in the body, then comment exactly `ready`. The Reviewer answers with the `review/reviewer` commit status; a GitHub approval is not the signal.
- Fix all review findings before you merge: critical, high, medium, and low. After each fix, push, run the checks, and comment `ready` again. Merge with a squash merge only when CI is green and the head commit has `review/reviewer=success`; never on `failure` or `pending`. Use `gh pr merge --squash --delete-branch`.
- A finding can stay open only when Kristian accepts it in a pull request comment. A comment from an agent is not an acceptance.
- Do not force-push, do not approve your own pull request, and never merge with red checks or open review findings. Never merge a pull request labeled `needs-human` unless asked. Do not push release tags; release-please and Kristian handle releases.
- A behavior fix keeps its docs and tests in the same change.

## Build and test

- `rust-toolchain.toml` pins Rust 1.99.1 with rustfmt and Clippy. `Cargo.toml` `rust-version` is 1.89. CI checks 1.89 with `cargo check --locked` and runs the full suite on 1.99.1.
- For a behavior change, before committing:

```bash
cargo fmt --all -- --check
cargo test --workspace --all-features
find web -name '*.js' -print0 | xargs -0 -n1 node --check
```

- Run the Clippy command from `docs/coding-rules.md`.
- Do not enable `missing_docs`.
- The test suite must not require Ansible, Docker, or Helm. Smoke tests in `tests/api/` (`tests/api/main.rs` is the entry point) boot a temporary data directory and call the Axum router in process. They do not render or click the UI.
- A docs-only change does not need a new test. Say that in the commit or the review note.
- Do not weaken, skip, or delete a failing test to make the suite green.

## Data and secrets

- `data/` is gitignored. It holds `koreograf.db`, `secret.key`, `initial-admin-password`, the cache, git checkouts, and job directories.
- Do not commit or print the admin password, `secret.key`, credential material, tokens, or `extra_vars`.
- Do not log those values. Backup and restore already treat the zip as secret.

## Product boundaries

- SQLite is the default database. PostgreSQL (`postgres://` and `postgresql://`) is an experimental second backend in `src/backend.rs`; do not drop SQLite support. PostgreSQL-only code stays behind the backend abstraction and keyed errors.
- Team roles stay `viewer`, `operator`, and `owner`. System admin is `users.is_admin`. Do not add per-object roles unless asked. `/api/users` is admin-only. `/api/me` is the signed-in account, including real memberships. LDAP memberships and the LDAP email stay directory-owned.
- This is not an AWX drop-in. Do not add surveys, Receptor, or high availability unless asked. Schedules are a local-time list. The menu lists every schedule of the team, and a workflow page lists its own. Editing stays in the overlay. There is no cron field and no replay of missed runs.
- Credential kinds are the built-in list in `credentials::KINDS`. A template stores one credential of each kind. Ansible Vault is the exception: several vault credentials can be attached when each vault id is unique, and only one of them may omit the id. Do not add external secret plugins or a custom type designer unless asked. An `scm` credential applies to the job and to project sync when a project selects it.
- Demo playbooks must not delete arbitrary files on remote hosts. Cleanup stays under the job work directory and only for names the hook lists.
- A new CLI tool needs an entry in `runner::tools()` and a branch in `src/wrapper.sh`.

## Locks

- Do not hold the database mutex across `.await`.
- Backup and restore take `AppState.maintenance` before the database lock. Take the cipher lock only for the encrypt or decrypt call. Do not lock the cipher and the database in opposite orders.

## CI

`.github/workflows/ci.yml` runs formatting, Clippy, tests, rustdoc, `cargo deny`, `node --check`, Shellcheck, Hadolint, pre-commit, `helm template`, and `docker build`. It does not push an image and it does not deploy. Keep new checks in that shape unless asked to publish or roll out.
