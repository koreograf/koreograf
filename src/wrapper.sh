#!/bin/sh
# Job entrypoint. Koreograf sets the KOREOGRAF_* variables.
# shellcheck disable=SC2153 # The runner exports KOREOGRAF_* before this script starts.
set -u

log() {
  printf '%s\n' "KOREOGRAF $1"
}

# OpenSSH aborts locally with "No user exists for uid …" when getpwuid()
# fails, before it dials the remote host. ansible-builder images run as a
# numeric uid and append that uid from their entrypoint. Koreograf replaces
# the entrypoint, so the same line is written here. A local run keeps
# KOREOGRAF_WORK on the host and must not touch /etc/passwd.
uid_in_passwd() {
  probe=$1
  if command -v getent >/dev/null 2>&1; then
    getent passwd "$probe" >/dev/null 2>&1
    return $?
  fi
  awk -F: -v uid="$probe" '$3 == uid { found = 1 } END { exit found ? 0 : 1 }' /etc/passwd
}

ensure_container_user() {
  uid=$(id -u)
  if uid_in_passwd "$uid"; then
    return 0
  fi
  if [ ! -w /etc/passwd ]; then
    log "UID ${uid} is missing from /etc/passwd and the file is not writable. SSH then fails with 'No user exists for uid'."
    return 0
  fi
  gid=$(id -g)
  home="${HOME:-/runner/work}"
  if [ -s /etc/passwd ]; then
    nl=$(printf '\n')
    last=$(tail -c 1 /etc/passwd 2>/dev/null || true)
    if [ "$last" != "$nl" ]; then
      printf '\n' >> /etc/passwd
    fi
  fi
  printf '%s\n' "${uid}:x:${uid}:${gid}:container user:${home}:/bin/sh" >> /etc/passwd
  log "UID ${uid} was missing from /etc/passwd and was added."
}

if [ "${KOREOGRAF_WORK}" = "/runner/work" ]; then
  ensure_container_user
fi

mkdir -p "$KOREOGRAF_COLLECTIONS" "$KOREOGRAF_ROLES" "$KOREOGRAF_TOFU" "$KOREOGRAF_WORK/tmp"

if [ -n "${KOREOGRAF_GIT_PASSWORD_FILE:-}" ] || [ -n "${KOREOGRAF_GIT_KEY_PASSPHRASE_FILE:-}" ]; then
  cat > "$KOREOGRAF_WORK/git-askpass" <<'EOF'
#!/bin/sh
case "$1" in
  *sername*)
    if [ -n "${KOREOGRAF_GIT_PASSWORD_FILE:-}" ]; then
      printf '%s\n' "${KOREOGRAF_GIT_USERNAME:-git}"
    fi
    ;;
  *assphrase*)
    if [ -n "${KOREOGRAF_GIT_KEY_PASSPHRASE_FILE:-}" ]; then
      cat "$KOREOGRAF_GIT_KEY_PASSPHRASE_FILE"
    fi
    ;;
  *)
    if [ -n "${KOREOGRAF_GIT_PASSWORD_FILE:-}" ]; then
      cat "$KOREOGRAF_GIT_PASSWORD_FILE"
    fi
    ;;
esac
EOF
  chmod 700 "$KOREOGRAF_WORK/git-askpass"
  if [ -n "${KOREOGRAF_GIT_PASSWORD_FILE:-}" ]; then
    export GIT_ASKPASS="$KOREOGRAF_WORK/git-askpass"
    export GIT_TERMINAL_PROMPT=0
  fi
fi
if [ -n "${KOREOGRAF_GIT_SSH_KEY:-}" ]; then
  cat > "$KOREOGRAF_WORK/git-ssh" <<'EOF'
#!/bin/sh
if [ -n "${KOREOGRAF_GIT_KEY_PASSPHRASE_FILE:-}" ]; then
  SSH_ASKPASS="$KOREOGRAF_WORK/git-askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=none exec ssh -i "$KOREOGRAF_GIT_SSH_KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new "$@"
fi
exec ssh -i "$KOREOGRAF_GIT_SSH_KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new "$@"
EOF
  chmod 700 "$KOREOGRAF_WORK/git-ssh"
  export GIT_SSH="$KOREOGRAF_WORK/git-ssh"
  export GIT_SSH_VARIANT=ssh
fi

clear_git_auth() {
  rm -f "$KOREOGRAF_WORK/git-askpass" "$KOREOGRAF_WORK/git-ssh"
  if [ -n "${KOREOGRAF_GIT_PASSWORD_FILE:-}" ]; then
    rm -f "$KOREOGRAF_GIT_PASSWORD_FILE"
  fi
  if [ -n "${KOREOGRAF_GIT_SSH_KEY:-}" ]; then
    rm -f "$KOREOGRAF_GIT_SSH_KEY"
  fi
  if [ -n "${KOREOGRAF_GIT_KEY_PASSPHRASE_FILE:-}" ]; then
    rm -f "$KOREOGRAF_GIT_KEY_PASSPHRASE_FILE"
  fi
  unset GIT_ASKPASS GIT_SSH GIT_SSH_VARIANT GIT_TERMINAL_PROMPT
  unset KOREOGRAF_GIT_PASSWORD_FILE KOREOGRAF_GIT_USERNAME KOREOGRAF_GIT_SSH_KEY KOREOGRAF_GIT_KEY_PASSPHRASE_FILE
}

list_cols() {
  root="$active_collections/ansible_collections"
  if [ -d "$root" ]; then
    find "$root" -mindepth 2 -maxdepth 2 -type d | sed "s|^$root/||" | sort
  fi
}

role_requirements() {
  awk '
    function trim(value) {
      sub(/^[^:]*:[[:space:]]*/, "", value)
      sub(/[[:space:]]+$/, "", value)
      gsub(/^["'"'"']|["'"'"']$/, "", value)
      return value
    }
    function flush() {
      if (name == "" && src != "") {
        name = src
        sub(/^git\+/, "", name)
        sub(/\/+$/, "", name)
        sub(/\.git$/, "", name)
        sub(/.*\//, "", name)
      }
      if (name != "") printf "%s\t%s\t%s\t%s\n", name, version, src, scm
      name = ""
      src = ""
      version = ""
      scm = ""
    }
    /^[[:space:]]*#/ { next }
    /^[^[:space:]]/ {
      if (in_roles) flush()
      in_roles = ($0 ~ /^roles:[[:space:]]*(#.*)?$/)
      next
    }
    !in_roles { next }
    /^[[:space:]]*-[[:space:]]*/ {
      flush()
      line = $0
      sub(/^[[:space:]]*-[[:space:]]*/, "", line)
      if (line ~ /^name:/) name = trim(line)
      else if (line ~ /^src:/) src = trim(line)
      else if (line ~ /^version:/) version = trim(line)
      else if (line ~ /^scm:/) scm = trim(line)
      else if (line !~ /:/) name = line
      next
    }
    /^[[:space:]]*name:/ { name = trim($0); next }
    /^[[:space:]]*src:/ { src = trim($0); next }
    /^[[:space:]]*version:/ { version = trim($0); next }
    /^[[:space:]]*scm:/ { scm = trim($0); next }
    END { if (in_roles) flush() }
  ' "$1"
}

installed_role_version() {
  info="$1/meta/.galaxy_install_info"
  [ -f "$info" ] || return 0
  version=$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$info" | head -n 1)
  if [ -z "$version" ]; then
    version=$(sed -n 's/^[[:space:]]*version[[:space:]]*[=:][[:space:]]*//p' "$info" | head -n 1 | tr -d '"'"'"'')
  fi
  printf '%s\n' "$version"
}

installed_role_commit() {
  marker="$1/.koreograf_commit"
  [ -f "$marker" ] || return 0
  head -n 1 "$marker" 2>/dev/null | tr -d '[:space:]'
}

role_is_git() {
  case "$1" in
    -*) return 1 ;;
  esac
  case "$2" in
    git) return 0 ;;
    "") ;;
    *) return 1 ;;
  esac
  case "$1" in
    git+*|http://*|https://*|ssh://*|git://*|file://*|*@*:*|*/*|*.git) return 0 ;;
  esac
  return 1
}

role_exact_sha() {
  case "$1" in
    ""|*[!0-9a-fA-F]*) return 1 ;;
  esac
  [ "${#1}" -ge 7 ] && [ "${#1}" -le 64 ]
}

role_remote_commit() {
  remote_src="$1"
  remote_ref="$2"
  case "$remote_src" in
    git+*) remote_src=${remote_src#git+} ;;
  esac
  case "$remote_src" in
    -*) return 1 ;;
  esac
  case "$remote_ref" in
    ""|"*") remote_ref="HEAD" ;;
    -*) return 1 ;;
  esac
  if role_exact_sha "$remote_ref"; then
    printf '%s\n' "$remote_ref" | tr 'A-F' 'a-f'
    return 0
  fi
  command -v git >/dev/null 2>&1 || return 1
  case "$remote_ref" in
    refs/*)
      remote_out=$(GIT_TERMINAL_PROMPT=0 git -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=30 ls-remote -- "$remote_src" "$remote_ref" "$remote_ref^{}" 2>/dev/null) || return 1
      ;;
    HEAD)
      remote_out=$(GIT_TERMINAL_PROMPT=0 git -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=30 ls-remote -- "$remote_src" HEAD 2>/dev/null) || return 1
      ;;
    *)
      remote_out=$(GIT_TERMINAL_PROMPT=0 git -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=30 ls-remote -- "$remote_src" "refs/heads/$remote_ref" "refs/tags/$remote_ref" "refs/tags/$remote_ref^{}" 2>/dev/null) || return 1
      ;;
  esac
  [ -n "$remote_out" ] || return 1
  printf '%s\n' "$remote_out" | awk -v ref="$remote_ref" '
    $2 ~ /\^\{\}$/ { peeled = $1 }
    $2 == "refs/heads/" ref { branch = $1 }
    $2 == ref { exact = $1 }
    first == "" { first = $1 }
    END {
      if (peeled != "") print peeled
      else if (branch != "") print branch
      else if (exact != "") print exact
      else if (first != "") print first
    }
  '
}

write_role_markers() {
  commits_file="$KOREOGRAF_WORK/role-commits"
  [ -f "$commits_file" ] || return 0
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    name=$(printf '%s\n' "$line" | cut -f1)
    commit=$(printf '%s\n' "$line" | cut -f2)
    dir="$active_roles/$name"
    [ -d "$dir" ] || continue
    [ -n "$commit" ] || continue
    printf '%s\n' "$commit" > "$dir/.koreograf_commit" 2>/dev/null || true
  done < "$commits_file"
}

roles_need_force() {
  requested=$(role_requirements "$1")
  [ -n "$requested" ] || return 1
  commits_file="$KOREOGRAF_WORK/role-commits"
  : > "$commits_file"
  force=0
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    name=$(printf '%s\n' "$line" | cut -f1)
    wanted=$(printf '%s\n' "$line" | cut -f2)
    src=$(printf '%s\n' "$line" | cut -f3)
    scm=$(printf '%s\n' "$line" | cut -f4)
    [ -n "$name" ] || continue
    dir="$active_roles/$name"
    if role_is_git "$src" "$scm"; then
      remote=$(role_remote_commit "$src" "$wanted") || remote=""
      if [ -n "$remote" ]; then
        printf '%s\t%s\n' "$name" "$remote" >> "$commits_file"
      else
        role_remote_failed=1
        log "Role install failed. The existing cache is used anyway."
      fi
      [ -d "$dir" ] || continue
      installed=$(installed_role_version "$dir")
      if [ -n "$wanted" ] && [ "$wanted" != "*" ] && [ -n "$installed" ] && [ "$wanted" != "$installed" ]; then
        log "Role $name is at $installed in the cache, requirements ask for $wanted."
        force=1
        continue
      fi
      if [ -n "$remote" ]; then
        marker=$(installed_role_commit "$dir")
        if [ -z "$marker" ]; then
          log "Role $name has no commit marker in the cache."
          force=1
        elif [ "$marker" != "$remote" ]; then
          log "Role $name is at $marker in the cache, the remote is at $remote."
          force=1
        fi
      fi
    else
      [ -d "$dir" ] || continue
      if [ -z "$wanted" ] || [ "$wanted" = "*" ]; then
        log "Role $name is unpinned in the cache."
        force=1
        continue
      fi
      installed=$(installed_role_version "$dir")
      [ -n "$installed" ] || continue
      if [ "$wanted" != "$installed" ]; then
        log "Role $name is at $installed in the cache, requirements ask for $wanted."
        force=1
      fi
    fi
  done <<EOF
$requested
EOF
  [ "$force" -eq 1 ]
}

collections_need_upgrade() {
  awk '
    function trim(value) {
      sub(/^[^:]*:[[:space:]]*/, "", value)
      sub(/[[:space:]]+$/, "", value)
      gsub(/^["'"'"']|["'"'"']$/, "", value)
      return value
    }
    function decide() {
      if (!seen) return
      if (version == "" || version == "*" || version ~ /[<>=!~,]/) found = 1
      version = ""
      seen = 0
    }
    /^[[:space:]]*#/ { next }
    /^[^[:space:]]/ {
      if (in_collections) decide()
      in_collections = ($0 ~ /^collections:[[:space:]]*(#.*)?$/)
      next
    }
    !in_collections { next }
    /^[[:space:]]*-[[:space:]]*/ {
      decide()
      seen = 1
      line = $0
      sub(/^[[:space:]]*-[[:space:]]*/, "", line)
      sub(/[[:space:]]+$/, "", line)
      gsub(/^["'"'"']|["'"'"']$/, "", line)
      if (line ~ /^version:/) {
        version = trim(line)
      } else if (line ~ /^(name|source|src):/) {
        next
      } else if (line ~ /^[^:]+:/) {
        version = line
        sub(/^[^:]+:[[:space:]]*/, "", version)
      }
      next
    }
    /^[[:space:]]*version:/ { version = trim($0); next }
    END { if (in_collections) decide(); exit found ? 0 : 1 }
  ' "$1"
}

cache_lock() {
  lock_file="$KOREOGRAF_COLLECTIONS/.galaxy.lock"
  galaxy_locked=0
  command -v flock >/dev/null 2>&1 || return 0
  if ! : >>"$lock_file" 2>/dev/null; then
    log "Galaxy cache lock file cannot be opened. The install continues without it."
    return 0
  fi
  exec 9>>"$lock_file"
  if flock 9; then
    galaxy_locked=1
  else
    log "Galaxy cache lock failed. The install continues without it."
  fi
}

cache_unlock() {
  if [ "$galaxy_locked" -eq 1 ]; then
    flock -u 9
    galaxy_locked=0
  fi
}

requirements_key() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{ print $1 }'
  else
    cksum "$1" | awk '{ print $1 "-" $2 }'
  fi
}

set_lock() {
  command -v flock >/dev/null 2>&1 || return 0
  lock_dir="$KOREOGRAF_COLLECTIONS/.locks"
  mkdir -p "$lock_dir"
  lock_file="$lock_dir/$1.lock"
  if ! : >>"$lock_file" 2>/dev/null; then
    log "Galaxy cache set lock file cannot be opened. The install continues without it."
    return 0
  fi
  exec 8>>"$lock_file"
  if ! flock -s 8; then
    log "Galaxy cache set lock failed. The install continues without it."
  fi
}

prune_sets() {
  current="$1"
  max="${KOREOGRAF_CACHE_MAX_SETS:-8}"
  case "$max" in
    ''|*[!0-9]*) max=8 ;;
  esac
  [ "$max" -ge 1 ] 2>/dev/null || max=8
  sets_dir="$KOREOGRAF_COLLECTIONS/sets"
  [ -d "$sets_dir" ] || return 0
  list="$KOREOGRAF_WORK/cache-sets"
  ls -1dt "$sets_dir"/* 2>/dev/null > "$list" || true
  count=$(grep -c . "$list" 2>/dev/null || true)
  [ -n "$count" ] || count=0
  while [ "$count" -gt "$max" ]; do
    candidate=$(tail -n 1 "$list")
    [ -n "$candidate" ] || break
    sed '$d' "$list" > "$list.next" && mv "$list.next" "$list"
    count=$((count - 1))
    [ -d "$candidate" ] || continue
    old=$(basename "$candidate")
    [ "$old" = "$current" ] && continue
    lock_file="$KOREOGRAF_COLLECTIONS/.locks/$old.lock"
    if command -v flock >/dev/null 2>&1 && [ -e "$lock_file" ]; then
      if ! flock -n "$lock_file" rm -rf "$candidate" "$KOREOGRAF_ROLES/sets/$old" 2>/dev/null; then
        continue
      fi
    else
      rm -rf "$candidate" "$KOREOGRAF_ROLES/sets/$old"
    fi
    log "Removed old cache set $old."
  done
  rm -f "$list" "$list.next"
}

# The effective callback plugin path from ansible.cfg, plus the environment and
# the default user path when ansible-config cannot answer. A project that
# configures its own callbacks keeps them.
callback_paths() {
  configured=""
  if command -v ansible-config >/dev/null 2>&1; then
    configured=$(ansible-config dump 2>/dev/null \
      | sed -n 's/^DEFAULT_CALLBACK_PLUGIN_PATH([^)]*) = \[\(.*\)\]$/\1/p' \
      | head -n 1 \
      | sed -e "s/'//g" -e 's/"//g' -e 's/, /:/g')
  fi
  if [ -z "$configured" ]; then
    configured="${ANSIBLE_CALLBACK_PLUGINS:-}"
  fi
  if [ -z "$configured" ]; then
    if [ -n "${HOME:-}" ]; then
      configured="$KOREOGRAF_PROJECT/callback_plugins:$KOREOGRAF_PROJECT/plugins/callback:$HOME/.ansible/plugins/callback:/usr/share/ansible/plugins/callback"
    else
      configured="$KOREOGRAF_PROJECT/callback_plugins:$KOREOGRAF_PROJECT/plugins/callback:/usr/share/ansible/plugins/callback"
    fi
  fi
  printf '%s\n' "$configured"
}

collections_path() {
  configured=""
  if command -v ansible-config >/dev/null 2>&1; then
    dumped=$(ansible-config dump 2>/dev/null) || dumped=""
    configured=$(printf '%s\n' "$dumped" \
      | sed -n 's/^COLLECTIONS_PATHS([^)]*) = \[\(.*\)\]$/\1/p' \
      | head -n 1 \
      | sed -e "s/'//g" -e 's/"//g' -e 's/, /:/g')
  fi
  if [ -z "$configured" ]; then
    configured="/usr/share/ansible/collections"
    if [ -n "${HOME:-}" ]; then
      configured="$HOME/.ansible/collections:$configured"
    fi
  fi
  result="$active_collections"
  if [ "$active_collections" != "$KOREOGRAF_COLLECTIONS" ]; then
    result="$result:$KOREOGRAF_COLLECTIONS"
  fi
  rest="$configured"
  while [ -n "$rest" ]; do
    case "$rest" in
      *:*) entry=${rest%%:*}; rest=${rest#*:} ;;
      *) entry=$rest; rest="" ;;
    esac
    [ -n "$entry" ] || continue
    case ":$result:" in
      *":$entry:"*) ;;
      *) result="$result:$entry" ;;
    esac
  done
  printf '%s\n' "$result"
}

run_ansible() {
  cd "$KOREOGRAF_PROJECT" || exit 1
  req=""
  if [ -f requirements.yml ]; then
    req="requirements.yml"
  elif [ -f collections/requirements.yml ]; then
    req="collections/requirements.yml"
  fi
  active_collections="$KOREOGRAF_COLLECTIONS"
  active_roles="$KOREOGRAF_ROLES"
  set_key=""
  if [ -n "$req" ]; then
    set_key=$(requirements_key "$req")
    active_collections="$KOREOGRAF_COLLECTIONS/sets/$set_key"
    active_roles="$KOREOGRAF_ROLES/sets/$set_key"
    set_lock "$set_key"
    mkdir -p "$active_collections" "$active_roles"
    log "Galaxy cache set: $set_key"
  fi
  log "Collection cache before the run:"
  before=$(list_cols || true)
  if [ -z "$before" ]; then
    log "  (empty)"
  else
    printf '%s\n' "$before" | while IFS= read -r line; do
      log "  $line"
    done
  fi
  cache_lock
  if [ -n "$req" ]; then
    if collections_need_upgrade "$req"; then
      set -- collection install -r "$req" -p "$active_collections" --upgrade
    else
      set -- collection install -r "$req" -p "$active_collections"
    fi
    log "ansible-galaxy $*"
    if ! ansible-galaxy "$@"; then
      log "Galaxy install failed. The existing cache is used anyway."
    fi
    if grep -q '^roles:' "$req"; then
      role_remote_failed=0
      if roles_need_force "$req"; then
        set -- role install -r "$req" -p "$active_roles" --force
      else
        set -- role install -r "$req" -p "$active_roles"
      fi
      log "ansible-galaxy $*"
      if ! ansible-galaxy "$@"; then
        if [ "$role_remote_failed" -eq 0 ]; then
          log "Role install failed. The existing cache is used anyway."
        fi
      else
        write_role_markers
      fi
    fi
    touch "$active_collections" "$active_roles" 2>/dev/null || true
    prune_sets "$set_key"
  else
    log "No requirements.yml, Galaxy step skipped."
  fi
  cache_unlock
  clear_git_auth
  log "Collection cache after the run:"
  after=$(list_cols || true)
  if [ -z "$after" ]; then
    log "  (empty)"
  else
    printf '%s\n' "$after" | while IFS= read -r line; do
      log "  $line"
    done
  fi
  collection_base=$(collections_path)
  export ANSIBLE_COLLECTIONS_PATH="$collection_base"
  roles_path="$KOREOGRAF_PROJECT/roles:$active_roles"
  if [ "$active_roles" != "$KOREOGRAF_ROLES" ]; then
    roles_path="$roles_path:$KOREOGRAF_ROLES"
  fi
  export ANSIBLE_ROLES_PATH="$roles_path"
  export ANSIBLE_HOST_KEY_CHECKING=False
  export ANSIBLE_FORCE_COLOR=0
  export ANSIBLE_RETRY_FILES_ENABLED=0
  if [ -n "${KOREOGRAF_FACT_CACHE:-}" ]; then
    export ANSIBLE_CACHE_PLUGIN=jsonfile
    export ANSIBLE_CACHE_PLUGIN_CONNECTION="$KOREOGRAF_FACT_CACHE"
    export ANSIBLE_CACHE_PLUGIN_TIMEOUT=86400
    export ANSIBLE_GATHERING=smart
  fi
  # Structured events stay next to the unchanged stdout log. The callback is a
  # notification plugin, so the default stdout callback keeps its output. Keep
  # the project's ansible.cfg callback path and callbacks_enabled value.
  callback_base=$(callback_paths)
  export ANSIBLE_CALLBACK_PLUGINS="$KOREOGRAF_WORK/callback_plugins:$callback_base"
  export ANSIBLE_KOREOGRAF_EVENTS="$KOREOGRAF_WORK/ansible-events.jsonl"
  export ANSIBLE_LOCAL_TEMP="$KOREOGRAF_WORK/tmp"
  export ANSIBLE_SSH_CONTROL_PATH_DIR="$KOREOGRAF_WORK/tmp/cp"
  if [ -n "${KOREOGRAF_PRIVATE_KEY:-}" ]; then
    export ANSIBLE_PRIVATE_KEY_FILE="$KOREOGRAF_PRIVATE_KEY"
  fi
  if [ -n "${KOREOGRAF_REMOTE_USER:-}" ]; then
    export ANSIBLE_REMOTE_USER="$KOREOGRAF_REMOTE_USER"
  fi
  if [ -n "${KOREOGRAF_CONNECTION_PASSWORD_FILE:-}" ]; then
    export ANSIBLE_CONNECTION_PASSWORD_FILE="$KOREOGRAF_CONNECTION_PASSWORD_FILE"
  fi
  if [ -n "${KOREOGRAF_BECOME_PASSWORD_FILE:-}" ]; then
    export ANSIBLE_BECOME_PASSWORD_FILE="$KOREOGRAF_BECOME_PASSWORD_FILE"
  fi
  if [ -n "${KOREOGRAF_BECOME_METHOD:-}" ]; then
    export ANSIBLE_BECOME=1
    export ANSIBLE_BECOME_METHOD="$KOREOGRAF_BECOME_METHOD"
  fi
  if [ -n "${KOREOGRAF_BECOME_USER:-}" ]; then
    export ANSIBLE_BECOME_USER="$KOREOGRAF_BECOME_USER"
  fi
  if [ -n "${KOREOGRAF_KEY_PASSPHRASE_FILE:-}" ] || [ -n "${KOREOGRAF_CONNECTION_PASSWORD_FILE:-}" ]; then
    cat > "$KOREOGRAF_WORK/askpass" <<'EOF'
#!/bin/sh
case "$1" in
  *assphrase*)
    if [ -n "${KOREOGRAF_KEY_PASSPHRASE_FILE:-}" ]; then
      cat "$KOREOGRAF_KEY_PASSPHRASE_FILE"
    fi
    ;;
  *)
    if [ -n "${KOREOGRAF_CONNECTION_PASSWORD_FILE:-}" ]; then
      cat "$KOREOGRAF_CONNECTION_PASSWORD_FILE"
    fi
    ;;
esac
EOF
    chmod 700 "$KOREOGRAF_WORK/askpass"
    export SSH_ASKPASS="$KOREOGRAF_WORK/askpass"
    export SSH_ASKPASS_REQUIRE=force
    if [ -z "${DISPLAY:-}" ]; then
      export DISPLAY=none
    fi
  fi
  set -- ansible-playbook -i "$KOREOGRAF_INVENTORY" "$KOREOGRAF_ENTRYPOINT" --extra-vars "@$KOREOGRAF_EXTRA"
  if [ "${KOREOGRAF_CHECK:-}" = "1" ]; then
    set -- "$@" --check
  fi
  if [ "${KOREOGRAF_DIFF:-}" = "1" ]; then
    set -- "$@" --diff
  fi
  if [ -n "${KOREOGRAF_TAGS:-}" ]; then
    set -- "$@" --tags "$KOREOGRAF_TAGS"
  fi
  if [ -n "${KOREOGRAF_SKIP_TAGS:-}" ]; then
    set -- "$@" --skip-tags "$KOREOGRAF_SKIP_TAGS"
  fi
  if [ -n "${KOREOGRAF_LIMIT:-}" ]; then
    set -- "$@" --limit "$KOREOGRAF_LIMIT"
  fi
  if [ -n "${KOREOGRAF_FORKS:-}" ]; then
    set -- "$@" --forks "$KOREOGRAF_FORKS"
  fi
  case "${KOREOGRAF_VERBOSITY:-0}" in
    1) set -- "$@" -v ;;
    2) set -- "$@" -vv ;;
    3) set -- "$@" -vvv ;;
    4) set -- "$@" -vvvv ;;
  esac
  if [ -n "${KOREOGRAF_VAULT_LIST:-}" ]; then
    # A pipe keeps an empty vault id. A tab is IFS whitespace, so `read` would
    # drop that leading field and skip the password file.
    while IFS='|' read -r vid vpath; do
      [ -n "$vpath" ] || continue
      if [ -n "$vid" ]; then
        set -- "$@" --vault-id "${vid}@${vpath}"
      else
        set -- "$@" --vault-password-file "$vpath"
      fi
    done < "$KOREOGRAF_VAULT_LIST"
  elif [ -n "${KOREOGRAF_VAULT_FILE:-}" ]; then
    if [ -n "${KOREOGRAF_VAULT_ID:-}" ]; then
      set -- "$@" --vault-id "${KOREOGRAF_VAULT_ID}@${KOREOGRAF_VAULT_FILE}"
    else
      set -- "$@" --vault-password-file "$KOREOGRAF_VAULT_FILE"
    fi
  fi
  if [ -n "${KOREOGRAF_AUTH_EXTRA:-}" ]; then
    set -- "$@" --extra-vars "@$KOREOGRAF_AUTH_EXTRA"
  fi
  log "Starting: $*"
  exec "$@"
}

# Root module only. A backend in a nested module is not the root backend,
# and a commented line is not a block. `cloud` and `backend` cannot both be set.
config_text() {
  dir=$1
  for file in "$dir"/*.tf "$dir"/*.tf.json; do
    [ -f "$file" ] || continue
    sed -e 's|/\*[^*]*\*/||g' -e 's/[[:space:]]*#.*$//' -e 's/[[:space:]]*\/\/.*$//' "$file"
  done
}

backend_lines() {
  config_text "$1" | grep -E 'backend[[:space:]]+"[A-Za-z0-9_-]+"' || true
}

has_backend_block() {
  lines=$(backend_lines "$1")
  [ -n "$lines" ]
}

has_remote_backend() {
  lines=$(backend_lines "$1")
  printf '%s\n' "$lines" | grep -E -v 'backend[[:space:]]+"local"' | grep -E -q 'backend[[:space:]]+"'
}

has_cloud_block() {
  config_text "$1" | grep -E -q 'cloud[[:space:]]*\{'
}

run_tofu() {
  export TF_PLUGIN_CACHE_DIR="$KOREOGRAF_TOFU"
  export TF_DATA_DIR="$KOREOGRAF_WORK/tfdata"
  export TF_IN_AUTOMATION=1
  mkdir -p "$TF_DATA_DIR"
  src="$KOREOGRAF_PROJECT/$KOREOGRAF_ENTRYPOINT"
  stage="$KOREOGRAF_WORK/tfsrc"
  rm -rf "$stage"
  mkdir -p "$stage"
  cp -a "$src"/. "$stage"/
  cd "$stage" || exit 1

  # The local backend writes terraform.tfstate in the module directory.
  # That directory is the job work dir, so the file used to die with the job.
  # A module with no backend gets a local backend whose path lives in the
  # team cache. TF_DATA_DIR stays in the job directory. The plugin cache is
  # unchanged.
  state_dir="$KOREOGRAF_WORK/tfdata"
  state_kept=0
  if [ -n "${KOREOGRAF_TOFU_STATE:-}" ]; then
    case "$KOREOGRAF_TOFU_STATE" in
      *..*)
        log "OpenTofu state path was rejected. This run keeps state in the job directory."
        ;;
      *)
        state_dir="$KOREOGRAF_TOFU_STATE"
        state_kept=1
        ;;
    esac
  else
    log "OpenTofu state directory is missing. This run keeps state in the job directory."
  fi
  mkdir -p "$state_dir"
  if [ "$state_kept" -eq 1 ]; then
    chmod 700 "$state_dir" 2>/dev/null || true
  fi
  state_file="$state_dir/terraform.tfstate"
  injected=0
  if has_cloud_block "$stage" || has_remote_backend "$stage"; then
    log "OpenTofu uses the backend in the module. This controller does not keep a copy of that state."
  elif has_backend_block "$stage"; then
    if [ "$KOREOGRAF_ACTION" = "apply" ]; then
      log "Warning: backend \"local\" stores state on a path from the module. A relative path is removed with the job directory. Use an absolute path or a remote backend."
    fi
  elif [ "$state_kept" -eq 1 ]; then
    cat > "$stage/koreograf-local-backend.tf" <<EOF
terraform {
  backend "local" {
    path = "$state_file"
  }
}
EOF
    injected=1
    log "OpenTofu state: $state_file"
    if [ "$KOREOGRAF_ACTION" = "apply" ]; then
      log "Warning: this module has no remote backend. State for this team and template stays on this controller. A remote backend is the setup to use when that state must outlive this data directory."
    fi
  fi

  log "OpenTofu plugin cache: $TF_PLUGIN_CACHE_DIR"
  before=$(find "$TF_PLUGIN_CACHE_DIR" -type f 2>/dev/null | wc -l | tr -d ' ')
  log "Plugin files in the cache before: $before"
  tofu init -input=false -no-color
  init_code=$?
  after=$(find "$TF_PLUGIN_CACHE_DIR" -type f 2>/dev/null | wc -l | tr -d ' ')
  log "Plugin files in the cache after: $after"
  if [ "$init_code" -ne 0 ]; then
    exit "$init_code"
  fi
  if [ "$KOREOGRAF_ACTION" = "apply" ]; then
    log "tofu apply"
    tofu apply -input=false -auto-approve -no-color -json
    code=$?
  else
    log "tofu plan"
    tofu plan -input=false -no-color -json
    code=$?
  fi
  if [ "$injected" -eq 1 ] && [ -f "$state_file" ]; then
    chmod 600 "$state_file" 2>/dev/null || true
    if [ -f "$state_dir/terraform.tfstate.backup" ]; then
      chmod 600 "$state_dir/terraform.tfstate.backup" 2>/dev/null || true
    fi
  fi
  exit "$code"
}

run_shell() {
  cd "$KOREOGRAF_PROJECT" || exit 1
  log "Shell script: $KOREOGRAF_ENTRYPOINT"
  log "Cache directory: $KOREOGRAF_COLLECTIONS"
  exec sh "$KOREOGRAF_ENTRYPOINT"
}

case "$KOREOGRAF_TOOL" in
  ansible) run_ansible ;;
  opentofu) run_tofu ;;
  shell) run_shell ;;
  *)
    log "Unknown tool: $KOREOGRAF_TOOL"
    exit 2
    ;;
esac
