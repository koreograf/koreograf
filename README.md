# Koreograf

[![ci](https://github.com/koreograf/koreograf/actions/workflows/ci.yml/badge.svg)](https://github.com/koreograf/koreograf/actions/workflows/ci.yml)

Koreograf runs team-scoped automation. One Rust binary serves the API, the browser UI, and the job runner. Ansible, OpenTofu, and shell run as jobs. Workflows are directed graphs, and webhooks from Alertmanager or Grafana start those graphs.

AWX development has stalled. We wanted a replacement, so we wrote Koreograf.

## Status

Release [0.1.0-alpha.19](CHANGELOG.md). <!-- x-release-please-version -->
`Cargo.toml` uses the same pre-release version. The [beta contract](docs/beta.md) states what the beta keeps stable and what stays out of scope.

## Quick start

### Docker Compose

You need Docker Engine 20.10 or newer and Docker Compose v2, the `docker compose` command.

```bash
git clone https://github.com/koreograf/koreograf.git
cd koreograf
cp .env.example .env
docker compose up -d
docker compose cp koreograf:/var/lib/koreograf/initial-admin-password - | tar -xO
```

The UI is at `http://127.0.0.1:8080`. Sign in as `admin` with the password from the last command. The build override, the PostgreSQL overlay, the socket override, the volume name, and the forwarded variables are in [Installation](docs/installation.md#docker-compose).

### On a machine

```bash
cargo run
```

Rust 1.89 is the minimum in `Cargo.toml`, and `rustup` installs the pinned toolchain from `rust-toolchain.toml`. Without `KOREOGRAF_ADMIN_PASSWORD`, the first start writes the password to `data/initial-admin-password`. See [Installation](docs/installation.md#run-on-a-machine).

### Helm

```bash
helm upgrade --install koreograf deploy/helm/koreograf
```

If `admin.password` is empty, the first password is in the volume at `/var/lib/koreograf/initial-admin-password`. The chart defaults and `existingSecret` are in [Installation](docs/installation.md#helm).

## Documentation

- [Beta contract](docs/beta.md) — what the beta keeps stable and what stays out of scope.
- [Installation](docs/installation.md) — run on a machine, Docker Compose, and Helm.
- [PostgreSQL](docs/postgresql.md) — the second database backend and the move from SQLite.
- [Configuration](docs/configuration.md) — environment variables, runner mode, and languages.
- [Database and backup](docs/backup-restore.md) — the SQLite file, the key, and the backup zip.
- [Logs and Prometheus](docs/observability.md) — stdout fields and the metrics endpoint.
- [Organizations, teams, LDAP, and Active Directory](docs/authentication.md) — roles, directory sign-in, and users.
- [Jobs](docs/jobs.md) — tools, execution environments, playbooks, inventory sources, and the cache.
- [Workflows and webhooks](docs/workflows-webhooks.md) — graphs, Alertmanager and Grafana hooks, and the demo.
- [API](docs/api.md) — session cookie (`Secure` with `KOREOGRAF_COOKIE_SECURE`), team header, and routes.
- [Security](docs/security.md) — the trusted network, the key, and the backup zip.
- [Invariants](docs/invariants.md) — the rules the code relies on, the symbol for each one, and its test.
- [UI style guide](docs/ui-style-guide.md) — the rules and checklist for every browser UI change.
- [Harness](docs/harness.md) — the local Docker stack and the smaller checks.
- [Contributing](CONTRIBUTING.md) — local checks and what GitHub Actions runs.

For the demo, sign in, select the team `Plattform`, and press `Test alert` ([steps](docs/workflows-webhooks.md#demo)).

## Security

Koreograf is meant for a trusted network. Local jobs and arbitrary project paths are limited to administrators unless the environment opts in. See [Security](docs/security.md) and the [beta contract](docs/beta.md). Report vulnerabilities as described in [SECURITY.md](SECURITY.md).

## License

Koreograf is released under the [MIT license](LICENSE). Changes are listed in the [changelog](CHANGELOG.md).
