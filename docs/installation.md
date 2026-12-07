# Installation

The shortest commands are also in the [README](../README.md#quick-start).

## Run on a machine

Rust 1.89 is the minimum (`rust-version` in `Cargo.toml`). This repository pins 1.99.1 in `rust-toolchain.toml`, and rustup installs that toolchain in this checkout. You also need `ansible-playbook` and `tofu` on `PATH` when those tools should run locally. Git projects need `git`, and Ansible jobs on remote hosts need `ssh`. The shell health check needs only `sh`.

```bash
cargo run
```

`koreograf --version` prints that same version and exits before the server starts. `koreograf doctor` prints the runner preflight in the same block as the startup log. It exits with code 2 when the configured mode lacks something. It reads the saved runner mode from `KOREOGRAF_DATA` when that database exists. Otherwise it uses `KOREOGRAF_RUNNER`. Koreograf never installs a tool and never runs `sudo`.

The preflight checks `ansible-playbook` 2.14 or newer, `tofu` 1.6 or newer, a POSIX `sh`, `git`, and `ssh`. It also checks a Docker or Podman CLI whose daemon answers. The tools get two seconds; the container CLI gets ten. The startup log prints the result once and caches it for the **Overview** page.

Administrators can refresh it with **Check again** under **Settings → Jobs** or with `GET /api/runner/preflight`. A read-only personal API token cannot refresh it, because the GET writes the cached report. Missing `git` blocks project sync. Missing `ssh` is reported for Ansible.

| Tool | Debian and Ubuntu | Fedora and RHEL | macOS | Alpine | Vendor |
| --- | --- | --- | --- | --- | --- |
| Ansible | `apt install ansible`, then `/usr/bin/ansible-playbook` | `dnf install ansible-core`, then `/usr/bin/ansible-playbook` | `brew install ansible`, then `/opt/homebrew/bin/ansible-playbook` on Apple silicon or `/usr/local/bin/ansible-playbook` on Intel | `apk add ansible`, then `/usr/bin/ansible-playbook` | [Ansible installation guide](https://docs.ansible.com/ansible/latest/installation_guide/) |
| OpenTofu | the vendor `.deb`, then `/usr/bin/tofu` | the vendor DNF repository, then `/usr/bin/tofu` | `brew install opentofu`, then `/opt/homebrew/bin/tofu` on Apple silicon or `/usr/local/bin/tofu` on Intel | `apk add opentofu`, then `/usr/bin/tofu` | [OpenTofu installation](https://opentofu.org/docs/intro/install/) |
| Shell | `apt install dash`, then `/bin/sh` | `dnf install bash`, then `/bin/sh` | `/bin/sh` is part of macOS | BusyBox provides `/bin/sh` | [POSIX shell](https://pubs.opengroup.org/onlinepubs/9699919799/utilities/sh.html) |
| Git | `apt install git`, then `/usr/bin/git` | `dnf install git`, then `/usr/bin/git` | `/usr/bin/git`, or `brew install git` | `apk add git`, then `/usr/bin/git` | [Git downloads](https://git-scm.com/downloads) |
| SSH | `apt install openssh-client`, then `/usr/bin/ssh` | `dnf install openssh-clients`, then `/usr/bin/ssh` | `/usr/bin/ssh` is part of macOS | `apk add openssh-client`, then `/usr/bin/ssh` | [OpenSSH](https://www.openssh.com/) |
| Docker | [Docker Engine packages](https://docs.docker.com/engine/install/), then `/usr/bin/docker` | `dnf install docker`, then `/usr/bin/docker` | Docker Desktop or `brew install docker` | `apk add docker`, then `/usr/bin/docker` | [Docker Engine installation](https://docs.docker.com/engine/install/) |
| Podman | `apt install podman`, then `/usr/bin/podman` | `dnf install podman`, then `/usr/bin/podman` | `brew install podman` | `apk add podman`, then `/usr/bin/podman` | [Podman installation](https://podman.io/docs/installation) |

The paths differ when a package manager or Homebrew prefix installs elsewhere. The preflight reports the path it found, not the contents of `PATH`.

The UI is at `http://127.0.0.1:8080`. The process listens on `0.0.0.0:8080` by default, so the UI answers on every interface. Set `KOREOGRAF_BIND=127.0.0.1:8080` to restrict it to localhost. The language menu at the bottom of the sidebar and on the sign-in page switches the language. Create-lists share the same pill button, for example `+ Projekt`, `+ Zugang`, and `+ Umgebung` (English: `+ Project`, `+ Credential`, `+ Environment`).

Without `KOREOGRAF_ADMIN_PASSWORD`, the first start writes the password to `data/initial-admin-password` (mode `0600`) and logs the path. The password is not in the log. The process removes the file after the first successful sign-in of `admin` or after the admin password changes. Set a new password of at least 8 characters on the account page.

`KOREOGRAF_DATABASE_URL` with a `postgres://` or `postgresql://` value selects PostgreSQL; SQLite stays the default. Move an existing SQLite install with **Settings → Database** or `koreograf db migrate --to <url>` while the server is stopped. Requirements, per-install examples, and the migration guide are in [PostgreSQL](postgresql.md). Environment variables, including the runner mode, the database URL, the password file, and TLS, are in [Configuration](configuration.md).

## Debian and RPM packages

The release page has a `.deb` and an `.rpm` for `amd64` and `arm64`. Both hold the same static musl binary, the browser UI, the demo examples, and a systemd unit. The packages depend on `git`, an SSH client (`openssh-client` or `openssh-clients`), and `ca-certificates`. Ansible, OpenTofu, and a container engine stay manual installs; the tool table above applies. Compose and Helm below stay the container path.

Debian and Ubuntu:

```bash
sudo apt install ./koreograf_<version>_amd64.deb
```

Fedora and RHEL:

```bash
sudo dnf install ./koreograf_<version>_amd64.rpm
```

Use the `arm64` file on that architecture. The package creates the system user and group `koreograf` with home `/var/lib/koreograf` and no login shell. It owns `/var/lib/koreograf` with mode `0750` and starts `koreograf.service`. The unit reads `/etc/koreograf/koreograf.env` (mode `0600`, owner root). It runs `/usr/bin/koreograf` as `koreograf`, with a restart on failure.

The package sets `KOREOGRAF_DATA=/var/lib/koreograf` and `KOREOGRAF_BIND=127.0.0.1:8080`. The service listens on loopback until that file changes; edit it, then `sudo systemctl restart koreograf`. The unit turns on `NoNewPrivileges`, `PrivateTmp`, and a read-only `/home`, `/root`, and `/run/user`. For container runner mode, add `koreograf` to the `docker` group once (`sudo usermod -aG docker koreograf`) and restart the service. Without it a job fails at start with a line that names the missing socket.

```bash
curl -fsS http://127.0.0.1:8080/api/version
sudo systemctl status koreograf
```

`/api/version` returns the version in the package. The first start writes `initial-admin-password` to `/var/lib/koreograf` and logs the path, not the password. The process removes it after the first successful sign-in of `admin` or after the admin password changes.

Removing the package stops and disables the service. It keeps `/var/lib/koreograf` and `/etc/koreograf/koreograf.env`:

```bash
sudo apt remove koreograf
sudo dnf remove koreograf
```

## Assistant

The assistant is optional and off by default. Turn it on under **Settings → Assistant** and choose the provider, base URL, model, and optional API key. An environment-only install can use `KOREOGRAF_LLM=1`. Set `KOREOGRAF_LLM_PROVIDER` to `ollama` or `openai`, and set `KOREOGRAF_LLM_URL` and `KOREOGRAF_LLM_MODEL`. Also set either `KOREOGRAF_LLM_API_KEY` or `KOREOGRAF_LLM_API_KEY_FILE`.

The key file wins when both are set. The saved settings replace those variables after an administrator saves; **Use environment variables** clears them again. The variables and their defaults are in [Configuration](configuration.md#environment-variables).

Both provider kinds speak the OpenAI-compatible `/chat/completions` API. `ollama` adds `/v1` to a bare address such as `http://127.0.0.1:11434`. `openai` treats the address as a base URL. A local Ollama usually needs no key:

```bash
KOREOGRAF_LLM=1 \
KOREOGRAF_LLM_PROVIDER=ollama \
KOREOGRAF_LLM_URL=http://127.0.0.1:11434 \
KOREOGRAF_LLM_MODEL=llama3.1 \
cargo run
```

The assistant calls the same API and MCP tool set as the signed-in user. Read tools answer questions about projects, inventories, templates, workflows, schedules, jobs, and job output. The write tools `launch_template`, `launch_workflow`, `cancel_job`, `relaunch_job`, `sync_project`, and `sync_inventory` only create an in-app confirmation card. The user confirms before the call runs, and cancelling changes nothing. A viewer never gets a launch card; the assistant answers with a turn that explains the missing role.

When the assistant is on, a floating button in the bottom-right corner opens the panel over the current page. It shows a dismissible context chip for the job, workflow, run, template, inventory, host, group, project, or environment. The chip shows the record name once the page has loaded it. The tab keeps its transcript across a reload in `sessionStorage`. On a failed job page, **Explain this failure** opens the panel in place with the job metadata and redacted output already attached. The old `#/assistant` links redirect back to the page and open the panel.

A cloud provider receives every prompt, tool result, and explained job in that endpoint's network. Use a local Ollama, or an OpenAI-compatible gateway inside your network, when job data must not leave the installation. The redaction rules and the full trust model are in [Security](security.md).

## Editor MCP client

`koreograf mcp` speaks the Model Context Protocol over stdin and stdout and calls the running server over HTTP. Create a personal API token under **My account**, or a service-account token under **Service accounts**. Put it in the editor configuration. `KOREOGRAF_TEAM_ID` is optional; a tool argument `team_id` overrides it for that call. The process refuses to start with an empty token and writes its logs to stderr.

```json
{
  "mcpServers": {
    "koreograf": {
      "command": "koreograf",
      "args": ["mcp"],
      "env": {
        "KOREOGRAF_URL": "http://127.0.0.1:8080",
        "KOREOGRAF_TOKEN": "koro_replace-me",
        "KOREOGRAF_TEAM_ID": "your-team-id"
      }
    }
  }
}
```

## Docker Compose

You need Docker Engine 20.10 or newer, and Docker Compose v2. The published image is `linux/amd64` and `linux/arm64`. Pull requests compile the arm64 binary, and the tag workflow publishes the multi-architecture image.

```bash
git clone https://github.com/koreograf/koreograf.git
cd koreograf
cp .env.example .env
docker compose up -d
```

The UI is at `http://127.0.0.1:8080`. Sign in as `admin`. The first start writes the password to `/var/lib/koreograf/initial-admin-password` (mode `0600`) and logs the path, not the password. The image is `scratch` and has no `cat`, so read the file with `docker compose cp`:

```bash
docker compose cp koreograf:/var/lib/koreograf/initial-admin-password - | tar -xO
```

The service sets `restart: unless-stopped`, so it starts again after a Docker daemon restart or a host reboot. A container stopped with `docker compose stop` stays stopped.

Lists open their create and edit forms as overlays, so the list stays in view. A template uses tabs for General, Target, Options, and Variables. `#/templates?new=1` and `#/templates?edit=<id>&tab=target` open the same overlay after a reload, and Back closes it. A workflow is created in a small overlay and then opens in the editor.

Koreograf removes that file after the first successful sign-in of `admin` and after the admin password changes. Read it before you sign in. Set a new password of at least 8 characters on the account page. If the file is still there, the image has no `rm`. A one-off `alpine` container on the same volume deletes it.

The volume is `<project>_koreograf-data`. Compose takes the project name from the directory name, folded to lowercase, and `COMPOSE_PROJECT_NAME` overrides it. A checkout named `Koreograf` uses `koreograf_koreograf-data`, and `docker volume ls` shows it:

```bash
docker run --rm -v koreograf_koreograf-data:/data alpine rm /data/initial-admin-password
```

### PostgreSQL

SQLite stays the default. The `docker-compose.postgres.yml` overlay adds PostgreSQL 17 (`postgres:17`) on the private Compose network, with no published host port. It waits for its `pg_isready` healthcheck before Koreograf starts:

```bash
openssl rand -hex 24 > postgres-password
chmod 0400 postgres-password
sudo chown 10001:10001 postgres-password
docker compose -f docker-compose.yml -f docker-compose.postgres.yml up -d
```

Both services use `restart: unless-stopped`, and the base hardening stays in place. The overlay forwards `KOREOGRAF_DATABASE_URL`, `KOREOGRAF_DATABASE_PASSWORD_FILE`, and `KOREOGRAF_DATABASE_POOL_SIZE`. The password is only in `postgres-password`. `sslmode=disable` is safe only inside that private network.

The overlay is for fresh installs. To keep an existing SQLite volume, migrate before the first overlay start. Requirements, the backup hint, and the move from an existing SQLite volume are in [PostgreSQL](postgresql.md#docker-compose).

### Company certificate authorities

Koreograf trusts a company CA in addition to the public roots. Put the certificates in a directory on the host and mount it read-only at `/etc/koreograf/ca`. The directory holds files named `*.pem` or `*.crt`. Other files are ignored. The files must be readable by uid 10001.

A missing or empty directory leaves trust unchanged. A file that is not a PEM, or one that cannot be read, stops the start with one English line that names the file. Certificate verification is never turned off by this directory.

```yaml
volumes:
  - koreograf-data:/var/lib/koreograf
  - /srv/koreograf/ca:/etc/koreograf/ca:ro
```

The same certificates apply to LDAP, NetBox, and git. Git gets them through a bundle in `/tmp`, so the image needs no `update-ca-certificates` and stays `scratch`. The Helm chart mounts the same path when `caDirectory.enabled` is true; set `caDirectory.hostPath` to the directory on the node. A job container receives that trust store as well: the system bundle on the controller, plus every certificate in this directory.

The file is `ca-bundle.pem` in the job work directory. Git, curl, and Python read it through `GIT_SSL_CAINFO`, `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE`, and `CURL_CA_BUNDLE`. A missing or empty system bundle leaves the image trust store unchanged.

Compose pulls `ghcr.io/koreograf/koreograf:0.1.0-alpha.19`. <!-- x-release-please-version -->
It does not compile. This quick start describes that release. Features merged into `main` after it are not in the published image until the next release. Build this checkout without replacing that published tag:

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up --build -d
```

The local image is tagged `koreograf:local`. buildx is only for publishing a multi-architecture image. The published image holds the server binary, `git`, and a minimal `/bin/sh` for git's local transport. It also holds an SSH client, the static Docker CLI, a static `tini`, and CA certificates.

Ansible, OpenTofu, and shell jobs run in the execution environments the first start seeds. The image therefore has no `ansible-playbook`, `tofu`, `python3`, or interactive shell. The image sets `KOREOGRAF_CONTAINER_IMAGE=1`, and its runner preflight checks only the container CLI and socket. A saved `local` runner mode runs in a container there; the image has no local mode.

### Upgrading from an earlier image

An existing Docker install needs the Docker socket mounted when a job should run in an image. Enable it with `docker-compose.socket.yml` as described under [Docker socket](#docker-socket). The override works with any host socket group and needs no `KOREOGRAF_DOCKER_SOCKET_GID`. The local runner mode is removed from the image, and a saved `local` mode is switched to `docker`.

A job then needs a reachable socket. It fails at start with a line that names `/var/run/docker.sock` when the socket is missing. An older root-owned data volume is fixed by the root start of that override. Without it, use the one-time ownership fix below.

The base `docker-compose.yml` starts the process as uid 10001. A fresh named volume inherits the ownership of `/var/lib/koreograf` from the image. An older volume that is still owned by root needs a one-time ownership fix. Without the socket override, that is the only step that needs root:

```bash
docker compose run --rm -T --user 0 koreograf koreograf --version
```

`docker-compose.yml` sets `user: "10001:10001"`, so on its own the entrypoint never starts as root. It cannot fix an older root-owned volume. Run the command above once after upgrading such a volume. Or use the socket override, whose root start fixes it on every start.

The entrypoint in the binary creates the data directory. It gives an existing volume and its files to uid 10001. It joins the Docker socket group, sets `no_new_privs`, and drops to uid 10001 before it starts the server. It needs no shell, `setpriv`, `find`, or `chown`. With `docker-compose.socket.yml` the entrypoint starts as root and joins the socket group itself. Without it the process starts as uid 10001 and needs the socket's group through `group_add`.

`/sbin/tini` is PID 1 and starts `/usr/local/bin/koreograf entrypoint`. It forwards SIGTERM, so `docker stop` returns promptly, and it reaps orphaned processes. The server runs as its child, and the container stops when the server exits. A custom image command, Compose `entrypoint`, or Helm `command` replaces the tini entrypoint. Start the binary with `entrypoint` when a command should still fix the volume.

The UI is published on `127.0.0.1` only. To listen on every interface, change the port mapping to `8080:8080`. Use a reverse proxy with TLS when other machines should open the UI.

### First-run execution environments

The first start creates `Ansible (curated)`, `OpenTofu (curated)`, and `Shell (curated)` as global environments. It sets each as the default under **Settings → Jobs**. Their images are pinned by digest. Pull them on the Docker host before the first job, so the job does not wait for a download:

```bash
docker pull ghcr.io/ansible-community/community-ee-base:2.21.5-2@sha256:d42f2597080e8e34ce4d1f70f66f987fc841bd0bbeb680f8d234e94ef1afc60a
docker pull ghcr.io/opentofu/opentofu:1.13.11@sha256:5223c0208298aa2af371ed072cb2401b60823c5508e56060d0b89d60c19a691f
docker pull mcr.microsoft.com/devcontainers/base:bookworm@sha256:06701e75787b0b948709e803f95b42cabf37607b1c308c57471d6f0252149d87
```

For an air-gapped installation, pull and save them on a connected machine. Copy the archives and load them on the isolated host, then push them to the private registry:

```bash
docker pull ghcr.io/ansible-community/community-ee-base:2.21.5-2@sha256:d42f2597080e8e34ce4d1f70f66f987fc841bd0bbeb680f8d234e94ef1afc60a
docker save ghcr.io/ansible-community/community-ee-base:2.21.5-2@sha256:d42f2597080e8e34ce4d1f70f66f987fc841bd0bbeb680f8d234e94ef1afc60a -o ansible-ee.tar
# Repeat for the OpenTofu and Shell images, then copy the tar files.
docker load -i ansible-ee.tar
docker tag ghcr.io/ansible-community/community-ee-base:2.21.5-2@sha256:d42f2597080e8e34ce4d1f70f66f987fc841bd0bbeb680f8d234e94ef1afc60a registry.example.com/koreograf/ansible-ee:2.21.5-2
docker push registry.example.com/koreograf/ansible-ee:2.21.5-2
```

Set `KOREOGRAF_SEED_ENVIRONMENTS=0` when the curated images are not available. Create the three global environments with the registry image names instead. Then choose them as the defaults under **Settings → Jobs**. Image pulls use the Docker daemon, so sign in on the host with `docker login registry.example.com`. The `registry` credential in **Credentials** passes a host, user, and password to a job. Koreograf does not run `docker login` and does not pull with that credential.

### Docker socket

The Docker socket is off by default. Enable it with the socket override when a job should run in an image:

```bash
docker compose -f docker-compose.yml -f docker-compose.socket.yml up -d
```

The override mounts `/var/run/docker.sock`. The socket is root on the Docker host. It starts the entrypoint as root with only `CHOWN`, `DAC_OVERRIDE`, `SETUID`, and `SETGID`. It reads the socket's group, adds that group as the only supplementary group, and drops to uid 10001 with `no_new_privs` before the server starts.

It works with any host socket group, so no `KOREOGRAF_DOCKER_SOCKET_GID` is needed. A job then needs a reachable socket. It fails at start with a line that names `/var/run/docker.sock` when the socket is missing. `auto` uses the container runtime; `local` is not available in the image.

To keep the non-root start, keep the base file's `user` and add the socket and its host group in your own override:

```yaml
services:
  koreograf:
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
    group_add:
      - "${KOREOGRAF_DOCKER_SOCKET_GID:-999}"
```

Save it as `docker-compose.socket-group.yml` and pass the group from the host. For example: `KOREOGRAF_DOCKER_SOCKET_GID=$(stat -c '%g' /var/run/docker.sock) docker compose -f docker-compose.yml -f docker-compose.socket-group.yml up -d`. A wrong or missing group stops the container with one English line that names the group and the mode to set.

The job container does not receive the socket. It does receive the job directory, which holds the decrypted credential files for that job at mode `0600`. The job can read them. They are removed when the job ends.

The Compose service runs with a read-only root filesystem, a `tmpfs` on `/tmp`, `cap_drop: [ALL]`, `no-new-privileges`, and process and memory bounds. The socket override adds only the four capabilities the entrypoint uses before it drops. The data volume stays writable. A path that needs another writable directory needs its own volume or `tmpfs`.

Use the socket override with the build file when a job should run in an image and the checkout is newer than the published image. The image tag in `docker-compose.yml` is the last published release and can be older than these steps:

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml -f docker-compose.socket.yml up --build -d
```

Leave `KOREOGRAF_DATA_HOST` empty. Koreograf reads the daemon path of the `koreograf-data` volume and uses that path as the mount source. A path inside this container is not a path the daemon can mount. Set `KOREOGRAF_DATA_HOST` only when the lookup is wrong. A path the daemon cannot see fails the job before a container starts. The daemon then does not create empty `jobs/` or `cache/` directories on the host.

`KOREOGRAF_RUNNER=auto` uses Docker when the socket answers. The image has no local fallback, so a job fails with the socket line and the link to this page when the socket is missing. `local` is not available in the image. Mount details are in [Jobs](jobs.md#execution-environments). `tests/harness/scripts/ee-socket.sh` and `tests/harness/scripts/ee-awx.sh` run this setup. They are not part of `cargo test`, and CI does not start them.

The named volume in the file is `koreograf-data`. Compose prefixes the project name, so `docker volume ls` shows `<project>_koreograf-data`. The project name is the directory name in lowercase unless `COMPOSE_PROJECT_NAME` is set. A checkout named `Koreograf` therefore uses `koreograf_koreograf-data`.

Copy `.env.example` to `.env` when a forwarded variable should change. Compose reads `.env` for substitution. It ignores `KOREOGRAF_BIND`, `KOREOGRAF_DATA`, `KOREOGRAF_WEB`, and `KOREOGRAF_EXAMPLES` from that file; those four are fixed in `docker-compose.yml`. Comments in that file are English.

Log format and the database URL are forwarded. A proxy variable is forwarded only when it is set. A value already exported in the shell is used for that substitution too. The two lists are in [Configuration](configuration.md#docker-compose).

A path project is a directory inside the container, not a path on your laptop. The migration variables are in [Move from a binary or systemd install](#move-from-a-binary-or-systemd-install). Mount it and allow that directory. The stock compose file does not forward `KOREOGRAF_PROJECT_ROOTS`. Add the variable to the existing `environment` map, and add the mount next to `koreograf-data`:

```yaml
environment:
  KOREOGRAF_PROJECT_ROOTS: /srv/projects
volumes:
  - ./my-project:/srv/projects/my-project:ro
```

Use `/srv/projects/my-project` as `source` with `source_type` `path`. The examples directory in the image is already allowed, so the seeded Demo project needs no extra mount. Details are in [Jobs](jobs.md#path-projects).

## Move from a binary or systemd install

Koreograf keeps the database and `secret.key` in one data directory (`KOREOGRAF_DATA`, default `./data`). The container keeps the same directory in the `koreograf-data` volume. Both paths below need an empty volume on the new host. Keep the old installation running until the checks pass.

### Preferred: backup, then restore on start

On the old host, sign in as an administrator and open **Backup**. Enable **Include OpenTofu state** when jobs use OpenTofu, and download `koreograf-backup.zip`. The zip contains the database, `secret.key`, and optionally the OpenTofu state. Keep it safe: it can read every credential.

Copy the file to the new Docker host and start with an empty volume:

```bash
mkdir -p /srv/koreograf/restore
cp koreograf-backup.zip /srv/koreograf/restore/
```

Add the file and the variable to the service in `docker-compose.yml`:

```yaml
environment:
  KOREOGRAF_RESTORE_FROM: /restore/koreograf-backup.zip
volumes:
  - /srv/koreograf/restore:/restore
```

Then start the stack:

```bash
docker compose up -d
docker compose logs -f koreograf
```

The log says that the installation was restored and names the marker file. The file is renamed so the next start does not restore it again. Remove the two lines and run `docker compose up -d` again after the restore. Or leave them: a non-empty data directory ignores the variable with a warning.

Check the sign-in, the credentials, and an OpenTofu `plan` before you switch DNS or the reverse proxy to the new host. `secret.key` is inside the backup; without it the restored credentials cannot be decrypted. Do not delete or replace it afterwards.

### Existing data directory

This path copies the directory over without a zip. Mount the old directory read-only:

```yaml
environment:
  KOREOGRAF_IMPORT_FROM: /import
  # Only when path projects move. Comma-separate several mappings; do not guess.
  KOREOGRAF_PATH_MAP: /home/user/projects=/projects
  # Copy the rest of the cache too. The OpenTofu state is always copied.
  KOREOGRAF_IMPORT_CACHE: "1"
volumes:
  - /srv/koreograf/old-data:/import:ro
```

Start with an empty `koreograf-data` volume:

```bash
docker compose up -d
docker compose logs -f koreograf
```

Koreograf validates `koreograf.db` and `secret.key`. It copies the database with the SQLite backup API, which stays consistent while the old service still runs and writes its WAL. It copies the key and the OpenTofu state, and writes a report. A cleanly stopped old service without a WAL file works as well.

The import is all or nothing: it writes into a staging directory. It moves the result into the volume only when everything is complete. A failed start therefore leaves the volume empty and retries on the next start. It never writes to `/import`. If the volume already has data, it logs a warning and imports nothing.

The log and **Overview** list stored paths that do not exist in the container, for example `/home/user/projects/demo`. Mount them at the same path or map the prefix with `KOREOGRAF_PATH_MAP=OLD=NEW`. A mapping is applied once during the import and stored in the database; a later start does not apply it again. Paths that are not mapped stay unchanged.

The new files belong to uid 10001. Check sign-in, credentials, path projects, and an OpenTofu `plan` before switching DNS or the reverse proxy. Remove the import lines afterwards so the next start does not read the old directory.

## Helm

```bash
helm upgrade --install koreograf deploy/helm/koreograf
```

The chart version, `appVersion`, and `image.tag` are `0.1.0-alpha.19`. <!-- x-release-please-version -->
The chart pulls `ghcr.io/koreograf/koreograf:0.1.0-alpha.19`, the same image Compose uses. <!-- x-release-please-version -->
It is published for `linux/amd64` and `linux/arm64`. On another architecture, build the image and set `image.repository` and `image.tag` to that build.

By default the pod runs as uid and gid 10001. It uses `fsGroup` 10001, `runAsNonRoot`, a read-only root filesystem, and a `tmpfs` on `/tmp`. It also drops capabilities, blocks privilege escalation, and uses the runtime default seccomp profile. `fsGroup` is what makes an existing volume readable. A volume driver that ignores `fsGroup` leaves root-owned files. This pod cannot change them because it does not start as root.

Set `runner.dockerSocket.enabled` and `runner.dockerSocket.group` to the socket's gid (`stat -c '%g' /var/run/docker.sock` on the host). The chart keeps uid 10001 and puts that gid in `supplementalGroups`; it does not switch to root. A wrong group stops the container with a clear line in the pod log.

A non-empty `podSecurityContext` or `securityContext` replaces that default completely. It then has to include the supplemental group, `readOnlyRootFilesystem`, and the `/tmp` mount itself. The chart does not set a container command, so the binary entrypoint prepares the volume for uid 10001. A pod `command` replaces that entrypoint. It has to start `koreograf entrypoint` when it should still fix an existing volume.

Set `existingSecret` to a Secret managed outside this chart. The chart then skips its own Secret. The Deployment reads `existingSecretKeys.adminPassword` and `existingSecretKeys.secretKey`. When `ldap.url` is set it also reads `existingSecretKeys.ldapBindPassword`. When `metrics.token` is set it reads `existingSecretKeys.metricsToken`.

Those keys have to exist in the Secret. The defaults are `admin-password`, `secret-key`, `ldap-bind-password`, and `metrics-token`.

`replicaCount` is 1 and stays 1 under the [beta contract](beta.md). A second pod on the same SQLite file loses writes. The other values in `values.yaml` keep their meaning under that contract too; a renamed or removed value is listed as breaking. The Docker socket is off by default (`runner.dockerSocket.enabled`).

Probes run `koreograf healthcheck`, which calls `/healthz`. Prometheus can scrape `GET /metrics` on the same port. Without a token only a loopback client may scrape, such as a sidecar in the pod's network namespace. A Prometheus server on another host or another container gets `401`. That includes a scraper on the Docker host that reaches a published Compose port. Such a request arrives from the bridge gateway, not from loopback.

Set `metrics.token` to allow that scrape with `Authorization: Bearer <token>`; the chart stores the value in its Secret. Compose forwards `KOREOGRAF_METRICS_TOKEN` from `.env` the same way. An internal-only bind behind a reverse proxy also narrows who can reach the endpoint. A remote scrape through that proxy still needs the token. For example:

```yaml
metrics:
  token: "replace-with-a-long-random-token"
```

```bash
curl -H "Authorization: Bearer $KOREOGRAF_METRICS_TOKEN" http://127.0.0.1:8080/metrics
```

The counters belong to this one replica and live only in memory. If `admin.password` is empty, the first password is in the volume at `/var/lib/koreograf/initial-admin-password`. The process removes that file after the first successful sign-in of `admin` or after the admin password changes.

The chart has no extra-volume value. A path project needs a volume and a volume mount added to the deployment. It also needs `KOREOGRAF_PROJECT_ROOTS` set to that directory. A path outside an allowed root can be saved by an administrator and still does not run. The examples directory in the image is already allowed.
