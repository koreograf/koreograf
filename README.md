# Koreograf

[![ci](https://github.com/koreograf/koreograf/actions/workflows/ci.yml/badge.svg)](https://github.com/koreograf/koreograf/actions/workflows/ci.yml)

Koreograf runs team-scoped automation. One Rust binary serves the API, the browser UI, and the job runner. Ansible, OpenTofu, and shell run as jobs. Workflows are directed graphs. Webhooks from Alertmanager or Grafana start those graphs.

## Status

Release [0.1.0-alpha.18](CHANGELOG.md). <!-- x-release-please-version -->
`Cargo.toml` uses the same pre-release version.

The beta starts at `0.1.0-beta.1`. From that tag, `/api/v1` is stable, `/api` stays a deprecated alias until `1.0.0`, database and backup upgrades are forward-only, and the documented environment variables and Helm values keep their meaning. [Beta contract](docs/beta.md) states that and what stays out of scope: a trusted network, no high-availability setup, and one replica.

Koreograf is not a replacement for AWX and not a rebuild of Semaphore. There are no surveys and no Receptor. A schedule can start a job or a workflow at a local clock time. SQLite is the default database. PostgreSQL is the second backend and serves the same API, browser UI, and features; backups work on both engines, and `koreograf db migrate` or **Settings → Database** moves a SQLite installation to PostgreSQL. See [docs/postgresql.md](docs/postgresql.md).

## Quick start

### Docker Compose

You need Docker Engine 20.10 or newer and Docker Compose v2, the `docker compose` command. The published image is `linux/amd64` and `linux/arm64`.

```bash
git clone https://github.com/koreograf/koreograf.git
cd koreograf
cp .env.example .env
docker compose up -d
```

Compose pulls `ghcr.io/koreograf/koreograf:0.1.0-alpha.18`. <!-- x-release-please-version -->
It does not compile. This quick start describes that release. Features merged into `main` after it are not in the published image until the next release; use the build path below for those. Build this checkout without replacing that published tag:

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up --build -d
```

The local image is tagged `koreograf:local`. buildx is only for publishing a multi-architecture image.

The port mapping is `127.0.0.1:8080:8080`, so the UI is only on loopback. Change it to `8080:8080` to publish every interface, and put TLS on a reverse proxy when other machines should reach the UI.

The service sets `restart: unless-stopped`, so the container starts again after a Docker daemon restart or a host reboot. A container stopped with `docker compose stop` stays stopped.

To run on PostgreSQL instead of SQLite, use the overlay. It starts PostgreSQL 17 on a private network with no published host port and reads the password from `postgres-password`; create that file first as described in [PostgreSQL](docs/postgresql.md#docker-compose). The overlay is for fresh installs; to keep an existing SQLite volume, migrate before the first overlay start.

```bash
docker compose -f docker-compose.yml -f docker-compose.postgres.yml up -d
```

SQLite remains the default without the overlay.

The UI is at `http://127.0.0.1:8080`. Sign in as `admin`. The generated password is one line in the container. The file is mode `0600`, and the password is not written to the log. The image is `scratch` and has no `cat`, so read the file with `docker compose cp`:

```bash
docker compose cp koreograf:/var/lib/koreograf/initial-admin-password - | tar -xO
```

Lists open their create and edit forms as overlays, so the list stays in view. A template uses tabs for General, Target, Options, and Variables. `#/templates?new=1` and `#/templates?edit=<id>&tab=target` open the same overlay after a reload, and Back closes it. A workflow is created in a small overlay and then opens in the editor.

Koreograf removes that file after the first successful sign-in of `admin` and after the admin password changes, so read it before you sign in. Set a new password of at least 8 characters on the account page (the name in the sidebar). If the file is still there, the image has no `rm`, so a one-off `alpine` container on the same volume deletes it:

```bash
docker run --rm -v koreograf_koreograf-data:/data alpine rm /data/initial-admin-password
```

The volume is `<project>_koreograf-data`. Compose takes the project name from the directory name, folded to lowercase, so a checkout named `Koreograf` uses `koreograf_koreograf-data`. `docker volume ls` shows it. `COMPOSE_PROJECT_NAME` overrides the project name.

Compose ignores `KOREOGRAF_BIND`, `KOREOGRAF_DATA`, `KOREOGRAF_WEB`, and `KOREOGRAF_EXAMPLES` from `.env`. It fixes those four inside the container. The other names in `.env.example` are forwarded. Comments in that file are English.

### On a machine

Rust 1.89 is the minimum in `Cargo.toml`. This repository pins 1.96.0 in `rust-toolchain.toml`, and rustup installs that toolchain when you build here.

```bash
cargo run
```

The process listens on `0.0.0.0:8080` by default, so the UI answers on every interface; set `KOREOGRAF_BIND=127.0.0.1:8080` to restrict it to localhost. Without `KOREOGRAF_ADMIN_PASSWORD`, the first start writes the password to `data/initial-admin-password` and logs that path. The process removes the file after the first successful sign-in of `admin` or after the admin password changes.

### Helm

```bash
helm upgrade --install koreograf deploy/helm/koreograf
```

If `admin.password` is empty, the first password is in the volume at `/var/lib/koreograf/initial-admin-password`. The process removes that file after the first successful sign-in of `admin` or after the admin password changes. Set `existingSecret` when the admin password, the secret key, and the LDAP bind password already live in a Secret. `existingSecretKeys` selects the key names. The chart then skips its own Secret. Tool requirements, the image tag, the non-root defaults, and path projects are in [Installation](docs/installation.md). A copy-paste API session is in [API](docs/api.md#walkthrough).

## End-to-end harness

A local Docker stack runs the demo workflow, an Ansible ping, an LDAP sign-in, and a NetBox inventory against this checkout. Run it on a machine with Docker. The CI workflow does not start this stack, and `cargo test` does not need Docker.

The stack builds Koreograf from the current source. It also starts OpenLDAP, NetBox 4.7 with its own PostgreSQL and Valkey, and SSH targets for Debian, Ubuntu, Rocky Linux, and AlmaLinux. One more container is that Debian image without `sshd`, and the ping inventory names it as an unreachable host. The containers share a private bridge. Published ports listen on `127.0.0.1` only. The harness compose file is `tests/harness/compose.yml`. The published image stays in `docker-compose.yml`.

You need Docker Engine 20.10 or newer, Docker Compose v2, Python 3, `openssl`, and `ssh-keygen`. The first start compiles the release binary and pulls the lab images. Plan for about 4 GB of RAM, several GB of disk, and a long first build. NetBox migrations take a few minutes after that.

`tests/harness/scripts/up.sh` writes passwords, an SSH key, and a NetBox token under `tests/harness/.secrets/`. That directory is gitignored. `tests/harness/.env.example` lists the names with placeholders. The generated values belong to this lab. They are not production credentials.

```bash
tests/harness/scripts/up.sh
tests/harness/scripts/verify.sh
tests/harness/scripts/down.sh
```

`verify.sh` exits non-zero when a check fails. It covers `/healthz`, an admin sign-in, a successful run of the demo workflow `Self-Heal Ablauf`, one Ansible ping of the four distros, an LDAP user on the team `Plattform`, and a NetBox inventory whose host count is the two seeded devices.

`down.sh -v` removes the volumes. The next `up.sh` creates the directory entries and the devices again. Without `-v`, a second start keeps the data and the seed scripts leave existing entries in place.

Run `down.sh -v` once after the harness moved from Postgres 16 to 18. Postgres 18 stores its data under a different path inside the volume, and the newer image refuses to start on the old layout. The seed scripts rebuild the lab data, so no `pg_upgrade` is needed.

Run `down.sh -v` once after the harness replaced Redis with Valkey. The cache volume is now `netbox-valkey`, and the old `netbox-redis` volume would stay behind unused. NetBox keeps no state that the seed scripts do not recreate.

`tests/harness/scripts/ldap-groups.sh` is a smaller check for the LDAP group search. It is not part of `cargo test`, and CI does not start it. The script needs the tools above plus Cargo. It starts only OpenLDAP, on `127.0.0.1:1389`, and runs this checkout with `cargo run`. Only the service account can read `ou=groups`. The lab user is a `groupOfNames` member, and the team `Plattform` stores that group's DN. Sign-in returns the team. The script then sends sign-in through a proxy on `127.0.0.1:1390` that drops the service re-bind. Sign-in still succeeds, the team is no longer listed, and the warning in the log does not contain the password. `tests/harness/scripts/ldap-groups.sh down` stops that OpenLDAP. Add `-v` to remove its volumes. The full harness above is unchanged.

`tests/harness/scripts/ee-socket.sh` checks execution environments with the Docker socket mounted. It is not part of `cargo test`, and CI does not start it. The script builds this checkout, mounts the socket and a named volume, runs a shell job in that image, cancels a second job and checks that its container is gone, then sets a wrong `KOREOGRAF_DATA_HOST` and checks that the job fails before a container starts. `tests/harness/scripts/ee-socket.sh down` removes that stack.

`tests/harness/scripts/ee-awx.sh` uses that same socket setup with `quay.io/ansible/awx-ee:latest` on `127.0.0.1:18084`. It is not part of `cargo test`, and CI does not start it. The script checks that a shell job finishes and that `container.env` stays mode `0600`. `tests/harness/scripts/ee-awx.sh down` removes that stack.

`tests/harness/scripts/ee-seeded.sh` runs an Ansible, an OpenTofu, and a shell demo job on a fresh install with only the seeded default execution environments. It skips with a message when no container runtime answers. It is not part of `cargo test`, and CI does not start it. `tests/harness/scripts/ee-seeded.sh down` removes that stack.

The UI is at `http://127.0.0.1:18080`. The admin password is the file `tests/harness/.secrets/admin-password`. NetBox is at `http://127.0.0.1:18081` when you want to look at the devices.

The demo project asks Galaxy for `ansible.posix` 1.6.2. The role itself uses `ansible.builtin`. A Galaxy failure is logged and the play still runs.

## Demo

Sign in, select the team `Plattform`, and press `Test alert`. The workflow runs the files in [examples/demo](examples/demo). The steps are in [Workflows and webhooks](docs/workflows-webhooks.md#demo).

An external call to the webhook URL is rejected on a default install because local runs are limited to administrators. On a trusted network, set `KOREOGRAF_LOCAL_RUNNER_FOR=all`, or attach an execution environment with the Docker socket ([Configuration](docs/configuration.md#environment-variables)).

## OpenTofu state

`plan` reads the saved state and does not change resources. `apply` keeps that state for one team and one template at `data/cache/<team>/tofu-state/<template>/terraform.tfstate`. The next apply of the same template sees the resources from the last run. The launch dialog and **Launch with options** let an operator choose `plan` or `apply` for one run; the template keeps its saved action. Plan first, then apply on the same template: the apply adds the resources and a second apply reports no changes. Two templates that point at the same module still have separate local state, so a plan template does not see what an apply template created. Use a remote backend when state has to be shared between templates, survive a new data directory, or be used from more than one machine. The plugin cache stays at `data/cache/<team>/tofu`, and `TF_DATA_DIR` stays in the job directory. Another team has a different directory. The state file is local to this controller and is not in the backup zip. `apply` writes a warning when the module has no remote backend. Details are in [Jobs](docs/jobs.md#what-the-cache-changes).

## Job output

Each of stdout and stderr keeps the first three quarters of a line limit and the last quarter. The default limit is 8000 lines, so a long job keeps the first 6000 and the last 2000. A marker line between those parts says how many lines were left out. Lines after a cancel are still discarded.

`KOREOGRAF_JOB_OUTPUT_LINES` sets the limit. Values outside 100 to 100000 are clamped. An administrator can change the same limit under Settings. The next job uses the new value. The tail lines wait in memory until the stream ends, and that buffer stays within 8 MiB per stream.

`GET /api/jobs/{id}/output` downloads the kept log. The file stops at 8 MiB and then ends with `… output truncated.` The job page shows that log. The job page renders a safe subset of ANSI: SGR colours, bold, dim, italic, and underline become allowlisted spans, while every other escape sequence is dropped and the payload stays literal text. stderr keeps a light background and a left gutter next to its colour. When a process exits, the runner writes one `Exit code: N` system line, so the finished job and its download keep the code, and the job header shows it next to the duration. When more than 2000 lines are stored, the page shows the start and the end plus a translated marker with the number of lines left out in the middle. The job page says when the download is capped.

Play recap lines and `fatal:` lines are read from the whole stream, including lines that are not kept, so failed hosts still follow the real end of the play.

## Documentation

- [Beta contract](docs/beta.md) — what the beta keeps stable and what stays out of scope.
- [Installation](docs/installation.md) — run on a machine, Docker Compose, and Helm.
- [Configuration](docs/configuration.md) — environment variables, runner mode, and languages.
- [Database and backup](docs/backup-restore.md) — the SQLite file, the key, and the backup zip.
- [Logs and Prometheus](docs/observability.md) — stdout fields and the metrics endpoint.
- [Organizations, teams, LDAP, and Active Directory](docs/authentication.md) — roles, directory sign-in, and users.
- [Jobs](docs/jobs.md) — tools, execution environments, playbooks, inventory sources, and the cache.
- [Workflows and webhooks](docs/workflows-webhooks.md) — graphs, Alertmanager and Grafana hooks, and the demo.
- [API](docs/api.md) — session cookie (`Secure` with `KOREOGRAF_COOKIE_SECURE`), team header, and routes.
- [Security](docs/security.md) — the trusted network, the key, and the backup zip.
- [Contributing](CONTRIBUTING.md) — local checks and what GitHub Actions runs.

## Security

Koreograf is meant for a trusted network. Local jobs and arbitrary project paths are limited to administrators unless the environment opts in. See [Security](docs/security.md) and the [beta contract](docs/beta.md). Report vulnerabilities as described in [SECURITY.md](SECURITY.md).

## License

Koreograf is released under the [MIT license](LICENSE). Changes are listed in the [changelog](CHANGELOG.md).
