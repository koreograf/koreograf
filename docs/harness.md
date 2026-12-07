# End-to-end harness

A local Docker stack runs the demo workflow, an Ansible ping, an LDAP sign-in, and a NetBox inventory against this checkout. Run it on a machine with Docker. The CI workflow does not start this stack, and `cargo test` does not need Docker.

The stack builds Koreograf from the current source. It also starts OpenLDAP, NetBox 4.7 with its own PostgreSQL and Valkey, and SSH targets for Debian, Ubuntu, Rocky Linux, and AlmaLinux. One more container is that Debian image without `sshd`, and the ping inventory names it as an unreachable host. The containers share a private bridge. Published ports listen on `127.0.0.1` only. The harness compose file is `tests/harness/compose.yml`.

The published image stays in `docker-compose.yml`.

You need Docker Engine 20.10 or newer, Docker Compose v2, Python 3, `openssl`, and `ssh-keygen`. The first start compiles the release binary and pulls the lab images. Plan for about 4 GB of RAM, several GB of disk, and a long first build. NetBox migrations take a few minutes after that.

`tests/harness/scripts/up.sh` writes passwords, an SSH key, and a NetBox token under `tests/harness/.secrets/`. That directory is gitignored. `tests/harness/.env.example` lists the names with placeholders. The generated values belong to this lab. They are not production credentials.

```bash
tests/harness/scripts/up.sh
tests/harness/scripts/verify.sh
tests/harness/scripts/down.sh
```

`verify.sh` exits non-zero when a check fails. It covers `/healthz`, an admin sign-in, a successful run of the demo workflow `Self-Heal Ablauf`, and one Ansible ping of the four distros. It also checks an LDAP user on the team `Plattform` and a NetBox inventory whose host count is the two seeded devices.

`down.sh -v` removes the volumes. The next `up.sh` creates the directory entries and the devices again. Without `-v`, a second start keeps the data and the seed scripts leave existing entries in place.

Run `down.sh -v` once after the harness moved from Postgres 16 to 18. Postgres 18 stores its data under a different path inside the volume, and the newer image refuses to start on the old layout. The seed scripts rebuild the lab data, so no `pg_upgrade` is needed.

Run `down.sh -v` once after the harness replaced Redis with Valkey. The cache volume is now `netbox-valkey`, and the old `netbox-redis` volume would stay behind unused. NetBox keeps no state that the seed scripts do not recreate.

`tests/harness/scripts/ldap-groups.sh` is a smaller check for the LDAP group search. It is not part of `cargo test`, and CI does not start it. The script needs the tools above plus Cargo. It starts only OpenLDAP, on `127.0.0.1:1389`, and runs this checkout with `cargo run`. Only the service account can read `ou=groups`. The lab user is a `groupOfNames` member, and the team `Plattform` stores that group's DN.

Sign-in returns the team. The script then sends sign-in through a proxy on `127.0.0.1:1390` that drops the service re-bind. Sign-in still succeeds, the team is no longer listed, and the warning in the log does not contain the password. `tests/harness/scripts/ldap-groups.sh down` stops that OpenLDAP. Add `-v` to remove its volumes. The full harness above is unchanged.

`tests/harness/scripts/ee-socket.sh` checks execution environments with the Docker socket mounted. It is not part of `cargo test`, and CI does not start it. The script builds this checkout, mounts the socket and a named volume, and runs a shell job in that image. It cancels a second job and checks that its container is gone. It then sets a wrong `KOREOGRAF_DATA_HOST` and checks that the job fails before a container starts. `tests/harness/scripts/ee-socket.sh down` removes that stack.

`tests/harness/scripts/ee-awx.sh` uses that same socket setup with `quay.io/ansible/awx-ee:latest` on `127.0.0.1:18084`. It is not part of `cargo test`, and CI does not start it. The script checks that a shell job finishes and that `container.env` stays mode `0600`. `tests/harness/scripts/ee-awx.sh down` removes that stack.

`tests/harness/scripts/ee-seeded.sh` runs an Ansible, an OpenTofu, and a shell demo job on a fresh install with only the seeded default execution environments. It skips with a message when no container runtime answers. It is not part of `cargo test`, and CI does not start it. `tests/harness/scripts/ee-seeded.sh down` removes that stack.

The UI is at `http://127.0.0.1:18080`. The admin password is the file `tests/harness/.secrets/admin-password`. NetBox is at `http://127.0.0.1:18081` when you want to look at the devices.

The demo project asks Galaxy for `ansible.posix` 1.6.2. The role itself uses `ansible.builtin`. A Galaxy failure is logged and the play still runs.

The socket setup that `ee-socket.sh` and `ee-awx.sh` use is in [Installation](installation.md#docker-socket).
