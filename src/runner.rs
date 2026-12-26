use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::Command;

use crate::ansible_events;
use crate::cacheinfo::dir_size;
use crate::config::{LocalJobs, RunnerMode};
use crate::db::{self, Environment, Project, Template};
use crate::features::jobs::output::OutputQueue;
use crate::features::operations::{job_labels, log_cache, Effective, JobMeta, ProxySettings};
use crate::tofu_events;
use crate::Shared;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RunnerError {
    #[error("{0}")]
    Spec(String),
    #[error("{0}")]
    Project(String),
    #[error("{0}")]
    Credentials(String),
    #[error("{0}")]
    Runtime(String),
    #[error("{0}")]
    Filesystem(String),
    #[error("the job was canceled")]
    Cancelled,
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Internal(String),
}

impl RunnerError {
    fn spec(message: impl Into<String>) -> Self {
        Self::Spec(message.into())
    }

    fn project(message: impl Into<String>) -> Self {
        Self::Project(message.into())
    }

    fn credentials(message: impl Into<String>) -> Self {
        Self::Credentials(message.into())
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self::Runtime(message.into())
    }

    fn filesystem(message: impl Into<String>) -> Self {
        Self::Filesystem(message.into())
    }

    fn timeout(message: impl Into<String>) -> Self {
        Self::Timeout(message.into())
    }

    fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }
}

const WRAPPER: &str = include_str!("wrapper.sh");
const MAX_FILES: u32 = 4_000;
const MAX_BYTES: u64 = 200 * 1024 * 1024;
const MAX_TREE_DEPTH: usize = 128;
const MAX_TREE_ENTRIES: usize = 20_000;
const DEFAULT_INVENTORY: &str = "[all]\nlocalhost ansible_connection=local\n";
/// Docker or Podman inspect can stall when the daemon does not answer.
/// The timeout does not abort the blocking thread.
const STOP_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// Bytes of pull stderr kept for the failure line. The tail holds the reason.
const PULL_STDERR_TAIL: usize = 8 * 1024;
/// Read errors tolerated before the pipe is closed. One error is not EOF.
const PULL_STDERR_READ_ERRORS: u32 = 8;

#[derive(Clone, Debug)]
pub struct RunningProc {
    pub pid: u32,
    pub container: Option<String>,
    pub bin: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ContainerSpec {
    pub image: String,
    pub name: String,
    /// Daemon path, guest path, and whether the mount is read-only.
    pub mounts: Vec<(String, String, bool)>,
    /// Client path. Docker and Podman read `--env-file` in this process.
    pub env_file: String,
    /// Numeric `uid:gid` of the job directory. The image user is not used.
    pub user: String,
    /// Docker or Podman `--network` value. Empty uses the daemon default.
    pub network: String,
    pub command: Vec<String>,
}

/// A CLI tool Koreograf can launch. Register it here and add a branch in `wrapper.sh`.
#[derive(Clone, Copy, Debug)]
pub struct Tool {
    pub id: &'static str,
    pub summary: &'static str,
}

const TOOLS: &[Tool] = &[
    Tool {
        id: "ansible",
        summary: "ansible_playbook_collections_and_roles_stay_in_the",
    },
    Tool {
        id: "opentofu",
        summary: "opentofu_init_then_plan_or_apply_providers_stay",
    },
    Tool {
        id: "shell",
        summary: "shell_script_from_the_project_or_as_an",
    },
];

pub fn tools() -> &'static [Tool] {
    TOOLS
}

pub fn known_tool(tool: &str) -> bool {
    TOOLS.iter().any(|item| item.id == tool)
}

pub fn environment_fits_tool(tool: &str, environment_tool: &str) -> bool {
    environment_tool == "any" || environment_tool == tool
}

/// True when the controller can run this tool without a container.
pub fn controller_can_run(mode: RunnerMode, container_image: bool, local_tool: bool) -> bool {
    !container_image && (mode == RunnerMode::Local || (mode == RunnerMode::Auto && local_tool))
}

/// The environment a job uses: its own choice, otherwise the tool default,
/// unless the template explicitly runs on the controller.
pub fn resolved_environment_id(
    template: &Template,
    default_id: &str,
    controller_can_run: bool,
) -> Option<String> {
    if let Some(id) = template
        .environment_id
        .as_deref()
        .filter(|id| !id.is_empty())
    {
        return Some(id.to_string());
    }
    if template.no_environment && controller_can_run {
        return None;
    }
    if default_id.is_empty() {
        return None;
    }
    Some(default_id.to_string())
}

pub fn tool_label(tool: &str) -> &'static str {
    match tool {
        "ansible" => "Ansible",
        "opentofu" => "OpenTofu",
        _ => "Shell",
    }
}

pub fn missing_default_environment(tool: &str) -> String {
    format!(
        "No default execution environment is set for {}. Set one under Settings → Jobs.",
        tool_label(tool)
    )
}

pub fn local_tool_available(state: &Shared, tool: &str) -> bool {
    if state.cfg.container_image {
        return false;
    }
    state
        .preflight_report()
        .map(|report| report.tool_ready(tool))
        .unwrap_or(true)
}

pub fn check_ansible_spec(spec: &Value) -> Result<(), RunnerError> {
    if !spec.is_object() {
        return Err(RunnerError::spec("spec_must_be_an_object"));
    }
    match spec.get("job_type") {
        None | Some(Value::Null) => {}
        Some(Value::String(job_type)) if job_type == "run" || job_type == "check" => {}
        _ => return Err(RunnerError::spec("type_is_run_or_check")),
    }
    check_tag_list(spec, "tags", "tags")?;
    check_tag_list(spec, "skip_tags", "skip_tags")?;
    if let Some(limit) = optional_text(spec, "limit")? {
        check_limit(&limit)?;
    }
    if let Some(diff) = spec.get("diff") {
        if !diff.is_boolean() {
            return Err(RunnerError::spec("diff_is_yes_or_no"));
        }
    }
    if let Some(verbosity) = optional_u64(spec, "verbosity")? {
        if verbosity > 4 {
            return Err(RunnerError::spec("verbosity_is_0_to_4"));
        }
    }
    if let Some(forks) = optional_u64(spec, "forks")? {
        if !(1..=50).contains(&forks) {
            return Err(RunnerError::spec("forks_is_a_number_from_1_to_50"));
        }
    }
    Ok(())
}

const TAG_FILTER_WARNING: &str =
    "Tag filter matched no tasks. Ansible exited 0, so this job stays successful.";

fn tag_filter_is_set(spec: &Value) -> bool {
    ["tags", "skip_tags"].into_iter().any(|key| {
        spec.get(key)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    })
}

pub fn ansible_env(spec: &Value) -> Result<Vec<(String, String)>, RunnerError> {
    check_ansible_spec(spec)?;
    let mut env = Vec::new();
    if spec.get("job_type").and_then(Value::as_str) == Some("check") {
        env.push(("KOREOGRAF_CHECK".into(), "1".into()));
    }
    if spec.get("diff").and_then(Value::as_bool) == Some(true) {
        env.push(("KOREOGRAF_DIFF".into(), "1".into()));
    }
    for (key, var) in [
        ("tags", "KOREOGRAF_TAGS"),
        ("skip_tags", "KOREOGRAF_SKIP_TAGS"),
        ("limit", "KOREOGRAF_LIMIT"),
    ] {
        if let Some(text) = spec.get(key).and_then(Value::as_str) {
            let text = text.trim();
            if !text.is_empty() {
                env.push((var.into(), text.to_string()));
            }
        }
    }
    if let Some(verbosity) = spec.get("verbosity").and_then(Value::as_u64) {
        if verbosity > 0 {
            env.push(("KOREOGRAF_VERBOSITY".into(), verbosity.to_string()));
        }
    }
    if let Some(forks) = spec.get("forks").and_then(Value::as_u64) {
        env.push(("KOREOGRAF_FORKS".into(), forks.to_string()));
    }
    Ok(env)
}

fn optional_text(spec: &Value, key: &str) -> Result<Option<String>, RunnerError> {
    match spec.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(RunnerError::spec(crate::error::message(
            "field.text",
            &[("field", key)],
        ))),
    }
}

fn optional_u64(spec: &Value, key: &str) -> Result<Option<u64>, RunnerError> {
    match spec.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number.as_u64().map(Some).ok_or_else(|| {
            RunnerError::spec(crate::error::message("field.integer", &[("field", key)]))
        }),
        Some(_) => Err(RunnerError::spec(crate::error::message(
            "field.integer",
            &[("field", key)],
        ))),
    }
}

fn check_tag_list(spec: &Value, key: &str, label: &str) -> Result<(), RunnerError> {
    let Some(text) = optional_text(spec, key)? else {
        return Ok(());
    };
    if text.is_empty() {
        return Ok(());
    }
    if text.len() > 300 {
        return Err(RunnerError::spec(crate::error::message(
            "field.too_long",
            &[("field", label)],
        )));
    }
    for part in text.split(',') {
        let part = part.trim();
        let token = !part.is_empty()
            && part.len() <= 80
            && !part.starts_with('-')
            && part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':' | '-'));
        if !token {
            return Err(RunnerError::spec(crate::error::message(
                "field.part_invalid",
                &[("field", label), ("part", part)],
            )));
        }
    }
    Ok(())
}

fn check_limit(text: &str) -> Result<(), RunnerError> {
    if text.is_empty() {
        return Ok(());
    }
    let allowed = text.chars().all(|ch| {
        ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '_' | '.' | ':' | '-' | '*' | ',' | '!' | '&' | '[' | ']' | '@' | ' '
            )
    });
    if text.len() > 4_000 || text.starts_with('-') || !allowed {
        return Err(RunnerError::spec("limit_contains_an_invalid_character"));
    }
    Ok(())
}

/// Hosts Ansible reported as failed or unreachable.
/// A play recap replaces earlier `fatal:` lines. Without a recap, those lines stay.
pub fn observe_host_line(stored: &str, line: &str) -> Option<String> {
    let mut record = host_record(stored);
    if !apply_host_line(&mut record, line) {
        return None;
    }
    Some(
        serde_json::json!({
            "hosts": record.hosts,
            "recap": record.recap,
        })
        .to_string(),
    )
}

pub fn failed_host_names(stored: &str) -> Vec<String> {
    host_record(stored).hosts
}

pub fn limit_from_hosts(hosts: &[String]) -> Result<String, RunnerError> {
    if hosts.is_empty() {
        return Err(RunnerError::spec("no_failed_hosts_are_stored_for_this_job"));
    }
    for host in hosts {
        let token = !host.is_empty()
            && host.len() <= 253
            && !host.starts_with('-')
            && host
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | ':'));
        if !token {
            return Err(RunnerError::spec(crate::error::message(
                "limit.host_invalid",
                &[("host", host)],
            )));
        }
    }
    let limit = hosts.join(",");
    check_limit(&limit)?;
    Ok(limit)
}

pub fn parameters_with_limit(parameters: &str, limit: &str) -> Result<String, RunnerError> {
    check_limit(limit)?;
    let mut params = db::json_object(parameters);
    {
        let Some(root) = params.as_object_mut() else {
            return Err(RunnerError::spec("parameters_are_invalid"));
        };
        let spec = root
            .entry("spec")
            .or_insert_with(|| Value::Object(Default::default()));
        if !spec.is_object() {
            *spec = Value::Object(Default::default());
        }
        let Some(spec) = spec.as_object_mut() else {
            return Err(RunnerError::spec("parameters_are_invalid"));
        };
        spec.insert("limit".into(), Value::String(limit.to_string()));
    }
    check_ansible_spec(params.get("spec").unwrap_or(&Value::Null))?;
    Ok(params.to_string())
}

struct HostRecord {
    hosts: Vec<String>,
    recap: bool,
}

fn host_record(stored: &str) -> HostRecord {
    let value: Value = serde_json::from_str(stored).unwrap_or(Value::Null);
    match value {
        Value::Array(items) => HostRecord {
            hosts: host_strings(&items),
            recap: false,
        },
        Value::Object(map) => {
            let hosts = map
                .get("hosts")
                .and_then(Value::as_array)
                .map(|items| host_strings(items))
                .unwrap_or_default();
            HostRecord {
                hosts,
                recap: map.get("recap").and_then(Value::as_bool).unwrap_or(false),
            }
        }
        _ => HostRecord {
            hosts: Vec::new(),
            recap: false,
        },
    }
}

fn host_strings(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(str::to_string)
        .collect()
}

fn apply_host_line(record: &mut HostRecord, line: &str) -> bool {
    let line = line.trim();
    if let Some((host, failed, unreachable)) = recap_host(line) {
        let mut changed = false;
        if !record.recap {
            record.recap = true;
            record.hosts.clear();
            changed = true;
        }
        return set_host(record, &host, failed > 0 || unreachable > 0) || changed;
    }
    if record.recap {
        return false;
    }
    fatal_host(line).is_some_and(|host| set_host(record, &host, true))
}

fn set_host(record: &mut HostRecord, host: &str, failed: bool) -> bool {
    let present = record.hosts.iter().any(|item| item == host);
    if failed && !present {
        record.hosts.push(host.to_string());
        true
    } else if !failed && present {
        record.hosts.retain(|item| item != host);
        true
    } else {
        false
    }
}

fn recap_host(line: &str) -> Option<(String, u64, u64)> {
    let marker = line.find(" : ok=").or_else(|| line.find(": ok="))?;
    let host = line[..marker].trim();
    if host.is_empty() || host.contains(' ') {
        return None;
    }
    let failed = recap_count(line, "failed")?;
    let unreachable = recap_count(line, "unreachable").unwrap_or(0);
    Some((host.to_string(), failed, unreachable))
}

fn recap_count(line: &str, key: &str) -> Option<u64> {
    let token = format!("{key}=");
    let start = line.find(&token)? + token.len();
    let digits: String = line[start..]
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn fatal_host(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("fatal: [")?;
    let (host, tail) = rest.split_once(']')?;
    if !(tail.contains("FAILED!") || tail.contains("UNREACHABLE!")) {
        return None;
    }
    let host = host.trim();
    if host.is_empty() || host.contains(['\n', '\r']) {
        return None;
    }
    Some(host.to_string())
}

pub fn check_relative(path: &str) -> Result<(), RunnerError> {
    if path.is_empty() {
        return Ok(());
    }
    if path.starts_with('/')
        || path.contains('\\')
        || path.split('/').any(|part| part == ".." || part.is_empty())
    {
        return Err(RunnerError::spec(
            "the_entry_path_must_be_relative_and_must",
        ));
    }
    Ok(())
}

pub fn merge_vars(base: &Value, overlay: &Value) -> Value {
    match (base, overlay) {
        (Value::Object(left), Value::Object(right)) => {
            let mut out = left.clone();
            for (key, value) in right {
                out.insert(key.clone(), value.clone());
            }
            Value::Object(out)
        }
        (_, right) if !right.is_null() => right.clone(),
        (left, _) => left.clone(),
    }
}

pub fn container_argv(spec: &ContainerSpec) -> Vec<String> {
    let mut args = vec![
        "run".into(),
        "--rm".into(),
        "--name".into(),
        spec.name.clone(),
        "--label".into(),
        "koreograf=1".into(),
    ];
    // `--mount type=bind` fails when the source is missing.
    // `-v` would create that directory on the daemon's host.
    for (host, guest, readonly) in &spec.mounts {
        let mut mount = format!("type=bind,source={host},target={guest}");
        if *readonly {
            mount.push_str(",readonly");
        }
        args.push("--mount".into());
        args.push(mount);
    }
    args.push("--env-file".into());
    args.push(spec.env_file.clone());
    // The image user (awx-ee is uid 1000) cannot write a root-owned work directory.
    // A root process still gets no capabilities and cannot gain new ones.
    args.push("--user".into());
    args.push(spec.user.clone());
    args.push("--security-opt".into());
    args.push("no-new-privileges".into());
    args.push("--cap-drop".into());
    args.push("ALL".into());
    if !spec.network.is_empty() {
        args.push("--network".into());
        args.push(spec.network.clone());
    }
    args.push("-w".into());
    args.push("/runner/project".into());
    args.push("--entrypoint".into());
    args.push("sh".into());
    args.push(spec.image.clone());
    args.extend(spec.command.iter().cloned());
    args
}

/// Owner of the job directory. Secret files in that directory stay mode 0600
/// and stay owned by this user, so the container has to be the same user.
fn directory_user(path: &Path) -> Result<String, RunnerError> {
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(path).map_err(|err| {
            RunnerError::filesystem(format!(
                "The job directory could not be read ({err}). The job was not started."
            ))
        })?;
        Ok(format!("{}:{}", meta.uid(), meta.gid()))
    }
}

/// Rootless Podman and Docker map the host user to container uid 0.
/// Passing the host uid selects a subordinate id that cannot read the job files.
fn container_run_user(owner: &str, rootless: bool) -> String {
    if rootless {
        "0:0".into()
    } else {
        owner.to_string()
    }
}

enum PasswdPrep {
    Mounted,
    Skip,
    Unreadable(String),
}

/// Copy the image passwd and add the job uid when it is missing.
/// OpenSSH calls getpwuid before it connects, so a numeric uid that is not
/// listed fails with "No user exists for uid" even when the key is valid.
/// The image file is often not writable for that uid. The copy is mounted
/// read-only over `/etc/passwd` for this container only.
async fn prepare_container_passwd(
    bin: &str,
    image: &str,
    work: &Path,
    user: &str,
) -> Result<PasswdPrep, RunnerError> {
    let Some((uid, gid)) = split_user(user) else {
        return Ok(PasswdPrep::Skip);
    };
    if uid == "0" {
        return Ok(PasswdPrep::Skip);
    }
    let existing = match read_image_passwd(bin, image, &passwd_reader_name(work)).await {
        Ok(text) => text,
        Err(err) => return Ok(PasswdPrep::Unreadable(err.to_string())),
    };
    let Some(body) = passwd_with_uid(&existing, uid, gid, "/runner/work") else {
        return Ok(PasswdPrep::Skip);
    };
    write_private_passwd(&work.join("container.passwd"), &body)?;
    Ok(PasswdPrep::Mounted)
}

fn split_user(user: &str) -> Option<(&str, &str)> {
    let (uid, gid) = user.split_once(':')?;
    if uid.is_empty()
        || gid.is_empty()
        || !uid.bytes().all(|byte| byte.is_ascii_digit())
        || !gid.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some((uid, gid))
}

fn passwd_with_uid(existing: &str, uid: &str, gid: &str, home: &str) -> Option<String> {
    if uid.is_empty()
        || !uid.bytes().all(|byte| byte.is_ascii_digit())
        || !gid.bytes().all(|byte| byte.is_ascii_digit())
        || home.is_empty()
        || home.contains([':', '\n', '\r'])
    {
        return None;
    }
    for line in existing.split('\n') {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(':');
        let _name = fields.next();
        let _password = fields.next();
        if fields.next() == Some(uid) {
            return None;
        }
    }
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    // The name is the uid, same as wrapper.sh, so a second "koreograf"
    // account in the image does not hide this entry from getpwnam.
    out.push_str(&format!(
        "{uid}:x:{uid}:{gid}:container user:{home}:/bin/sh\n"
    ));
    Some(out)
}

fn passwd_reader_name(work: &Path) -> String {
    let raw = work
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("job");
    let safe: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(20)
        .collect();
    let safe = if safe.is_empty() {
        "job".to_string()
    } else {
        safe
    };
    format!("koreograf-passwd-{safe}")
}

fn write_private_passwd(path: &Path, body: &str) -> Result<(), RunnerError> {
    use std::io::Write;
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o644)
            .open(path)
            .map_err(|err| {
                RunnerError::filesystem(format!(
                    "The container passwd could not be written ({err}). The job was not started."
                ))
            })?;
        file.write_all(body.as_bytes()).map_err(|err| {
            RunnerError::filesystem(format!(
                "The container passwd could not be written ({err}). The job was not started."
            ))
        })?;
        // `OpenOptions` mode is masked by umask. A root-owned 0600 file is
        // unreadable for uid 10001, and OpenSSH then still reports
        // "No user exists for uid".
        let mut perms = file
            .metadata()
            .map_err(|err| {
                RunnerError::filesystem(format!(
                    "The container passwd could not be written ({err}). The job was not started."
                ))
            })?
            .permissions();
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o644);
        fs::set_permissions(path, perms).map_err(|err| {
            RunnerError::filesystem(format!(
                "The container passwd could not be written ({err}). The job was not started."
            ))
        })?;
        Ok(())
    }
}

async fn read_image_passwd(bin: &str, image: &str, name: &str) -> Result<String, RunnerError> {
    // Drop a reader left behind by an earlier timeout. `--rm` only runs
    // when this client exits on its own.
    remove_probe_container(bin, name).await;
    let mut cmd = Command::new(bin);
    cmd.args([
        "run",
        "--rm",
        "--name",
        name,
        "--network",
        "none",
        "--pull",
        "never",
        "--entrypoint",
        "cat",
    ])
    .arg(image)
    .arg("/etc/passwd")
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    cmd.process_group(0);
    let output = match tokio::time::timeout(Duration::from_secs(30), cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => {
            remove_probe_container(bin, name).await;
            return Err(RunnerError::runtime(format!(
                "{bin} could not read the image passwd ({err})"
            )));
        }
        Err(_) => {
            remove_probe_container(bin, name).await;
            return Err(RunnerError::timeout("the read timed out"));
        }
    };
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("cat /etc/passwd failed");
        let detail: String = detail.chars().take(180).collect();
        return Err(RunnerError::runtime(detail));
    }
    if output.stdout.len() > 256 * 1024 {
        return Err(RunnerError::runtime("the file is too large"));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| RunnerError::runtime("the file is not utf-8"))?;
    if !text.contains(':') {
        return Err(RunnerError::runtime("the file is empty"));
    }
    Ok(text)
}

fn info_is_rootless(bin: &str, text: &str) -> bool {
    let text = text.trim();
    if bin == "podman" {
        text.eq_ignore_ascii_case("true")
    } else {
        text.to_ascii_lowercase().contains("name=rootless")
    }
}

async fn runtime_is_rootless(bin: &str) -> Result<bool, RunnerError> {
    let format = if bin == "podman" {
        "{{.Host.Security.Rootless}}"
    } else {
        "{{json .SecurityOptions}}"
    };
    let result = tokio::time::timeout(
        STOP_COMMAND_TIMEOUT,
        Command::new(bin)
            .args(["info", "--format", format])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await;
    let output = match result {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => {
            return Err(RunnerError::runtime(format!(
                "The container runtime did not answer ({err}). The job was not started."
            )));
        }
        Err(_) => {
            return Err(RunnerError::runtime(
                "The container runtime did not answer. The job was not started.",
            ));
        }
    };
    if !output.status.success() {
        let detail = last_stderr_line(&String::from_utf8_lossy(&output.stderr));
        return Err(RunnerError::runtime(if detail.is_empty() {
            "The container runtime did not answer. The job was not started.".to_string()
        } else {
            format!("The container runtime did not answer ({detail}). The job was not started.")
        }));
    }
    Ok(info_is_rootless(
        bin,
        &String::from_utf8_lossy(&output.stdout),
    ))
}

async fn command_ok(bin: &str, args: &[&str], limit: Duration) -> bool {
    let mut child = match Command::new(bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    match tokio::time::timeout(limit, child.wait()).await {
        Ok(Ok(status)) => status.success(),
        Ok(Err(_)) => false,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            false
        }
    }
}

pub async fn detect_runtime() -> Option<String> {
    for bin in ["docker", "podman"] {
        if command_ok(bin, &["version"], crate::preflight::RUNTIME_TIMEOUT).await {
            return Some(bin.to_string());
        }
    }
    None
}

pub fn signal_stop(state: &Shared, job_id: &str, proc: RunningProc) {
    let state = state.clone();
    let job_id = job_id.to_string();
    tokio::spawn(async move {
        if !deliver_stop(proc.clone(), false, true).await {
            log(
                &state,
                &job_id,
                "system",
                "The stop signal could not be delivered.",
            );
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        // The leader often exits on SIGTERM. A child that ignores it and
        // closes the job pipes is no longer remembered, but its process
        // group can still be alive. A pid is signaled only when that group
        // still exists.
        let still_ours = remembered(&state, &job_id).is_some_and(|current| current.pid == proc.pid);
        if !stop_after_grace(&proc, still_ours).await {
            log(
                &state,
                &job_id,
                "system",
                "The stop signal could not be delivered.",
            );
        }
    });
}

async fn deliver_stop(proc: RunningProc, kill_hard: bool, signal_local: bool) -> bool {
    blocking_stop(move || deliver_stop_blocking(&proc, kill_hard, signal_local)).await
}

async fn stop_after_grace(proc: &RunningProc, still_ours: bool) -> bool {
    let proc = proc.clone();
    // Check the group and signal it in one blocking call. The pid is not
    // reused while a member of that group is still alive.
    blocking_stop(move || {
        let local_ok = if proc.pid > 1 && (still_ours || process_group_alive(proc.pid)) {
            signal_process_group(proc.pid, true)
        } else {
            proc.pid > 1 || proc.container.is_some()
        };
        let container_ok = match (proc.bin.as_deref(), proc.container.as_deref()) {
            (Some(bin), Some(name)) => runtime_signal(bin, name, "KILL"),
            _ => true,
        };
        local_ok && container_ok
    })
    .await
}

async fn blocking_stop(work: impl FnOnce() -> bool + Send + 'static) -> bool {
    match tokio::time::timeout(STOP_COMMAND_TIMEOUT, tokio::task::spawn_blocking(work)).await {
        Ok(Ok(delivered)) => delivered,
        _ => false,
    }
}

fn deliver_stop_blocking(proc: &RunningProc, kill_hard: bool, signal_local: bool) -> bool {
    let signal = if kill_hard { "KILL" } else { "TERM" };
    // The local group goes first. Inspect can stall, and this thread keeps
    // running after the wait around it times out.
    let local_ok = if !signal_local {
        true
    } else if proc.pid > 1 {
        signal_process_group(proc.pid, kill_hard)
    } else {
        proc.container.is_some()
    };
    let container_ok = match (proc.bin.as_deref(), proc.container.as_deref()) {
        (Some(bin), Some(name)) => runtime_signal(bin, name, signal),
        _ => true,
    };
    local_ok && container_ok
}

fn signal_process_group(pid: u32, kill_hard: bool) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 1 {
        return false;
    }
    let signal = if kill_hard {
        nix::sys::signal::Signal::SIGKILL
    } else {
        nix::sys::signal::Signal::SIGTERM
    };
    match nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), signal) {
        Ok(()) => true,
        Err(nix::errno::Errno::ESRCH) => true,
        Err(_) => false,
    }
}

/// `true` when this process may signal `pid`'s group. `EPERM` means the
/// group exists and belongs to someone else, so it must not be killed.
fn process_group_alive(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 1 {
        return false;
    }
    nix::sys::signal::killpg(nix::unistd::Pid::from_raw(raw), None).is_ok()
}

fn runtime_signal(bin: &str, name: &str, signal: &str) -> bool {
    match container_state(bin, name) {
        ContainerPresence::Stopped => true,
        ContainerPresence::Unknown => false,
        ContainerPresence::Running => std::process::Command::new(bin)
            .args(["kill", "--signal", signal, name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false),
    }
}

enum ContainerPresence {
    Running,
    Stopped,
    Unknown,
}

fn container_state(bin: &str, name: &str) -> ContainerPresence {
    let output = match std::process::Command::new(bin)
        .args(["inspect", "-f", "{{.State.Running}}", name])
        .output()
    {
        Ok(output) => output,
        Err(_) => return ContainerPresence::Unknown,
    };
    classify_inspect(
        output.status.success(),
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
    )
}

fn classify_inspect(success: bool, stdout: &str, stderr: &str) -> ContainerPresence {
    if !success {
        let err = stderr.to_ascii_lowercase();
        if err.contains("no such object") || err.contains("no such container") {
            return ContainerPresence::Stopped;
        }
        return ContainerPresence::Unknown;
    }
    if stdout.trim() == "true" {
        ContainerPresence::Running
    } else {
        ContainerPresence::Stopped
    }
}

pub async fn execute(state: Shared, job_id: String) {
    let started = state.store().mark_running(&job_id).unwrap_or(false);
    if !started {
        // This task never stored a process. A duplicate start must not clear
        // a run that is already in progress.
        let finished = state
            .store()
            .job(&job_id)
            .ok()
            .flatten()
            .map(|job| matches!(job.status.as_str(), "successful" | "failed" | "canceled"));
        if finished == Some(true) {
            if let Ok(mut canceled) = state.canceled.lock() {
                canceled.remove(&job_id);
            }
            // Cancel can win before this task marks the job running.
            close_observation(&state, &job_id);
        }
        return;
    }
    match prepare_and_run(&state, &job_id).await {
        Ok(()) | Err(RunnerError::Cancelled) => {}
        Err(err) => {
            log(&state, &job_id, "system", &err.to_string());
            finish(&state, &job_id, false);
        }
    }
    state.flush_job_output(&job_id);
    let dropped = state.take_dropped_events(&job_id);
    if dropped > 0 {
        tracing::warn!(
            job_id,
            lines = dropped,
            "Could not store job output lines; they are missing from the job log"
        );
    }
    close_observation(&state, &job_id);
    forget_run(&state, &job_id);
}

async fn prepare_and_run(state: &Shared, job_id: &str) -> Result<(), RunnerError> {
    let mut run = JobRun::new(state, job_id).await?;
    let _scrub = SecretScrub {
        work: run.work.clone(),
    };
    run.prepare_inputs().await?;
    run.build_env().await?;
    let exit = run.execute().await?;
    run.report(exit)
}

struct JobRun<'a> {
    state: &'a Shared,
    job_id: &'a str,
    job: db::Job,
    template: Template,
    original: Template,
    settings: Effective,
    work: PathBuf,
    stage: PathBuf,
    cache: PathBuf,
    project: Option<Project>,
    project_credential: Option<Value>,
    spec: Value,
    entrypoint: String,
    inventory_rel: String,
    structured: bool,
    tofu_scrub: Option<Vec<String>>,
    container_mode: Option<(String, Environment)>,
    env: Vec<(String, String)>,
    fact_cache: Option<(PathBuf, String)>,
    tofu_state: Option<PathBuf>,
    cache_before: u64,
}

impl<'a> JobRun<'a> {
    async fn new(state: &'a Shared, job_id: &'a str) -> Result<Self, RunnerError> {
        let (job, template) = job_and_template(state, job_id)?;
        let original = template.clone();
        let mut template = with_saved_parameters(template, &job);
        if !known_tool(&template.tool) {
            return Err(RunnerError::spec(format!(
                "Unknown tool {}.",
                template.tool
            )));
        }
        check_relative(&template.entrypoint)?;
        let settings = crate::features::operations::load(state)
            .map_err(|err| RunnerError::internal(err.to_string()))?;
        if settings.runner == RunnerMode::Auto {
            let preflight =
                crate::preflight::check(settings.runner, state.cfg.container_image).await;
            if state.cfg.container_image && !preflight.runtime.responding {
                return Err(RunnerError::runtime(CONTAINER_SOCKET_MISSING));
            }
            if let Some(problem) = preflight.job_problem(&template.tool) {
                return Err(RunnerError::runtime(problem));
            }
        }
        let local_tool = local_tool_available(state, &template.tool);
        let can_run = controller_can_run(settings.runner, state.cfg.container_image, local_tool);
        let default = settings.default_environment(&template.tool);
        ensure_default_environment(&mut template, can_run, default)?;
        let (work, stage, cache) = prepare_workspace(state, job_id, &job.team_id)?;
        Ok(Self {
            state,
            job_id,
            job,
            template,
            original,
            settings,
            work,
            stage,
            cache,
            project: None,
            project_credential: None,
            spec: Value::Null,
            entrypoint: String::new(),
            inventory_rel: String::new(),
            structured: false,
            tofu_scrub: None,
            container_mode: None,
            env: Vec::new(),
            fact_cache: None,
            tofu_state: None,
            cache_before: 0,
        })
    }

    async fn prepare_inputs(&mut self) -> Result<(), RunnerError> {
        if self.settings.proxy.explicit && self.settings.proxy.is_set() {
            log(
                self.state,
                self.job_id,
                "system",
                &format!("HTTP proxy {}.", self.settings.proxy.url),
            );
        } else if !self.settings.proxy.explicit && !self.settings.proxy.job_pairs().is_empty() {
            log(
                self.state,
                self.job_id,
                "system",
                "HTTP proxy from the environment.",
            );
        }
        let (project, project_credential) = materialize_job_project(
            self.state,
            self.job_id,
            &self.template,
            &self.settings.proxy,
            &self.stage,
        )
        .await?;
        self.project = project;
        self.project_credential = project_credential;
        self.spec = serde_json::from_str(&self.template.spec).unwrap_or(Value::Null);
        self.entrypoint = prepare_entrypoint(&self.template, &self.spec, &self.stage)?;
        self.inventory_rel = write_job_inventory(self.state, &self.template, &self.work)?;
        fs::write(self.work.join("wrapper.sh"), WRAPPER)
            .map_err(|e| RunnerError::filesystem(e.to_string()))?;
        self.structured = ansible_events::captures(&self.template.tool);
        if self.structured {
            ansible_events::install(&self.work)
                .map_err(|e| RunnerError::filesystem(e.to_string()))?;
            let _ = fs::remove_file(self.work.join(ansible_events::FILE));
        }
        if tofu_events::captures(&self.template.tool) {
            self.tofu_scrub = Some(tofu_events::scrub_paths(
                &self.work,
                &self.state.cfg.data_dir,
            ));
        }
        Ok(())
    }

    async fn build_env(&mut self) -> Result<(), RunnerError> {
        let mut extra = saved_extra_vars(&self.job, &self.template);
        self.container_mode = resolve_container_mode(
            self.state,
            self.job_id,
            self.settings.runner,
            &self.template,
            &self.job.launched_by,
        )
        .await?;
        let container = self.container_mode.is_some();
        let view_work = if container {
            "/runner/work".to_string()
        } else {
            self.work.display().to_string()
        };
        if let Value::Object(map) = &mut extra {
            map.insert("koreograf_work".into(), Value::String(view_work));
        }
        let extra_file = write_extra_file(&self.work, &self.template.tool, &extra)?;
        let mut env = Vec::new();
        export_plain_vars(&extra, &mut env);
        env.extend(base_env(container, &self.work));
        self.append_tool_env(&mut env, &extra_file)?;
        self.append_cache_env(&mut env, container)?;
        let credential_ids = saved_credential_ids(&self.job, &self.template);
        apply_credentials(
            self.state,
            &self.template,
            &credential_ids,
            &self.work,
            container,
            &mut env,
        )?;
        self.append_secret_env(&mut env, container)?;
        self.env = env;
        Ok(())
    }

    fn append_tool_env(
        &self,
        env: &mut Vec<(String, String)>,
        extra_file: &str,
    ) -> Result<(), RunnerError> {
        env.push(("KOREOGRAF_TOOL".into(), self.template.tool.clone()));
        env.push(("KOREOGRAF_ENTRYPOINT".into(), self.entrypoint.clone()));
        if self.template.tool == "ansible" {
            let flags = if self.spec.is_object() {
                ansible_env(&self.spec)?
            } else {
                Vec::new()
            };
            env.extend(flags);
        }
        env.push((
            "KOREOGRAF_ACTION".into(),
            self.spec
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("plan")
                .to_string(),
        ));
        push_paths(
            env,
            self.container_mode.is_some(),
            &self.work,
            &self.stage,
            &self.cache,
            &self.inventory_rel,
            extra_file,
        );
        Ok(())
    }

    fn append_cache_env(
        &mut self,
        env: &mut Vec<(String, String)>,
        container: bool,
    ) -> Result<(), RunnerError> {
        self.fact_cache = fact_cache_target(&self.template, &self.cache, container)?;
        if let Some((dir, visible)) = &self.fact_cache {
            fs::create_dir_all(dir).map_err(|e| RunnerError::filesystem(e.to_string()))?;
            if let Some(parent) = dir.parent() {
                set_private(parent)?;
            }
            set_private(dir)?;
            env.push(("KOREOGRAF_FACT_CACHE".into(), visible.clone()));
        }
        if self.template.tool == "opentofu" {
            let state = tofu_state_dir(&self.cache, &self.template.id)?;
            fs::create_dir_all(&state).map_err(|e| RunnerError::filesystem(e.to_string()))?;
            if let Some(parent) = state.parent() {
                set_private(parent)?;
            }
            set_private(&state)?;
            let visible = if container {
                format!("/cache/tofu-state/{}", self.template.id)
            } else {
                state.display().to_string()
            };
            env.push(("KOREOGRAF_TOFU_STATE".into(), visible));
            self.tofu_state = Some(state);
        }
        Ok(())
    }

    fn append_secret_env(
        &self,
        env: &mut Vec<(String, String)>,
        container: bool,
    ) -> Result<(), RunnerError> {
        if self.template.tool == "ansible" {
            if let (Some(project), Some(secret)) = (&self.project, self.project_credential.as_ref())
            {
                galaxy_credential_env(secret, &project.source, container, &self.work, env)?;
            }
        }
        apply_proxy_env(env, &self.settings.proxy);
        if container {
            self.append_ca_env(env);
        }
        Ok(())
    }

    fn append_ca_env(&self, env: &mut Vec<(String, String)>) {
        match crate::tls::controller_trust_pem() {
            Ok(Some(pem)) => match write_job_ca_bundle(&self.work, &pem) {
                Ok(()) => {
                    env.extend(job_ca_env("/runner/work/ca-bundle.pem"));
                    log(
                        self.state,
                        self.job_id,
                        "system",
                        "The job container uses the controller CA bundle.",
                    );
                }
                Err(err) => log(
                    self.state,
                    self.job_id,
                    "system",
                    &format!("The controller CA bundle was not given to the job ({err})."),
                ),
            },
            Ok(None) => {}
            Err(err) => log(
                self.state,
                self.job_id,
                "system",
                &format!("The controller CA bundle was not given to the job ({err})."),
            ),
        }
    }

    async fn execute(&mut self) -> Result<i32, RunnerError> {
        if canceled(self.state, self.job_id) {
            return Err(RunnerError::Cancelled);
        }
        self.state.metrics.begin(&JobMeta {
            job_id: self.job_id,
            team_id: &self.job.team_id,
            tool: &self.template.tool,
            playbook: &self.entrypoint,
            template: &self.template.name,
        });
        log_cache(&self.state.cfg.data_dir, self.job_id, &self.job.team_id);
        self.cache_before = dir_size(&self.cache);
        log(
            self.state,
            self.job_id,
            "system",
            &format!(
                "Tool {} · cache before {} bytes",
                self.template.tool, self.cache_before
            ),
        );
        let tail = self.structured.then(|| {
            ansible_events::Tailer::start(
                (*self.state).clone(),
                self.job_id.to_string(),
                self.work.clone(),
                self.state.cfg.data_dir.clone(),
            )
        });
        let outcome = match &self.container_mode {
            Some((bin, environment)) => self.run_container(bin, environment).await,
            None => self.run_local().await,
        };
        if let Some(tail) = tail {
            tail.finish().await;
        }
        outcome
    }

    async fn run_container(
        &self,
        bin: &str,
        environment: &Environment,
    ) -> Result<i32, RunnerError> {
        run_container(
            self.state,
            self.job_id,
            ContainerRun {
                bin,
                environment,
                work: &self.work,
                stage: &self.stage,
                cache: &self.cache,
                env: &self.env,
                timeout_secs: self.settings.job_timeout_secs,
                output_lines: self.settings.job_output_lines,
                tofu_state: self.tofu_state.as_deref(),
                fact_cache: self
                    .fact_cache
                    .as_ref()
                    .map(|(dir, guest)| (dir.as_path(), guest.as_str())),
                template_id: &self.template.id,
                tofu_scrub: self.tofu_scrub.clone(),
            },
        )
        .await
    }

    async fn run_local(&self) -> Result<i32, RunnerError> {
        if !local_run_allowed(self.state, &self.job, &self.template, &self.original)? {
            return Err(RunnerError::spec(
                "Local runs are limited to administrators.",
            ));
        }
        log(
            self.state,
            self.job_id,
            "system",
            "Local run on the controller.",
        );
        let mut cmd = Command::new("sh");
        cmd.env_clear()
            .arg(self.work.join("wrapper.sh"))
            .current_dir(&self.work)
            .envs(self.env.iter().cloned())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd.process_group(0);
        let child = cmd
            .spawn()
            .map_err(|e| RunnerError::runtime(format!("Start failed: {e}")))?;
        let pid = child.id().unwrap_or(0);
        let proc = RunningProc {
            pid,
            container: None,
            bin: None,
        };
        remember(self.state, self.job_id, proc.clone());
        // The job log keeps this pid. The cancel test reads the group from it.
        log(
            self.state,
            self.job_id,
            "system",
            &format!("Process group {pid}."),
        );
        if canceled(self.state, self.job_id) {
            signal_stop(self.state, self.job_id, proc);
        }
        wait_child(
            self.state,
            self.job_id,
            child,
            self.settings.job_timeout_secs,
            self.settings.job_output_lines,
            self.tofu_scrub.clone(),
        )
        .await
    }

    fn report(&self, exit: i32) -> Result<(), RunnerError> {
        if canceled(self.state, self.job_id) {
            return Err(RunnerError::Cancelled);
        }
        log(
            self.state,
            self.job_id,
            "system",
            &format!("Exit code: {exit}"),
        );
        let cache_after = dir_size(&self.cache);
        log(
            self.state,
            self.job_id,
            "system",
            &format!(
                "Cache afterwards {cache_after} bytes (before {}).",
                self.cache_before
            ),
        );
        if cache_after == self.cache_before && self.cache_before > 0 {
            log(
                self.state,
                self.job_id,
                "system",
                "Cache reused, no new growth.",
            );
        } else if cache_after > self.cache_before {
            log(
                self.state,
                self.job_id,
                "system",
                "Cache grew. The next run uses these artifacts.",
            );
        }
        if exit == 0
            && self.template.tool == "ansible"
            && tag_filter_is_set(&self.spec)
            && self.state.metrics.tag_filter_matched_nothing(self.job_id)
        {
            log(self.state, self.job_id, "system", TAG_FILTER_WARNING);
        }
        finish(self.state, self.job_id, exit == 0);
        Ok(())
    }
}

fn saved_extra_vars(job: &db::Job, template: &Template) -> Value {
    let saved = db::json_object(&job.parameters)
        .get("tool")
        .and_then(Value::as_str)
        .is_some();
    if saved {
        db::json_object(&template.extra_vars)
    } else {
        merge_vars(
            &db::json_object(&template.extra_vars),
            &db::json_object(&job.extra_vars),
        )
    }
}

fn ensure_default_environment(
    template: &mut Template,
    can_run: bool,
    default: &str,
) -> Result<(), RunnerError> {
    if can_run || template.environment_id.is_some() {
        return Ok(());
    }
    if default.is_empty() {
        return Err(RunnerError::spec(missing_default_environment(
            &template.tool,
        )));
    }
    template.environment_id = Some(default.to_string());
    Ok(())
}

fn prepare_workspace(
    state: &Shared,
    job_id: &str,
    team_id: &str,
) -> Result<(PathBuf, PathBuf, PathBuf), RunnerError> {
    let work = state.cfg.data_dir.join("jobs").join(job_id);
    let stage = work.join("project");
    fs::create_dir_all(&stage).map_err(|e| RunnerError::filesystem(e.to_string()))?;
    let cache = state.cfg.data_dir.join("cache").join(team_id);
    for sub in ["collections", "roles", "tofu", "tofu-state"] {
        let path = cache.join(sub);
        fs::create_dir_all(&path).map_err(|e| RunnerError::filesystem(e.to_string()))?;
        if sub == "tofu-state" {
            set_private(&path)?;
        }
    }
    Ok((work, stage, cache))
}

fn job_and_template(state: &Shared, job_id: &str) -> Result<(db::Job, Template), RunnerError> {
    let db = state.store();
    let job = db
        .job(job_id)
        .map_err(|e| RunnerError::internal(e.to_string()))?
        .ok_or_else(|| RunnerError::internal("Job is missing."))?;
    let template = match &job.template_id {
        Some(id) => db
            .template(id)
            .map_err(|e| RunnerError::internal(e.to_string()))?
            .ok_or_else(|| RunnerError::internal("Job template is missing."))?,
        None => return Err(RunnerError::internal("Job has no template.")),
    };
    Ok((job, template))
}

async fn materialize_job_project(
    state: &Shared,
    job_id: &str,
    template: &Template,
    proxy: &ProxySettings,
    stage: &Path,
) -> Result<(Option<Project>, Option<Value>), RunnerError> {
    let project = load_project(state, template).await?;
    let project_credential = match &project {
        Some(project) if project.source_type == "git" => project_credential_secret(state, project)?,
        _ => None,
    };
    let _checkout = match &project {
        Some(project) if project.source_type == "git" => {
            Some(state.lock_project_checkout(&project.id).await)
        }
        _ => None,
    };
    if let Some(project) = &project {
        let source = materialize_project(
            project,
            &state.cfg.data_dir,
            proxy,
            template.update_on_launch,
            &state.cfg.project_roots,
            project_credential.as_ref(),
        )
        .await
        .map_err(sync_log_line)?;
        if project.source_type == "git" {
            if let Some(commit) = head_commit_full(&source).await {
                store_project_commit(state, job_id, &commit);
            }
        }
        if project.source_type == "git" && !template.update_on_launch {
            log(
                state,
                job_id,
                "system",
                "Using the checkout from the last sync.",
            );
        }
        copy_tree(&source, stage)?;
    }
    Ok((project, project_credential))
}

fn prepare_entrypoint(
    template: &Template,
    spec: &Value,
    stage: &Path,
) -> Result<String, RunnerError> {
    let mut entrypoint = template.entrypoint.clone();
    if template.tool == "shell" && entrypoint.is_empty() {
        let script = spec.get("script").and_then(Value::as_str).ok_or_else(|| {
            RunnerError::spec("A shell template needs a script or an entry path.")
        })?;
        fs::write(stage.join("inline.sh"), script)
            .map_err(|e| RunnerError::filesystem(e.to_string()))?;
        entrypoint = "inline.sh".into();
    }
    if entrypoint.is_empty() {
        return Err(RunnerError::spec("Entry path is missing."));
    }
    check_relative(&entrypoint)?;
    Ok(entrypoint)
}

async fn resolve_container_mode(
    state: &Shared,
    job_id: &str,
    runner: RunnerMode,
    template: &Template,
    launched_by: &str,
) -> Result<Option<(String, Environment)>, RunnerError> {
    let use_container = should_container(runner, template.environment_id.is_some());
    let runtime = if use_container {
        detect_runtime().await
    } else {
        None
    };
    let environment = if template.environment_id.is_some() {
        load_environment(state, template, launched_by)?
    } else {
        None
    };
    let mode = match (use_container, runtime, environment) {
        (true, Some(bin), Some(env)) => Some((bin, env)),
        (true, None, Some(_)) if runner == RunnerMode::Docker => {
            if state.cfg.container_image {
                return Err(RunnerError::runtime(CONTAINER_SOCKET_MISSING));
            }
            return Err(RunnerError::runtime(
                "An execution environment is set, but neither Docker nor Podman is reachable.",
            ));
        }
        (true, None, Some(_)) => {
            log(state, job_id, "system", AUTO_WITHOUT_RUNTIME);
            None
        }
        _ => {
            if runner == RunnerMode::Local && template.environment_id.is_some() {
                log(
                    state,
                    job_id,
                    "system",
                    "Runner mode is local. The execution environment is ignored.",
                );
            }
            None
        }
    };
    if state.cfg.container_image && mode.is_none() {
        return Err(RunnerError::runtime(CONTAINER_SOCKET_MISSING));
    }
    Ok(mode)
}

fn local_run_allowed(
    state: &Shared,
    job: &db::Job,
    template: &Template,
    original: &Template,
) -> Result<bool, RunnerError> {
    if state.cfg.local_jobs != LocalJobs::Admins {
        return Ok(true);
    }
    let db = state.store();
    let launcher = crate::features::identity::launcher_is_admin(db, &job.launched_by)
        .map_err(|e| RunnerError::internal(e.to_string()))?;
    let params = db::json_object(&job.parameters);
    let matches = crate::features::identity::command_matches_template(original, &params);
    let workflow_id = match job.workflow_job_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => db
            .workflow_job(id)
            .map_err(|e| RunnerError::internal(e.to_string()))?
            .and_then(|run| run.workflow_id),
        None => None,
    };
    let requires_workflow = job
        .workflow_job_id
        .as_deref()
        .is_some_and(|id| !id.is_empty())
        || !matches;
    let content = crate::features::identity::content_saved_by_admin(
        db,
        template,
        workflow_id.as_deref(),
        requires_workflow,
    )
    .map_err(|e| RunnerError::internal(e.to_string()))?;
    Ok(launcher && content)
}

const AUTO_WITHOUT_RUNTIME: &str = "No container runtime is reachable. The run stays on the controller. Mount the Docker socket, or set the runner mode to docker to fail instead.";
const CONTAINER_SOCKET_MISSING: &str =
    "No container runtime is reachable. Mount /var/run/docker.sock and see docs/installation.md.";

fn should_container(mode: RunnerMode, has_environment: bool) -> bool {
    has_environment && mode != RunnerMode::Local
}

fn base_env(container: bool, work: &Path) -> Vec<(String, String)> {
    let mut env = vec![
        ("LANG".into(), "C.UTF-8".into()),
        (
            "HOME".into(),
            if container {
                "/runner/work".into()
            } else {
                work.display().to_string()
            },
        ),
    ];
    if !container {
        env.push((
            "PATH".into(),
            std::env::var("PATH").unwrap_or_else(|_| {
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into()
            }),
        ));
    }
    env
}

fn push_paths(
    env: &mut Vec<(String, String)>,
    container: bool,
    work: &Path,
    stage: &Path,
    cache: &Path,
    inventory_rel: &str,
    extra_file: &str,
) {
    let (project, work_s, cols, roles, tofu, inventory, extra) = if container {
        (
            "/runner/project".into(),
            "/runner/work".into(),
            "/cache/collections".into(),
            "/cache/roles".into(),
            "/cache/tofu".into(),
            format!("/runner/work/{inventory_rel}"),
            format!("/runner/work/{extra_file}"),
        )
    } else {
        (
            stage.display().to_string(),
            work.display().to_string(),
            cache.join("collections").display().to_string(),
            cache.join("roles").display().to_string(),
            cache.join("tofu").display().to_string(),
            work.join(inventory_rel).display().to_string(),
            work.join(extra_file).display().to_string(),
        )
    };
    env.push(("KOREOGRAF_PROJECT".into(), project));
    env.push(("KOREOGRAF_WORK".into(), work_s));
    env.push(("KOREOGRAF_COLLECTIONS".into(), cols));
    env.push(("KOREOGRAF_ROLES".into(), roles));
    env.push(("KOREOGRAF_TOFU".into(), tofu));
    env.push(("KOREOGRAF_INVENTORY".into(), inventory));
    env.push(("KOREOGRAF_EXTRA".into(), extra));
}

/// State for one template, under that team's cache. The plugin cache stays
/// in `cache/<team>/tofu`. A second team gets a different directory.
fn tofu_state_dir(cache: &Path, template_id: &str) -> Result<PathBuf, RunnerError> {
    if !safe_cache_key(template_id) {
        return Err(RunnerError::spec(
            "The template id cannot be used as an OpenTofu state directory.",
        ));
    }
    Ok(cache.join("tofu-state").join(template_id))
}

pub(crate) fn fact_cache_dir(cache: &Path, inventory_id: &str) -> Result<PathBuf, RunnerError> {
    if !safe_cache_key(inventory_id) {
        return Err(RunnerError::spec(
            "The inventory id cannot be used as an Ansible fact cache directory.",
        ));
    }
    Ok(cache.join("facts").join(inventory_id))
}

fn fact_cache_target(
    template: &Template,
    cache: &Path,
    container: bool,
) -> Result<Option<(PathBuf, String)>, RunnerError> {
    if template.tool != "ansible" || !template.fact_cache {
        return Ok(None);
    }
    let Some(inventory_id) = template.inventory_id.as_deref().filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let dir = fact_cache_dir(cache, inventory_id)?;
    let visible = if container {
        format!("/cache/facts/{inventory_id}")
    } else {
        dir.display().to_string()
    };
    Ok(Some((dir, visible)))
}

fn set_private(path: &Path) -> Result<(), RunnerError> {
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|e| RunnerError::filesystem(e.to_string()))?
            .permissions();
        perms.set_mode(0o700);
        fs::set_permissions(path, perms).map_err(|e| RunnerError::filesystem(e.to_string()))?;
    }
    Ok(())
}

fn safe_cache_key(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    value.len() <= 80
        && (first.is_ascii_alphanumeric() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn job_ca_env(guest: &str) -> Vec<(String, String)> {
    [
        "GIT_SSL_CAINFO",
        "SSL_CERT_FILE",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
    ]
    .into_iter()
    .map(|key| (key.to_string(), guest.to_string()))
    .collect()
}

fn write_job_ca_bundle(work: &Path, pem: &[u8]) -> Result<(), RunnerError> {
    use std::io::Write;
    let path = work.join("ca-bundle.pem");
    let mut file = fs::File::create(&path).map_err(|err| {
        RunnerError::filesystem(format!("The job CA bundle could not be written ({err})."))
    })?;
    file.write_all(pem).map_err(|err| {
        RunnerError::filesystem(format!("The job CA bundle could not be written ({err})."))
    })?;
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = file
            .metadata()
            .map_err(|err| {
                RunnerError::filesystem(format!("The job CA bundle could not be written ({err})."))
            })?
            .permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&path, perms).map_err(|err| {
            RunnerError::filesystem(format!("The job CA bundle could not be written ({err})."))
        })?;
    }
    Ok(())
}

fn apply_proxy_env(env: &mut Vec<(String, String)>, proxy: &ProxySettings) {
    for (key, value) in proxy.job_pairs() {
        if let Some(slot) = env.iter_mut().find(|(name, _)| name == &key) {
            slot.1 = value;
        } else {
            env.push((key, value));
        }
    }
}

fn export_plain_vars(extra: &Value, env: &mut Vec<(String, String)>) {
    let Some(map) = extra.as_object() else {
        return;
    };
    for (key, value) in map {
        if !safe_ident(key) || crate::features::credentials::reserved_env_name(key) {
            continue;
        }
        if let Some(text) = value.as_str() {
            if !text.contains('\n') && !text.contains('\0') {
                env.push((key.clone(), text.to_string()));
            }
        }
    }
}

fn safe_ident(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn saved_credential_ids(job: &db::Job, template: &Template) -> Vec<String> {
    let params = db::json_object(&job.parameters);
    if let Some(list) = params.get("credentials").and_then(Value::as_array) {
        return list
            .iter()
            .filter_map(|item| {
                item.get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
            })
            .collect();
    }
    template.credential_id.clone().into_iter().collect()
}

fn apply_credentials(
    state: &Shared,
    template: &Template,
    ids: &[String],
    work: &Path,
    container: bool,
    env: &mut Vec<(String, String)>,
) -> Result<(), RunnerError> {
    let mut used_files = Vec::new();
    let mut vault_lines = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let (part, vault_line) =
            prepare_credential(state, template, id, index, work, container, &mut used_files)?;
        if let Some(line) = vault_line {
            vault_lines.push(line);
        }
        env.extend(part);
    }
    if !vault_lines.is_empty() {
        write_secret(&work.join("vault.list"), &vault_lines.join("\n"))?;
        env.push((
            "KOREOGRAF_VAULT_LIST".into(),
            guest_path(container, work, "vault.list"),
        ));
    }
    Ok(())
}

type CredentialPart = (Vec<(String, String)>, Option<String>);

fn prepare_credential(
    state: &Shared,
    template: &Template,
    id: &str,
    index: usize,
    work: &Path,
    container: bool,
    used_files: &mut Vec<String>,
) -> Result<CredentialPart, RunnerError> {
    let credential = {
        let db = state.store();
        db.credential(id)
            .map_err(|e| RunnerError::internal(e.to_string()))?
            .ok_or_else(|| RunnerError::credentials("Credential is missing."))?
    };
    if credential.team_id != template.team_id {
        return Err(RunnerError::credentials(
            "The credential belongs to another team.",
        ));
    }
    let plain = state
        .decrypt(&credential.secret_blob)
        .map_err(|_| RunnerError::credentials("Credentials cannot be read."))?;
    let secret: Value = serde_json::from_str(&plain)
        .map_err(|_| RunnerError::credentials("Credentials are not JSON."))?;
    let prepared =
        crate::features::credentials::prepare(credential.kind.as_str(), &secret, container, work)
            .map_err(RunnerError::credentials)?;
    let mut part = prepared.env;
    if credential.kind == "vault" {
        part.retain(|(key, _)| key != "KOREOGRAF_VAULT_FILE" && key != "KOREOGRAF_VAULT_ID");
    }
    let mut vault_name = None;
    for (name, body) in prepared.files {
        let unique = unique_file_name(used_files, &name, index);
        if unique != name {
            for (_, value) in &mut part {
                if let Some(prefix) = value.strip_suffix(&name) {
                    *value = format!("{prefix}{unique}");
                }
            }
        }
        if name == "vault.pass" {
            vault_name = Some(unique.clone());
        }
        used_files.push(unique.clone());
        write_secret(&work.join(&unique), &body)?;
    }
    let vault_line = if credential.kind == "vault" {
        let name = vault_name.ok_or_else(|| RunnerError::credentials("Vault file is missing."))?;
        let label = secret
            .get("vault_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let path = guest_path(container, work, &name);
        Some(vault_list_line(label, &path)?)
    } else {
        None
    };
    Ok((part, vault_line))
}

fn galaxy_credential_env(
    secret: &Value,
    source: &str,
    container: bool,
    work: &Path,
    env: &mut Vec<(String, String)>,
) -> Result<(), RunnerError> {
    crate::features::credentials::check("scm", secret).map_err(RunnerError::credentials)?;
    let username = auth_text(secret, "username");
    let password = auth_text(secret, "password");
    let key = auth_text(secret, "private_key");
    let passphrase = auth_text(secret, "passphrase");
    if !password.is_empty() {
        write_secret(&work.join("project-git.pass"), password)?;
        env.push((
            "KOREOGRAF_GIT_USERNAME".into(),
            if username.is_empty() {
                default_git_username(source).to_string()
            } else {
                username.to_string()
            },
        ));
        env.push((
            "KOREOGRAF_GIT_PASSWORD_FILE".into(),
            guest_path(container, work, "project-git.pass"),
        ));
    }
    if !key.is_empty() {
        write_secret(&work.join("project-git_key"), key)?;
        env.push((
            "KOREOGRAF_GIT_SSH_KEY".into(),
            guest_path(container, work, "project-git_key"),
        ));
    }
    if !passphrase.is_empty() {
        write_secret(&work.join("project-key.pass"), passphrase)?;
        env.push((
            "KOREOGRAF_GIT_KEY_PASSPHRASE_FILE".into(),
            guest_path(container, work, "project-key.pass"),
        ));
    }
    Ok(())
}

fn unique_file_name(used: &[String], name: &str, index: usize) -> String {
    if !used.iter().any(|item| item == name) {
        return name.to_string();
    }
    let candidate = format!("{index}-{name}");
    if !used.iter().any(|item| item == &candidate) {
        return candidate;
    }
    format!("{index}-{name}-{}", used.len())
}

/// One vault password on a line. The field separator is `|` because a tab is
/// IFS whitespace and `read` would discard an empty vault id.
fn vault_list_line(label: &str, path: &str) -> Result<String, RunnerError> {
    if label.contains(['|', '\t', '\n', '\r', '@']) || path.contains(['|', '\n', '\r']) {
        return Err(RunnerError::credentials("Vault id is invalid."));
    }
    Ok(format!("{label}|{path}"))
}

fn guest_path(container: bool, work: &Path, name: &str) -> String {
    if container {
        format!("/runner/work/{name}")
    } else {
        work.join(name).display().to_string()
    }
}

fn write_secret(path: &Path, contents: &str) -> Result<(), RunnerError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| RunnerError::filesystem(e.to_string()))?;
    use std::io::Write;
    file.write_all(contents.as_bytes())
        .map_err(|e| RunnerError::filesystem(e.to_string()))?;
    if !contents.ends_with('\n') {
        file.write_all(b"\n")
            .map_err(|e| RunnerError::filesystem(e.to_string()))?;
    }
    if let Err(err) = record_secret_file(path) {
        let _ = fs::remove_file(path);
        return Err(err);
    }
    Ok(())
}

fn record_secret_file(path: &Path) -> Result<(), RunnerError> {
    let Some(name) = path.file_name().and_then(|item| item.to_str()) else {
        return Err(RunnerError::filesystem("Secret file name is invalid."));
    };
    if !safe_manifest_name(name) {
        return Err(RunnerError::filesystem("Secret file name is invalid."));
    }
    let Some(parent) = path.parent() else {
        return Err(RunnerError::filesystem("Secret file name is invalid."));
    };
    let manifest = parent.join(SECRET_MANIFEST);
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&manifest)
        .map_err(|e| RunnerError::filesystem(e.to_string()))?;
    use std::io::Write;
    writeln!(file, "{name}").map_err(|e| RunnerError::filesystem(e.to_string()))
}

async fn load_project(state: &Shared, template: &Template) -> Result<Option<Project>, RunnerError> {
    let Some(id) = &template.project_id else {
        return Ok(None);
    };
    let db = state.store();
    let project = db
        .project(id)
        .map_err(|e| RunnerError::internal(e.to_string()))?
        .ok_or_else(|| RunnerError::project("Project is missing."))?;
    let visible = db
        .project_visible(id, &template.team_id)
        .map_err(|e| RunnerError::internal(e.to_string()))?;
    if !visible {
        return Err(RunnerError::project(
            "This project is not visible to this team.",
        ));
    }
    Ok(Some(project))
}

fn write_job_inventory(
    state: &Shared,
    template: &Template,
    work: &Path,
) -> Result<String, RunnerError> {
    let Some(id) = &template.inventory_id else {
        fs::write(work.join("inventory"), DEFAULT_INVENTORY)
            .map_err(|err| RunnerError::filesystem(err.to_string()))?;
        return Ok("inventory".into());
    };
    let db = state.store();
    let inventory = db
        .inventory(id)
        .map_err(|e| RunnerError::internal(e.to_string()))?
        .ok_or_else(|| RunnerError::spec("Inventory is missing."))?;
    if inventory.team_id != template.team_id {
        return Err(RunnerError::spec("The inventory belongs to another team."));
    }
    if inventory.source_kind == "constructed" {
        return write_constructed_inventory(db, &inventory, work);
    }
    let sources = db
        .list_inventory_sources(id)
        .map_err(|e| RunnerError::internal(e.to_string()))?;
    if sources.len() <= 1 {
        let body = sources
            .first()
            .map(|source| source.body.as_str())
            .filter(|body| !body.trim().is_empty())
            .unwrap_or(inventory.body.as_str());
        let body = if body.trim().is_empty() {
            DEFAULT_INVENTORY
        } else {
            body
        };
        fs::write(work.join("inventory"), body)
            .map_err(|err| RunnerError::filesystem(err.to_string()))?;
        let vars_json = sources
            .first()
            .map(|source| source.vars_json.as_str())
            .filter(|vars| !vars.trim().is_empty() && *vars != "[]")
            .unwrap_or(inventory.vars_json.as_str());
        write_inventory_vars(work, vars_json, None)?;
        return Ok("inventory".into());
    }
    let dir = work.join("inventory.d");
    fs::create_dir_all(&dir).map_err(|err| RunnerError::filesystem(err.to_string()))?;
    let mut written = 0usize;
    for (index, source) in sources.iter().enumerate() {
        if source.body.trim().is_empty() {
            continue;
        }
        let ext = inventory_extension(&source.body);
        fs::write(dir.join(format!("{index:02}.{ext}")), &source.body)
            .map_err(|err| RunnerError::filesystem(err.to_string()))?;
        written += 1;
    }
    if written == 0 {
        fs::write(dir.join("00.ini"), DEFAULT_INVENTORY)
            .map_err(|err| RunnerError::filesystem(err.to_string()))?;
    }
    for (position, source) in sources.iter().enumerate() {
        write_inventory_vars(&dir, &source.vars_json, Some(position))?;
    }
    Ok("inventory.d".into())
}

fn write_constructed_inventory(
    db: &dyn crate::backend::Backend,
    inventory: &db::Inventory,
    work: &Path,
) -> Result<String, RunnerError> {
    let data = crate::features::inventories::inventory_data_blocking(db, inventory)
        .map_err(|e| RunnerError::spec(format!("The constructed inventory is invalid: {e}.")))?;
    let body = crate::features::inventories::render_inventory_yaml(&data)
        .map_err(|e| RunnerError::internal(e.to_string()))?;
    fs::write(work.join("inventory"), body)
        .map_err(|err| RunnerError::filesystem(err.to_string()))?;
    write_constructed_host_vars(&data, work)?;
    let input_ids = db
        .constructed_inputs(&inventory.id)
        .map_err(|e| RunnerError::internal(e.to_string()))?;
    let mut position = 0usize;
    for input_id in input_ids {
        let input = db
            .inventory(&input_id)
            .map_err(|e| RunnerError::internal(e.to_string()))?
            .ok_or_else(|| RunnerError::spec("An input inventory is missing."))?;
        let sources = db
            .list_inventory_sources(&input_id)
            .map_err(|e| RunnerError::internal(e.to_string()))?;
        if sources.is_empty() {
            write_inventory_vars(work, &input.vars_json, Some(position))?;
            position = position.saturating_add(1);
        }
        for source in &sources {
            write_inventory_vars(work, &source.vars_json, Some(position))?;
            position = position.saturating_add(1);
        }
    }
    Ok("inventory".into())
}

fn write_constructed_host_vars(
    data: &crate::features::inventories::InventoryData,
    work: &Path,
) -> Result<(), RunnerError> {
    for host in &data.hosts {
        if host.vars.is_empty() {
            continue;
        }
        let body = crate::features::inventories::render_vars_yaml(&host.vars, &host.unsafe_vars)
            .map_err(|e| RunnerError::internal(e.to_string()))?;
        let path = format!("host_vars/{}/zz-constructed.yml", host.name);
        check_relative(&path)?;
        let target = work.join(&path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|err| RunnerError::filesystem(err.to_string()))?;
        }
        fs::write(&target, body).map_err(|err| RunnerError::filesystem(err.to_string()))?;
    }
    Ok(())
}

/// Write inventory-adjacent variable files where Ansible looks for them.
///
/// A single inventory file loads `<work>/group_vars` and `<work>/host_vars`.
/// An inventory directory loads `inventory.d/group_vars` and
/// `inventory.d/host_vars`. With several sources, every file moves into the
/// group or host directory with the source position as a prefix, so Ansible
/// merges the sources per key instead of letting a later file replace every
/// key from an earlier file. Vaulted files are written verbatim, so an
/// attached vault credential can decrypt them for Ansible.
fn write_inventory_vars(
    base: &Path,
    vars_json: &str,
    source_position: Option<usize>,
) -> Result<(), RunnerError> {
    let files = crate::features::inventories::decode_inventory_vars(vars_json);
    for file in files {
        let path = match source_position {
            Some(position) => match prefixed_var_path(&file.path, position) {
                Some(path) => path,
                None => continue,
            },
            None => file.path.clone(),
        };
        if !(path.starts_with("group_vars/") || path.starts_with("host_vars/")) {
            continue;
        }
        check_relative(&path)?;
        let target = base.join(&path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|err| RunnerError::filesystem(err.to_string()))?;
        }
        fs::write(&target, &file.body).map_err(|err| RunnerError::filesystem(err.to_string()))?;
    }
    Ok(())
}

/// Move `group_vars/web.yml` to `group_vars/web/00-web.yml` and keep the
/// filename of an existing directory file, such as `group_vars/web/10.yml`
/// to `group_vars/web/00-10.yml`. Sorting by the prefix lets the later source
/// override a conflicting key while keys only an earlier source defines stay.
fn prefixed_var_path(path: &str, position: usize) -> Option<String> {
    let (scope, rest) = path.split_once('/')?;
    if scope != "group_vars" && scope != "host_vars" {
        return None;
    }
    let (entity, file) = match rest.split_once('/') {
        Some((entity, file)) => (entity, file),
        None => (rest.rsplit_once('.')?.0, rest),
    };
    if entity.is_empty() || file.is_empty() {
        return None;
    }
    Some(format!("{scope}/{entity}/{position:02}-{file}"))
}

fn inventory_extension(body: &str) -> &'static str {
    let first = body.lines().find_map(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            None
        } else {
            Some(line.to_string())
        }
    });
    match first.as_deref() {
        Some(line) if !line.starts_with('[') && line.ends_with(':') => "yml",
        _ => "ini",
    }
}

fn load_environment(
    state: &Shared,
    template: &Template,
    launched_by: &str,
) -> Result<Option<Environment>, RunnerError> {
    let Some(id) = &template.environment_id else {
        return Ok(None);
    };
    let db = state.store();
    let environment = db
        .environment(id)
        .map_err(|e| RunnerError::internal(e.to_string()))?
        .ok_or_else(|| RunnerError::spec("execution_environment_is_missing"))?;
    let team = db
        .team_by_id(&template.team_id)
        .map_err(|e| RunnerError::internal(e.to_string()))?
        .ok_or_else(|| RunnerError::spec("team_is_missing"))?;
    if !db::environment_visible(&environment, &team) {
        return Err(RunnerError::spec(
            "the_execution_environment_is_not_visible_to_this",
        ));
    }
    if !environment_fits_tool(&template.tool, &environment.tool) {
        return Err(RunnerError::spec(
            "the_execution_environment_is_for_another_tool",
        ));
    }
    if !valid_image(&environment.image) {
        return Err(RunnerError::spec("the_image_name_is_invalid"));
    }
    if !valid_network(&environment.network) {
        return Err(RunnerError::spec("the_network_name_is_invalid"));
    }
    if state.cfg.local_jobs == LocalJobs::Admins && privileged_network(&environment.network) {
        let admin = crate::features::identity::launcher_is_admin(db, launched_by)
            .map_err(|e| RunnerError::internal(e.to_string()))?;
        if !admin {
            return Err(RunnerError::spec(
                "The execution environment network needs an administrator.",
            ));
        }
    }
    Ok(Some(environment))
}

pub fn privileged_network(network: &str) -> bool {
    network == "host" || network.starts_with("container:")
}

pub fn valid_network(network: &str) -> bool {
    if network.is_empty() {
        return true;
    }
    let name = network.strip_prefix("container:").unwrap_or(network);
    !name.is_empty()
        && name.len() < 200
        && !name.starts_with('-')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "_.-".contains(ch))
}

pub fn valid_image(image: &str) -> bool {
    if image.is_empty() || image.len() >= 200 || image.contains(char::is_whitespace) {
        return false;
    }
    let name = match image.split_once('@') {
        Some((name, digest)) => {
            if !valid_digest(digest) {
                return false;
            }
            name
        }
        None => image,
    };
    let (name, tag) = split_image_tag(name);
    if let Some(tag) = tag {
        if !valid_tag(tag) {
            return false;
        }
    }
    valid_reference_name(name)
}

fn split_image_tag(name: &str) -> (&str, Option<&str>) {
    let colon = name.rfind(':');
    let slash = name.rfind('/');
    match colon {
        Some(index) if slash.is_none_or(|slash| index > slash) => {
            (&name[..index], Some(&name[index + 1..]))
        }
        _ => (name, None),
    }
}

fn valid_reference_name(name: &str) -> bool {
    let mut components = name.split('/');
    let Some(first) = components.next() else {
        return false;
    };
    if first.is_empty() {
        return false;
    }
    let rest: Vec<&str> = components.collect();
    if !rest.is_empty() && is_registry(first) {
        return valid_registry(first)
            && rest
                .iter()
                .all(|component| valid_repository_component(component));
    }
    std::iter::once(first)
        .chain(rest)
        .all(valid_repository_component)
}

fn is_registry(component: &str) -> bool {
    component == "localhost" || component.contains('.') || component.contains(':')
}

fn valid_registry(registry: &str) -> bool {
    let (host, port) = match registry.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (registry, None),
    };
    if host.is_empty() {
        return false;
    }
    if let Some(port) = port {
        if port.is_empty() || port.len() > 5 || !port.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
        match port.parse::<u16>() {
            Ok(value) if value > 0 => {}
            _ => return false,
        }
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric())
            && label
                .chars()
                .last()
                .is_some_and(|ch| ch.is_ascii_alphanumeric())
            && label
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
    })
}

fn valid_repository_component(component: &str) -> bool {
    if component.is_empty() || component.len() > 255 {
        return false;
    }
    let bytes = component.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if !is_lower_alphanumeric(first) {
        return false;
    }
    let mut index = 1;
    while let Some(&current) = bytes.get(index) {
        if is_lower_alphanumeric(current) {
            index += 1;
            continue;
        }
        if !matches!(current, b'.' | b'_' | b'-') {
            return false;
        }
        let start = index;
        while bytes
            .get(index)
            .is_some_and(|byte| matches!(*byte, b'.' | b'_' | b'-'))
        {
            index += 1;
        }
        let separator = component.get(start..index).unwrap_or_default();
        if !matches!(separator, "." | "_" | "__") && !separator.chars().all(|ch| ch == '-') {
            return false;
        }
        if !bytes
            .get(index)
            .is_some_and(|byte| is_lower_alphanumeric(*byte))
        {
            return false;
        }
    }
    true
}

fn is_lower_alphanumeric(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit()
}

fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 128
        && tag
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && tag
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

fn valid_digest(digest: &str) -> bool {
    let Some((algorithm, encoded)) = digest.split_once(':') else {
        return false;
    };
    !algorithm.is_empty()
        && !encoded.is_empty()
        && algorithm
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '_' | '-'))
        && encoded
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '=' | '_' | '-'))
}

fn sync_log_line(err: RunnerError) -> RunnerError {
    let message = err.to_string();
    match message.as_str() {
        "sync_the_git_project_first" => RunnerError::project("Sync the Git project first."),
        "the_project_path_is_not_a_directory" => {
            RunnerError::project(ProjectPathError::NotDirectory.job_text())
        }
        "the_project_path_is_not_allowed" => {
            RunnerError::project(ProjectPathError::Denied.job_text())
        }
        "path_projects_are_limited_to_administrators" => {
            RunnerError::project(ProjectPathError::AdminsOnly.job_text())
        }
        "the_git_checkout_is_owned_by_another_user" => RunnerError::project(
            "The Git checkout is owned by another user. Change its owner to 10001 or recreate the project.",
        ),
        _ => err,
    }
}

struct SecretScrub {
    work: PathBuf,
}

impl Drop for SecretScrub {
    fn drop(&mut self) {
        scrub_work_dir(&self.work);
    }
}

const SECRET_MANIFEST: &str = "secret.manifest";

/// Names the wrapper still writes itself. A job also records every secret
/// file it created, so a new credential file is removed without editing this
/// list. The list stays for askpass scripts and for a job that stopped
/// before the manifest was written.
const SECRET_FILES: &[&str] = &[
    "ssh_key",
    "connection.pass",
    "key.pass",
    "become.pass",
    "auth.json",
    "git.pass",
    "git_key",
    "gce.json",
    "vault.pass",
    "vault.list",
    "container.env",
    "git-askpass",
    "git-ssh",
    "askpass",
];

pub(crate) fn scrub_job_dirs(data_dir: &Path) {
    let Ok(entries) = fs::read_dir(data_dir.join("jobs")) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            scrub_work_dir(&entry.path());
        }
    }
}

/// Removes every secret file in the work directory and returns how many
/// removals failed. A failure is logged here so the caller only counts it.
fn scrub_work_dir(work: &Path) -> usize {
    let mut failed = 0;
    if let Ok(text) = fs::read_to_string(work.join(SECRET_MANIFEST)) {
        for line in text.lines() {
            let name = line.trim();
            if safe_manifest_name(name) && !remove_secret_file(work, name) {
                failed += 1;
            }
        }
    }
    if !remove_secret_file(work, SECRET_MANIFEST) {
        failed += 1;
    }
    let Ok(entries) = fs::read_dir(work) else {
        return failed;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if is_secret_file(name) && !remove_secret_file(work, name) {
            failed += 1;
        }
    }
    failed
}

/// Removes one secret file and reports a failure the job must not hide. The
/// warning names only the directory and the file, never the content.
fn remove_secret_file(work: &Path, name: &str) -> bool {
    match fs::remove_file(work.join(name)) {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            tracing::warn!(
                directory = %work.display(),
                file = name,
                error = %err,
                "Could not remove a secret file"
            );
            false
        }
    }
}

fn safe_manifest_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name != SECRET_MANIFEST
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && !name.contains("..")
}

fn is_secret_file(name: &str) -> bool {
    SECRET_FILES
        .iter()
        .any(|base| name == *base || name.ends_with(&format!("-{base}")))
}

fn write_extra_file(work: &Path, tool: &str, extra: &Value) -> Result<String, RunnerError> {
    if tool == "ansible" {
        let name = "extra.yml".to_string();
        fs::write(work.join(&name), ansible_extra_yaml(extra))
            .map_err(|err| RunnerError::filesystem(err.to_string()))?;
        Ok(name)
    } else {
        let name = "extra.json".to_string();
        let bytes = serde_json::to_vec_pretty(extra)
            .map_err(|err| RunnerError::filesystem(err.to_string()))?;
        fs::write(work.join(&name), bytes)
            .map_err(|err| RunnerError::filesystem(err.to_string()))?;
        Ok(name)
    }
}

fn ansible_extra_yaml(value: &Value) -> String {
    let mut out = String::from("---\n");
    match value {
        Value::Object(map) => {
            let mut tasks: Vec<YamlTask<'_>> = map
                .iter()
                .rev()
                .map(|(key, value)| YamlTask::ObjectEntry {
                    key,
                    value,
                    indent: 0,
                })
                .collect();
            write_yaml_tasks(&mut out, &mut tasks);
        }
        other => {
            write_yaml_scalar(&mut out, other);
            out.push('\n');
        }
    }
    out
}

enum YamlTask<'a> {
    ObjectEntry {
        key: &'a str,
        value: &'a Value,
        indent: usize,
    },
    ArrayEntry {
        value: &'a Value,
        indent: usize,
    },
}

fn write_yaml_tasks<'a>(out: &mut String, tasks: &mut Vec<YamlTask<'a>>) {
    while let Some(task) = tasks.pop() {
        match task {
            YamlTask::ObjectEntry { key, value, indent } => {
                write_indent(out, indent);
                out.push_str(&yaml_key(key));
                out.push(':');
                write_yaml_child(out, tasks, value, indent, true);
            }
            YamlTask::ArrayEntry { value, indent } => {
                write_indent(out, indent);
                out.push_str("- ");
                write_yaml_child(out, tasks, value, indent, false);
            }
        }
    }
}

fn write_yaml_child<'a>(
    out: &mut String,
    tasks: &mut Vec<YamlTask<'a>>,
    value: &'a Value,
    indent: usize,
    scalar_space: bool,
) {
    match value {
        Value::Object(child) if child.is_empty() => {
            if scalar_space {
                out.push(' ');
            }
            out.push_str("{}\n");
        }
        Value::Object(child) => {
            out.push('\n');
            for (key, value) in child.iter().rev() {
                tasks.push(YamlTask::ObjectEntry {
                    key,
                    value,
                    indent: indent + 2,
                });
            }
        }
        Value::Array(items) if items.is_empty() => {
            if scalar_space {
                out.push(' ');
            }
            out.push_str("[]\n");
        }
        Value::Array(items) => {
            out.push('\n');
            for value in items.iter().rev() {
                tasks.push(YamlTask::ArrayEntry {
                    value,
                    indent: indent + 2,
                });
            }
        }
        _ => {
            if scalar_space {
                out.push(' ');
            }
            write_yaml_scalar(out, value);
            out.push('\n');
        }
    }
}

fn write_yaml_scalar(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&yaml_unsafe(text)),
        Value::Array(_) | Value::Object(_) => out.push_str("null"),
    }
}

fn yaml_key(key: &str) -> String {
    if safe_ident(key) {
        key.to_string()
    } else {
        format!("'{}'", key.replace('\'', "''"))
    }
}

fn yaml_unsafe(text: &str) -> String {
    if text
        .chars()
        .any(|ch| ch == '\n' || ch == '\r' || ch.is_control())
    {
        let mut escaped = String::new();
        for ch in text.chars() {
            match ch {
                '\\' => escaped.push_str("\\\\"),
                '"' => escaped.push_str("\\\""),
                '\n' => escaped.push_str("\\n"),
                '\r' => escaped.push_str("\\r"),
                other if other.is_control() => {
                    escaped.push_str(&format!("\\u{:04x}", u32::from(other)));
                }
                other => escaped.push(other),
            }
        }
        format!("!unsafe \"{escaped}\"")
    } else {
        format!("!unsafe '{}'", text.replace('\'', "''"))
    }
}

fn write_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectPathError {
    NotDirectory,
    Denied,
    AdminsOnly,
}

impl ProjectPathError {
    pub fn api_key(self) -> &'static str {
        match self {
            Self::NotDirectory => "the_project_path_is_not_a_directory",
            Self::Denied => "the_project_path_is_not_allowed",
            Self::AdminsOnly => "path_projects_are_limited_to_administrators",
        }
    }

    pub fn job_text(self) -> &'static str {
        match self {
            Self::NotDirectory => "The project path is not a directory.",
            Self::Denied => "The project path is not allowed.",
            Self::AdminsOnly => "Path projects are limited to administrators.",
        }
    }
}

enum PathState {
    Ready(PathBuf),
    Missing,
}

pub fn authorize_project_source(
    source_type: &str,
    source: &str,
    data_dir: &Path,
    roots: &[PathBuf],
    is_admin: bool,
) -> Result<(), ProjectPathError> {
    let path = match source_type {
        "path" => PathBuf::from(source),
        "git" => file_url_path(source).ok_or(ProjectPathError::Denied)?,
        _ => return Err(ProjectPathError::Denied),
    };
    match assess_path(&path, data_dir)? {
        PathState::Missing => {
            if source_type == "path" {
                Err(ProjectPathError::NotDirectory)
            } else if is_admin {
                Ok(())
            } else {
                Err(ProjectPathError::AdminsOnly)
            }
        }
        PathState::Ready(canonical) => {
            if is_admin || within_roots(&canonical, roots) {
                Ok(())
            } else {
                Err(ProjectPathError::AdminsOnly)
            }
        }
    }
}

pub(crate) fn stored_directory(
    path: &Path,
    data_dir: &Path,
    roots: &[PathBuf],
) -> Result<PathBuf, RunnerError> {
    match assess_path(path, data_dir) {
        Ok(PathState::Ready(canonical)) => {
            if within_roots(&canonical, roots) {
                Ok(canonical)
            } else {
                Err(RunnerError::project("the_project_path_is_not_allowed"))
            }
        }
        Ok(PathState::Missing) => Err(RunnerError::project("the_project_path_is_not_a_directory")),
        Err(err) => Err(RunnerError::project(err.api_key())),
    }
}

fn file_clone_allowed(url: &str, data_dir: &Path, roots: &[PathBuf]) -> Result<bool, RunnerError> {
    let Some(path) = file_url_path(url) else {
        if url.starts_with("file://") {
            return Err(RunnerError::project("the_project_path_is_not_allowed"));
        }
        return Ok(false);
    };
    match assess_path(&path, data_dir) {
        Ok(PathState::Ready(canonical)) => {
            if within_roots(&canonical, roots) {
                Ok(true)
            } else {
                Err(RunnerError::project("the_project_path_is_not_allowed"))
            }
        }
        Ok(PathState::Missing) => Err(RunnerError::project("the_project_path_is_not_allowed")),
        Err(err) => Err(RunnerError::project(err.api_key())),
    }
}

fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let path = if let Some(after) = rest.strip_prefix("localhost/") {
        format!("/{after}")
    } else if rest == "localhost" {
        "/".to_string()
    } else {
        format!("/{}", rest.strip_prefix('/')?)
    };
    let decoded = percent_decode(&path);
    if decoded.contains('\0') {
        return None;
    }
    Some(PathBuf::from(decoded))
}

fn assess_path(path: &Path, data_dir: &Path) -> Result<PathState, ProjectPathError> {
    let lexical = lexical_normal(path);
    if is_sensitive(&lexical) || relates_to_data(&lexical, data_dir) {
        return Err(ProjectPathError::Denied);
    }
    match std::fs::canonicalize(path) {
        Ok(canonical) => {
            if is_sensitive(&canonical) || relates_to_data(&canonical, data_dir) {
                return Err(ProjectPathError::Denied);
            }
            if !canonical.is_dir() {
                return Err(ProjectPathError::NotDirectory);
            }
            Ok(PathState::Ready(canonical))
        }
        Err(_) => Ok(PathState::Missing),
    }
}

fn within_roots(canonical: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| {
        let Ok(root) = std::fs::canonicalize(root) else {
            return false;
        };
        canonical.starts_with(&root)
    })
}

fn relates_to_data(path: &Path, data_dir: &Path) -> bool {
    let data = data_path(data_dir);
    path == data || path.starts_with(&data) || data.starts_with(path)
}

fn data_path(data_dir: &Path) -> PathBuf {
    std::fs::canonicalize(data_dir).unwrap_or_else(|_| {
        std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
    })
}

fn covers_data_dir(host: &Path, data_dir: &Path) -> bool {
    let host = std::fs::canonicalize(host).unwrap_or_else(|_| host.to_path_buf());
    let data = data_path(data_dir);
    host == data || data.starts_with(&host)
}

fn is_sensitive(path: &Path) -> bool {
    if path == Path::new("/") {
        return true;
    }
    const DENY: &[&str] = &[
        "/etc", "/proc", "/sys", "/dev", "/run", "/boot", "/root", "/var/run",
    ];
    DENY.iter().any(|item| {
        let item = Path::new(item);
        path == item || path.starts_with(item)
    })
}

fn lexical_normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            if let (Some(&high), Some(&low)) = (bytes.get(index + 1), bytes.get(index + 2)) {
                if let (Some(high), Some(low)) = (hex_digit(high), hex_digit(low)) {
                    out.push(high * 16 + low);
                    index += 3;
                    continue;
                }
            }
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub async fn head_commit(path: &Path) -> Option<String> {
    rev_parse(path, &["--short", "HEAD"]).await
}

pub async fn head_commit_full(path: &Path) -> Option<String> {
    rev_parse(path, &["HEAD"]).await
}

async fn rev_parse(path: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-c")
        .arg(safe_directory(path))
        .arg("-C")
        .arg(path)
        .arg("rev-parse")
        .args(args)
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if commit.is_empty() {
        None
    } else {
        Some(commit)
    }
}

fn store_project_commit(state: &Shared, job_id: &str, commit: &str) {
    let db = state.store();
    let Ok(Some(job)) = db.job(job_id) else {
        return;
    };
    let mut parameters = db::json_object(&job.parameters);
    let Some(map) = parameters.as_object_mut() else {
        return;
    };
    let short = commit.chars().take(7).collect::<String>();
    map.insert("project_commit".into(), Value::String(short));
    map.insert(
        "project_commit_full".into(),
        Value::String(commit.to_string()),
    );
    if let Ok(raw) = serde_json::to_string(&parameters) {
        if let Err(err) = db.set_job_parameters(job_id, &raw) {
            tracing::warn!(job_id, error = %err, "Could not record the project commit");
        }
    }
}

/// Updates or opens the project tree. For a git project the caller holds the
/// per-project checkout lock until it has finished copying.
pub async fn materialize_project(
    project: &Project,
    data_dir: &Path,
    proxy: &ProxySettings,
    update: bool,
    roots: &[PathBuf],
    credential: Option<&Value>,
) -> Result<PathBuf, RunnerError> {
    match project.source_type.as_str() {
        "path" => {
            let path = PathBuf::from(&project.source);
            stored_directory(&path, data_dir, roots)
        }
        "git" => {
            if !valid_git(&project.source) {
                return Err(RunnerError::project("the_git_address_is_invalid"));
            }
            let dest = data_dir.join("checkouts").join(&project.id);
            if !update {
                return if dest.join(".git").is_dir() {
                    Ok(dest)
                } else {
                    Err(RunnerError::project("sync_the_git_project_first"))
                };
            }
            let allow_file = file_clone_allowed(&project.source, data_dir, roots)?;
            let auth = match credential {
                Some(secret) => git_auth_material(secret, &project.source)?,
                None => None,
            };
            git_sync(
                &project.source,
                &project.revision,
                &dest,
                proxy,
                allow_file,
                auth.as_ref(),
            )
            .await?;
            Ok(dest)
        }
        other => Err(RunnerError::project(crate::error::message(
            "project.unknown_source",
            &[("source", other)],
        ))),
    }
}

pub fn project_credential_secret(
    state: &Shared,
    project: &Project,
) -> Result<Option<Value>, RunnerError> {
    let Some(id) = project.credential_id.as_deref() else {
        return Ok(None);
    };
    let credential = {
        let store = state.store();
        store
            .credential(id)
            .map_err(|err| RunnerError::internal(err.to_string()))?
            .ok_or_else(|| RunnerError::credentials("Source control credential is missing."))?
    };
    if credential.kind != "scm" {
        return Err(RunnerError::credentials(
            "The credential is not a source control credential.",
        ));
    }
    if credential.disabled {
        return Err(RunnerError::credentials(
            "The source control credential is disabled.",
        ));
    }
    if credential.team_id != project.team_id {
        return Err(RunnerError::credentials(
            "The credential belongs to another team.",
        ));
    }
    let plain = state
        .decrypt(&credential.secret_blob)
        .map_err(|_| RunnerError::credentials("Credentials cannot be read."))?;
    serde_json::from_str(&plain)
        .map(Some)
        .map_err(|_| RunnerError::credentials("Credentials are not JSON."))
}

pub(crate) fn git_address_has_credentials(url: &str) -> bool {
    let Some(scheme_end) = url.find("://") else {
        return false;
    };
    let rest = &url[scheme_end + 3..];
    let Some(at) = rest.find('@') else {
        return false;
    };
    let userinfo = &rest[..at];
    if userinfo.is_empty() || userinfo.contains('/') {
        return false;
    }
    let scheme = url[..scheme_end].to_ascii_lowercase();
    userinfo.contains(':') || scheme.starts_with("http")
}

pub(crate) fn mask_git_url(url: &str) -> String {
    if !git_address_has_credentials(url) {
        return url.to_string();
    }
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[scheme_end + 3..];
    let Some(at) = rest.find('@') else {
        return url.to_string();
    };
    format!("{}://[redacted]@{}", &url[..scheme_end], &rest[at + 1..])
}

pub fn valid_git(url: &str) -> bool {
    let scheme = url.starts_with("https://")
        || url.starts_with("http://")
        || url.starts_with("ssh://")
        || url.starts_with("git@")
        || url.starts_with("file://");
    scheme
        && url.len() < 500
        && !url.contains("..")
        && !url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
}

pub fn valid_revision(revision: &str) -> bool {
    revision.is_empty()
        || (revision.len() <= 200
            && !revision.starts_with('-')
            && revision
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-')))
}

struct GitAuth {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

impl GitAuth {
    fn apply(&self, cmd: &mut Command) {
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
    }
}

impl Drop for GitAuth {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn auth_text<'a>(secret: &'a Value, key: &str) -> &'a str {
    secret
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
}

fn default_git_username(url: &str) -> &'static str {
    if url.to_ascii_lowercase().contains("github") {
        "x-access-token"
    } else {
        "oauth2"
    }
}

fn private_temp_dir() -> Result<PathBuf, RunnerError> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("koreograf-git-{}-{nanos}", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&dir)
        .map_err(|err| RunnerError::filesystem(err.to_string()))?;
    Ok(dir)
}

fn link_askpass(path: &Path) -> Result<(), RunnerError> {
    let exe = std::env::current_exe().map_err(|err| RunnerError::filesystem(err.to_string()))?;
    std::os::unix::fs::symlink(exe, path).map_err(|err| RunnerError::filesystem(err.to_string()))
}

fn git_auth_material(secret: &Value, url: &str) -> Result<Option<GitAuth>, RunnerError> {
    let username = auth_text(secret, "username");
    let password = auth_text(secret, "password");
    let key = auth_text(secret, "private_key");
    let passphrase = auth_text(secret, "passphrase");
    if password.is_empty() && key.is_empty() {
        return Ok(None);
    }
    let dir = private_temp_dir()?;
    let built = build_git_auth_env(&dir, username, password, key, passphrase, url);
    match built {
        Ok(env) => Ok(Some(GitAuth { dir, env })),
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            Err(err)
        }
    }
}

fn build_git_auth_env(
    dir: &Path,
    username: &str,
    password: &str,
    key: &str,
    passphrase: &str,
    url: &str,
) -> Result<Vec<(String, String)>, RunnerError> {
    let mut env = Vec::new();
    if !password.is_empty() {
        let password_file = dir.join("git.pass");
        write_secret(&password_file, password)?;
        let askpass = dir.join("git-askpass");
        link_askpass(&askpass)?;
        env.push(("GIT_ASKPASS".into(), askpass.display().to_string()));
        env.push((
            "KOREOGRAF_GIT_PASSWORD_FILE".into(),
            password_file.display().to_string(),
        ));
        env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
        env.push((
            "KOREOGRAF_GIT_USERNAME".into(),
            if username.is_empty() {
                default_git_username(url).to_string()
            } else {
                username.to_string()
            },
        ));
    }
    if !key.is_empty() {
        let key_file = dir.join("git_key");
        write_secret(&key_file, key)?;
        let ssh = dir.join("git-ssh");
        link_askpass(&ssh)?;
        env.push(("GIT_SSH".into(), ssh.display().to_string()));
        env.push(("GIT_SSH_VARIANT".into(), "ssh".into()));
        env.push((
            "KOREOGRAF_GIT_SSH_KEY".into(),
            key_file.display().to_string(),
        ));
        if !passphrase.is_empty() {
            let passphrase_file = dir.join("key.pass");
            write_secret(&passphrase_file, passphrase)?;
            let askpass = dir.join("ssh-askpass");
            link_askpass(&askpass)?;
            env.push(("SSH_ASKPASS".into(), askpass.display().to_string()));
            env.push((
                "KOREOGRAF_SSH_ASKPASS_FILE".into(),
                passphrase_file.display().to_string(),
            ));
            env.push(("SSH_ASKPASS_REQUIRE".into(), "force".into()));
            env.push(("DISPLAY".into(), ":0".into()));
        }
    }
    Ok(env)
}

fn discard_after_cancel(
    state: &Shared,
    job_id: &str,
    stream: &str,
    kept: &mut OutputTail,
    queue: &mut OutputQueue,
    discarded: &mut bool,
) {
    if *discarded {
        return;
    }
    *discarded = true;
    flush_tail(state, job_id, stream, kept, queue);
    queue.flush(state.store(), job_id);
    log(
        state,
        job_id,
        "system",
        "Further output is discarded because the job was canceled.",
    );
}

fn safe_directory(path: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    format!("safe.directory={}", path.display())
}

fn git_cmd(
    proxy: &ProxySettings,
    allow_file: bool,
    auth: Option<&GitAuth>,
    checkout: Option<&Path>,
) -> Command {
    let mut cmd = Command::new("git");
    if allow_file {
        cmd.arg("-c").arg("protocol.file.allow=always");
    }
    if let Some(path) = checkout {
        cmd.arg("-c").arg(safe_directory(path));
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(auth) = auth {
        auth.apply(&mut cmd);
    }
    proxy.apply_command(&mut cmd);
    cmd
}

fn git_error_key(text: &str) -> Option<&'static str> {
    if text.to_ascii_lowercase().contains("dubious ownership") {
        Some("the_git_checkout_is_owned_by_another_user")
    } else {
        None
    }
}

fn git_text(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let start = lines.len().saturating_sub(12);
    let mut joined = lines.get(start..).unwrap_or_default().join("\n");
    if joined.chars().count() > 900 {
        let skip = joined.chars().count() - 900;
        joined = joined.chars().skip(skip).collect();
    }
    if joined.is_empty() {
        format!("Git failed with status {}.", output.status)
    } else if let Some(key) = git_error_key(&joined) {
        key.into()
    } else {
        format!("Git:\n{}", mask_pull_credentials(&joined))
    }
}

async fn git_run(mut cmd: Command) -> Result<(), RunnerError> {
    let finished = tokio::time::timeout(Duration::from_secs(120), cmd.output()).await;
    let output = match finished {
        Ok(result) => result.map_err(|err| RunnerError::project(format!("git: {err}")))?,
        Err(_) => {
            return Err(RunnerError::timeout(
                "git_exceeded_the_120_second_time_limit",
            ));
        }
    };
    if output.status.success() {
        Ok(())
    } else {
        Err(RunnerError::project(git_text(&output)))
    }
}

fn missing_revision(err: impl std::fmt::Display) -> bool {
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("not found")
        || lower.contains("nicht gefunden")
        || lower.contains("remote branch")
        || lower.contains("couldn't find remote ref")
        || lower.contains("konnte den remote-verweis")
}

async fn git_clone(
    url: &str,
    revision: &str,
    dest: &Path,
    proxy: &ProxySettings,
    allow_file: bool,
    auth: Option<&GitAuth>,
) -> Result<(), RunnerError> {
    let mut cmd = git_cmd(proxy, allow_file, auth, None);
    cmd.arg("clone").arg("--depth").arg("1");
    if !revision.is_empty() {
        cmd.arg("--branch").arg(revision);
    }
    cmd.arg("--").arg(url).arg(dest);
    git_run(cmd).await
}

async fn git_checkout(
    revision: &str,
    dest: &Path,
    proxy: &ProxySettings,
    allow_file: bool,
    auth: Option<&GitAuth>,
) -> Result<(), RunnerError> {
    let mut fetch = git_cmd(proxy, allow_file, auth, Some(dest));
    fetch
        .arg("-C")
        .arg(dest)
        .args(["fetch", "--depth", "1", "origin"])
        .arg(revision);
    git_run(fetch).await?;
    let mut checkout = git_cmd(proxy, allow_file, auth, Some(dest));
    checkout
        .arg("-C")
        .arg(dest)
        .args(["checkout", "--detach", "FETCH_HEAD"]);
    git_run(checkout).await
}

async fn git_update(
    revision: &str,
    dest: &Path,
    proxy: &ProxySettings,
    allow_file: bool,
    auth: Option<&GitAuth>,
) -> Result<(), RunnerError> {
    if revision.is_empty() {
        let mut cmd = git_cmd(proxy, allow_file, auth, Some(dest));
        cmd.arg("-C").arg(dest).args(["pull", "--ff-only"]);
        return git_run(cmd).await;
    }
    git_checkout(revision, dest, proxy, allow_file, auth).await
}

async fn git_sync(
    url: &str,
    revision: &str,
    dest: &Path,
    proxy: &ProxySettings,
    allow_file: bool,
    auth: Option<&GitAuth>,
) -> Result<(), RunnerError> {
    if !valid_revision(revision) {
        return Err(RunnerError::project("revision_is_invalid"));
    }
    if dest.exists() && !dest.join(".git").is_dir() {
        fs::remove_dir_all(dest).map_err(|err| {
            RunnerError::filesystem(format!("Incomplete checkout cannot be removed: {err}"))
        })?;
    }
    if dest.join(".git").is_dir() {
        return git_update(revision, dest, proxy, allow_file, auth).await;
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|err| RunnerError::filesystem(err.to_string()))?;
    }
    match git_clone(url, revision, dest, proxy, allow_file, auth).await {
        Ok(()) => Ok(()),
        Err(err) if !revision.is_empty() && missing_revision(&err) => {
            if dest.exists() {
                fs::remove_dir_all(dest)
                    .map_err(|remove| RunnerError::filesystem(remove.to_string()))?;
            }
            git_clone(url, "", dest, proxy, allow_file, auth).await?;
            git_checkout(revision, dest, proxy, allow_file, auth).await
        }
        Err(err) => {
            if dest.exists() {
                let _ = fs::remove_dir_all(dest);
            }
            Err(err)
        }
    }
}

fn copy_tree(src: &Path, dst: &Path) -> Result<(), RunnerError> {
    let mut files = 0u32;
    let mut bytes = 0u64;
    let mut entries = 0usize;
    let mut pending = vec![(src.to_path_buf(), dst.to_path_buf(), 0usize)];
    while let Some((src, dst, depth)) = pending.pop() {
        if depth > MAX_TREE_DEPTH {
            return Err(RunnerError::project(format!(
                "Project tree is deeper than {MAX_TREE_DEPTH} levels."
            )));
        }
        fs::create_dir_all(&dst).map_err(|e| RunnerError::filesystem(e.to_string()))?;
        for entry in fs::read_dir(&src).map_err(|e| RunnerError::filesystem(e.to_string()))? {
            let entry = entry.map_err(|e| RunnerError::filesystem(e.to_string()))?;
            entries += 1;
            if entries > MAX_TREE_ENTRIES {
                return Err(RunnerError::project(format!(
                    "Project tree has more than {MAX_TREE_ENTRIES} entries."
                )));
            }
            let name = entry.file_name();
            let label = name.to_string_lossy();
            if label == ".git" || label == ".terraform" || label == "target" {
                continue;
            }
            let kind = entry
                .file_type()
                .map_err(|e| RunnerError::filesystem(e.to_string()))?;
            let to = dst.join(&name);
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                pending.push((entry.path(), to, depth + 1));
                continue;
            }
            files += 1;
            let len = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            bytes += len;
            if files > MAX_FILES || bytes > MAX_BYTES {
                return Err(RunnerError::project(
                    "Project is too large for a run (limit 4000 files or 200 MB).",
                ));
            }
            fs::copy(entry.path(), &to).map_err(|e| RunnerError::filesystem(e.to_string()))?;
        }
    }
    Ok(())
}

struct ContainerRun<'a> {
    bin: &'a str,
    environment: &'a Environment,
    work: &'a Path,
    stage: &'a Path,
    cache: &'a Path,
    env: &'a [(String, String)],
    timeout_secs: u64,
    output_lines: u64,
    /// Host directory for this template only. Absent for every other tool.
    tofu_state: Option<&'a Path>,
    /// Host directory and guest path for the Ansible fact cache.
    fact_cache: Option<(&'a Path, &'a str)>,
    template_id: &'a str,
    /// Work and data directories to scrub from OpenTofu events.
    tofu_scrub: Option<Vec<String>>,
}

fn container_mounts(
    stage: &Path,
    work: &Path,
    cache: &Path,
    tofu_state: Option<&Path>,
    fact_cache: Option<(&Path, &str)>,
    template_id: &str,
) -> Vec<(String, String, bool)> {
    let mut mounts = vec![
        (stage.display().to_string(), "/runner/project".into(), true),
        (work.display().to_string(), "/runner/work".into(), false),
        (
            cache.join("collections").display().to_string(),
            "/cache/collections".into(),
            false,
        ),
        (
            cache.join("roles").display().to_string(),
            "/cache/roles".into(),
            false,
        ),
        (
            cache.join("tofu").display().to_string(),
            "/cache/tofu".into(),
            false,
        ),
    ];
    if let Some(state) = tofu_state {
        mounts.push((
            state.display().to_string(),
            format!("/cache/tofu-state/{template_id}"),
            false,
        ));
    }
    if let Some((dir, guest)) = fact_cache {
        mounts.push((dir.display().to_string(), guest.to_string(), false));
    }
    mounts
}

#[derive(Debug)]
struct DaemonLayout {
    /// Path the daemon uses for the data directory. Absent on a host install.
    host_data: Option<PathBuf>,
    /// True when the path was configured and not confirmed by inspect.
    probe: bool,
}

fn layout_decision(
    configured: Option<&Path>,
    detected: Option<&Path>,
    in_container: bool,
) -> Result<DaemonLayout, RunnerError> {
    match (configured, detected) {
        (Some(configured), Some(detected)) if !same_dir(configured, detected) => {
            tracing::warn!(
                configured = %configured.display(),
                detected = %detected.display(),
                "KOREOGRAF_DATA_HOST is not the data directory the container daemon mounted"
            );
            Err(RunnerError::runtime(
                "KOREOGRAF_DATA_HOST is not the data directory the container daemon mounted. The job was not started. See the server log for both paths.",
            ))
        }
        (_, Some(detected)) => Ok(DaemonLayout {
            host_data: Some(detected.to_path_buf()),
            probe: false,
        }),
        (Some(configured), None) => Ok(DaemonLayout {
            host_data: Some(configured.to_path_buf()),
            probe: true,
        }),
        (None, None) if in_container => Err(RunnerError::runtime(
            "The container daemon cannot see the data directory. Set KOREOGRAF_DATA_HOST to the host path of that directory. The job was not started. See the server log for details.",
        )),
        (None, None) => Ok(DaemonLayout {
            host_data: None,
            probe: false,
        }),
    }
}

fn same_dir(left: &Path, right: &Path) -> bool {
    lexical_normal(left) == lexical_normal(right)
}

fn check_mount_token(path: &str) -> Result<(), RunnerError> {
    if path.contains(',') {
        tracing::warn!(path = %path, "A mount path contains a comma");
        return Err(RunnerError::runtime(
            "A mount path contains a comma and cannot be passed to the container daemon. The job was not started. See the server log for the path.",
        ));
    }
    Ok(())
}

fn require_visible_sources(mounts: &[(String, String, bool)]) -> Result<(), RunnerError> {
    for (host, guest, _) in mounts {
        check_mount_token(host)?;
        check_mount_token(guest)?;
        if !Path::new(host).exists() {
            tracing::warn!(source = %host, target = %guest, "The container daemon cannot see a mount source");
            return Err(RunnerError::runtime(format!(
                "The container daemon cannot see the source for {guest}. The job was not started. See the server log for the host path."
            )));
        }
    }
    Ok(())
}

fn translate_mounts(
    mounts: &[(String, String, bool)],
    data_dir: &Path,
    host_data: &Path,
) -> Result<Vec<(String, String, bool)>, RunnerError> {
    let data = data_path(data_dir);
    let host_data = lexical_normal(host_data);
    let mut out = Vec::with_capacity(mounts.len());
    for (host, guest, readonly) in mounts {
        check_mount_token(host)?;
        check_mount_token(guest)?;
        let source = fs::canonicalize(host).map_err(|_| {
            tracing::warn!(source = %host, target = %guest, "The container daemon cannot see a mount source");
            RunnerError::runtime(format!(
                "The container daemon cannot see the source for {guest}. The job was not started. See the server log for the host path."
            ))
        })?;
        let relative = source.strip_prefix(&data).map_err(|_| {
            tracing::warn!(
                source = %host,
                target = %guest,
                data = %data.display(),
                "A mount source is outside the data directory"
            );
            RunnerError::runtime(format!(
                "The container daemon cannot see the source for {guest}. The job was not started. See the server log for the host path."
            ))
        })?;
        let daemon = lexical_normal(&host_data.join(relative));
        let daemon_text = daemon.display().to_string();
        check_mount_token(&daemon_text)?;
        out.push((daemon_text, guest.clone(), *readonly));
    }
    Ok(out)
}

fn container_id_from_text(mountinfo: &str, cgroup: &str) -> Option<String> {
    hex_id_after(mountinfo, "/containers/")
        .or_else(|| hex_id_after(cgroup, "docker-"))
        .or_else(|| hex_id_after(cgroup, "/docker/"))
        .or_else(|| hex_id_after(cgroup, "libpod-"))
}

fn hex_id_after(text: &str, marker: &str) -> Option<String> {
    let mut rest = text;
    while let Some(index) = rest.find(marker) {
        let after = &rest[index + marker.len()..];
        let id: String = after
            .chars()
            .take_while(|ch| ch.is_ascii_hexdigit())
            .collect();
        if id.len() >= 64 {
            return Some(id[..64].to_string());
        }
        if after.is_empty() {
            break;
        }
        rest = &after[id.len().min(after.len())..];
        if rest.is_empty() {
            break;
        }
    }
    None
}

fn own_container_id() -> Option<String> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let cgroup = fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    container_id_from_text(&mountinfo, &cgroup)
}

fn process_in_container() -> bool {
    Path::new("/.dockerenv").exists()
        || Path::new("/run/.containerenv").exists()
        || own_container_id().is_some()
}

fn relative_to_dest(data_dir: &Path, dest: &Path) -> Option<PathBuf> {
    let dest = lexical_normal(dest);
    let lexical = lexical_normal(data_dir);
    if lexical == dest || lexical.starts_with(&dest) {
        return lexical.strip_prefix(&dest).ok().map(Path::to_path_buf);
    }
    let canonical = data_path(data_dir);
    if canonical == dest || canonical.starts_with(&dest) {
        return canonical.strip_prefix(&dest).ok().map(Path::to_path_buf);
    }
    None
}

fn inspect_data_root(json: &Value, data_dir: &Path) -> Option<PathBuf> {
    let node = json
        .as_array()
        .and_then(|items| items.first())
        .unwrap_or(json);
    let mounts = node
        .get("Mounts")
        .or_else(|| node.get("mounts"))?
        .as_array()?;
    let mut best: Option<(usize, PathBuf)> = None;
    for mount in mounts {
        let Some(dest) = mount
            .get("Destination")
            .or_else(|| mount.get("destination"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(source) = mount
            .get("Source")
            .or_else(|| mount.get("source"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(relative) = relative_to_dest(data_dir, Path::new(dest)) else {
            continue;
        };
        let len = lexical_normal(Path::new(dest)).components().count();
        if best.as_ref().is_some_and(|(best_len, _)| len <= *best_len) {
            continue;
        }
        best = Some((len, lexical_normal(&Path::new(source).join(relative))));
    }
    best.map(|(_, path)| path)
}

async fn detected_data_root(bin: &str, data_dir: &Path) -> Option<PathBuf> {
    let id = own_container_id()?;
    let mut cmd = Command::new(bin);
    cmd.args(["inspect", "--type", "container", &id])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(STOP_COMMAND_TIMEOUT, cmd.output()).await else {
        return None;
    };
    if !output.status.success() {
        return None;
    }
    let json: Value = serde_json::from_slice(&output.stdout).ok()?;
    inspect_data_root(&json, data_dir)
}

async fn resolve_daemon_layout(
    bin: &str,
    data_dir: &Path,
    configured: Option<&Path>,
) -> Result<DaemonLayout, RunnerError> {
    let detected = detected_data_root(bin, data_dir).await;
    layout_decision(configured, detected.as_deref(), process_in_container())
}

fn probe_script(mounts: &[(String, String, bool)]) -> String {
    let mut parts = Vec::with_capacity(mounts.len());
    for (index, (_, guest, _)) in mounts.iter().enumerate() {
        if guest == "/runner/work" {
            parts.push(format!("test -f /mnt{index}/wrapper.sh"));
        } else if guest == "/etc/passwd" {
            // A file. `test -d` would reject the private passwd and stop the job.
            parts.push(format!("test -f /mnt{index}"));
        } else {
            parts.push(format!("test -d /mnt{index}"));
        }
    }
    parts.join(" && ")
}

fn last_stderr_line(stderr: &str) -> String {
    stderr
        .split(['\n', '\r'])
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_control())
        .take(180)
        .collect()
}

fn mount_check_error(stderr: &str) -> String {
    let detail = last_stderr_line(stderr);
    if !detail.is_empty() {
        tracing::warn!(detail = %detail, "The container daemon could not see the job directory");
    }
    "The container daemon cannot see the job directory. The job was not started. See the server log for the daemon message.".into()
}

/// The daemon reports a missing entrypoint only after it has accepted the
/// mounts. That is not an invisible directory. Match the shell name itself,
/// not a path that merely ends in `.sh`.
fn shell_is_missing(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    let missing = lower.contains("not found") || lower.contains("no such file");
    if !missing {
        return false;
    }
    [
        "exec: \"sh\"",
        "exec: \"/bin/sh\"",
        "exec: \"/usr/bin/sh\"",
        "executable file `sh`",
        "executable file \"sh\"",
        "executable file '/bin/sh'",
        "executable file `/bin/sh`",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

async fn remove_probe_container(bin: &str, name: &str) {
    let _ = tokio::time::timeout(
        STOP_COMMAND_TIMEOUT,
        Command::new(bin)
            .args(["rm", "-f", name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await;
}

async fn probe_daemon_dirs(
    bin: &str,
    image: &str,
    job_id: &str,
    mounts: &[(String, String, bool)],
) -> Result<(), RunnerError> {
    if mounts.is_empty() {
        return Ok(());
    }
    let name = format!("koreograf-mount-{job_id}");
    remove_probe_container(bin, &name).await;
    let mut args = vec![
        "run".to_string(),
        "--rm".into(),
        "--name".into(),
        name.clone(),
        "--network".into(),
        "none".into(),
        "--entrypoint".into(),
        "sh".into(),
    ];
    for (index, (host, _, _)) in mounts.iter().enumerate() {
        check_mount_token(host)?;
        args.push("--mount".into());
        args.push(format!(
            "type=bind,source={host},target=/mnt{index},readonly"
        ));
    }
    args.push(image.to_string());
    args.push("-c".into());
    args.push(probe_script(mounts));
    let mut cmd = Command::new(bin);
    cmd.args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd.process_group(0);
    let output = match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => {
            remove_probe_container(bin, &name).await;
            return Err(RunnerError::runtime(format!(
                "The mount check could not be started ({err}). The job was not started."
            )));
        }
        Err(_) => {
            remove_probe_container(bin, &name).await;
            return Err(RunnerError::runtime(
                "The container daemon did not answer the mount check. The job was not started.",
            ));
        }
    };
    remove_probe_container(bin, &name).await;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if shell_is_missing(&stderr) {
        return Ok(());
    }
    Err(RunnerError::runtime(mount_check_error(&stderr)))
}

async fn run_container(
    state: &Shared,
    job_id: &str,
    run: ContainerRun<'_>,
) -> Result<i32, RunnerError> {
    ensure_image(
        run.bin,
        &run.environment.image,
        &run.environment.pull_policy,
    )
    .await?;
    write_env_file(&run.work.join("container.env"), run.env)?;
    let spec = run.spec(state, job_id).await?;
    log(
        state,
        job_id,
        "system",
        &format!(
            "Execution Environment {} ({bin}), Pull-Policy {}.",
            run.environment.image,
            run.environment.pull_policy,
            bin = run.bin
        ),
    );
    let argv = container_argv(&spec);
    let mut cmd = Command::new(run.bin);
    cmd.args(&argv)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd.process_group(0);
    let child = cmd
        .spawn()
        .map_err(|e| RunnerError::runtime(format!("{} run failed: {e}", run.bin)))?;
    let pid = child.id().unwrap_or(0);
    let proc = RunningProc {
        pid,
        container: Some(spec.name.clone()),
        bin: Some(run.bin.to_string()),
    };
    remember(state, job_id, proc.clone());
    if canceled(state, job_id) {
        signal_stop(state, job_id, proc);
    }
    wait_child(
        state,
        job_id,
        child,
        run.timeout_secs,
        run.output_lines,
        run.tofu_scrub,
    )
    .await
}

impl ContainerRun<'_> {
    async fn mounts(
        &self,
        state: &Shared,
    ) -> Result<(Vec<(String, String, bool)>, String, PasswdPrep), RunnerError> {
        // `--env-file` is read by the client in this process.
        // Mount sources are paths the daemon can see.
        let mut mounts = container_mounts(
            self.stage,
            self.work,
            self.cache,
            self.tofu_state,
            self.fact_cache,
            self.template_id,
        );
        let owner = directory_user(self.work)?;
        let rootless = runtime_is_rootless(self.bin).await?;
        let user = container_run_user(&owner, rootless);
        let passwd =
            prepare_container_passwd(self.bin, &self.environment.image, self.work, &user).await?;
        if matches!(passwd, PasswdPrep::Mounted) {
            mounts.push((
                self.work.join("container.passwd").display().to_string(),
                "/etc/passwd".into(),
                true,
            ));
        }
        for (host, _, _) in &mounts {
            if covers_data_dir(Path::new(host), &state.cfg.data_dir) {
                return Err(RunnerError::runtime(
                    "The job container cannot mount the data directory.",
                ));
            }
        }
        require_visible_sources(&mounts)?;
        Ok((mounts, user, passwd))
    }

    async fn spec(&self, state: &Shared, job_id: &str) -> Result<ContainerSpec, RunnerError> {
        let name = format!("koreograf-{}", &job_id[..8]);
        let (mut mounts, user, passwd) = self.mounts(state).await?;
        let layout = resolve_daemon_layout(
            self.bin,
            &state.cfg.data_dir,
            state.cfg.data_host.as_deref(),
        )
        .await?;
        if let Some(host_data) = &layout.host_data {
            tracing::info!(
                job_id = %job_id,
                host_data = %host_data.display(),
                "The container daemon can see the data directory"
            );
            log(
                state,
                job_id,
                "system",
                "The container daemon can see the data directory.",
            );
            mounts = translate_mounts(&mounts, &state.cfg.data_dir, host_data)?;
        }
        if layout.probe {
            probe_daemon_dirs(self.bin, &self.environment.image, job_id, &mounts).await?;
        }
        log(
            state,
            job_id,
            "system",
            &format!("The job container runs as {user}."),
        );
        log_passwd_prep(state, job_id, &passwd);
        Ok(ContainerSpec {
            image: self.environment.image.clone(),
            name,
            mounts,
            env_file: self.work.join("container.env").display().to_string(),
            user,
            network: self.environment.network.clone(),
            command: vec!["/runner/work/wrapper.sh".into()],
        })
    }
}

fn log_passwd_prep(state: &Shared, job_id: &str, passwd: &PasswdPrep) {
    match passwd {
        PasswdPrep::Mounted => log(
            state,
            job_id,
            "system",
            "The image passwd has no entry for this uid. A private copy is mounted at /etc/passwd.",
        ),
        PasswdPrep::Unreadable(err) => log(
            state,
            job_id,
            "system",
            &format!(
                "The image passwd could not be extended ({err}). SSH can fail with 'No user exists for uid'."
            ),
        ),
        PasswdPrep::Skip => {}
    }
}

fn write_env_file(path: &Path, env: &[(String, String)]) -> Result<(), RunnerError> {
    let mut body = String::new();
    for (key, value) in env {
        if value.contains('\n') {
            return Err(RunnerError::runtime(format!(
                "Variable {key} cannot be passed to the container."
            )));
        }
        body.push_str(key);
        body.push('=');
        body.push_str(value);
        body.push('\n');
    }
    // Cloud tokens sit in this file. Mode 0600 matches the other secret files.
    write_secret(path, &body)
}

async fn ensure_image(bin: &str, image: &str, policy: &str) -> Result<(), RunnerError> {
    match policy {
        "never" => Ok(()),
        "always" => pull_image(bin, image).await,
        _ => {
            if image_present(bin, image).await {
                Ok(())
            } else {
                pull_image(bin, image).await
            }
        }
    }
}

async fn image_present(bin: &str, image: &str) -> bool {
    Command::new(bin)
        .args(["image", "inspect", image])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|status| status.success())
        .unwrap_or(false)
}

async fn pull_image(bin: &str, image: &str) -> Result<(), RunnerError> {
    let mut cmd = Command::new(bin);
    cmd.args(["pull", image])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| RunnerError::runtime(format!("Image pull: {e}")))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| RunnerError::runtime("Image pull: stderr is missing"))?;
    // Read stderr while the process runs. An unread pipe fills and stalls the pull.
    let (status, tail) = tokio::join!(child.wait(), read_stderr_tail(stderr, PULL_STDERR_TAIL));
    let status = status.map_err(|e| RunnerError::runtime(format!("Image pull: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(RunnerError::runtime(pull_failure(
            image,
            &String::from_utf8_lossy(&tail),
        )))
    }
}

fn pull_failure(image: &str, stderr: &str) -> String {
    let image = mask_pull_credentials(image);
    let detail = last_stderr_line(&mask_pull_credentials(stderr));
    if detail.is_empty() {
        format!("Image {image} could not be pulled.")
    } else {
        format!("Image {image} could not be pulled. {detail}")
    }
}

async fn read_stderr_tail(mut reader: impl AsyncRead + Unpin, limit: usize) -> Vec<u8> {
    let mut chunk = [0u8; 4096];
    let mut kept = Vec::new();
    let mut errors = 0u32;
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                errors = 0;
                kept.extend_from_slice(chunk.get(..n).unwrap_or_default());
                if kept.len() > limit {
                    let drop_n = kept.len() - limit;
                    kept = kept.split_off(drop_n);
                }
            }
            Err(_) => {
                // Not EOF. Keep reading so the reason stays and the pull
                // cannot block on a full pipe. Repeated errors drop the
                // reader, which closes the pipe instead of spinning.
                errors += 1;
                if errors >= PULL_STDERR_READ_ERRORS {
                    break;
                }
                tokio::task::yield_now().await;
            }
        }
    }
    kept
}

const SECRET_KEYS: &[&str] = &[
    "access_token",
    "authorization",
    "password",
    "passwd",
    "secret",
    "token",
];

fn mask_pull_credentials(line: &str) -> String {
    mask_secret_assignments(&mask_git_credentials(line))
}

/// The shared redaction used for job output sent to the assistant.
pub(crate) fn redact_secrets(text: &str) -> String {
    mask_secret_assignments(&mask_git_credentials(text))
}

fn mask_git_credentials(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(index) = rest.find('@') {
        let after = &rest[index + 1..];
        if after.starts_with("sha256:") || after.starts_with("sha512:") {
            out.push_str(&rest[..=index]);
            rest = after;
            continue;
        }
        out.push_str(&rest[..index]);
        if let Some(userinfo_len) = userinfo_len(&out) {
            out.truncate(out.len() - userinfo_len);
            out.push_str("[redacted]");
        }
        out.push('@');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn userinfo_len(out: &str) -> Option<usize> {
    let start =
        match out.rfind(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '(')) {
            Some(index) => {
                let ch = out[index..].chars().next()?;
                index + ch.len_utf8()
            }
            None => 0,
        };
    let token = &out[start..];
    let (userinfo, web) = match token.rfind("://") {
        Some(scheme) => (
            &token[scheme + 3..],
            token[..scheme].to_ascii_lowercase().starts_with("http"),
        ),
        None => (token, false),
    };
    if userinfo.is_empty() || userinfo.contains('/') || (!web && !userinfo.contains(':')) {
        return None;
    }
    Some(userinfo.len())
}

fn mask_secret_assignments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        if let Some((key_len, sep_len, value_len)) =
            secret_assignment(rest, out.chars().next_back())
        {
            out.push_str(&rest[..key_len + sep_len]);
            out.push_str("[redacted]");
            rest = &rest[key_len + sep_len + value_len..];
            continue;
        }
        let Some(ch) = rest.chars().next() else {
            break;
        };
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

fn secret_assignment(rest: &str, previous: Option<char>) -> Option<(usize, usize, usize)> {
    if previous.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        return None;
    }
    for key in SECRET_KEYS {
        if rest.len() < key.len() || !rest.is_char_boundary(key.len()) {
            continue;
        }
        if !rest[..key.len()].eq_ignore_ascii_case(key) {
            continue;
        }
        let after_key = &rest[key.len()..];
        if after_key
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            continue;
        }
        let sep = assignment_separator(after_key)?;
        let value = assignment_value_len(&after_key[sep..]);
        return Some((key.len(), sep, value));
    }
    None
}

fn assignment_separator(rest: &str) -> Option<usize> {
    let quoted = rest.starts_with('"');
    let mut n = usize::from(quoted);
    let mut body = if quoted { &rest[1..] } else { rest };
    let ws = body.len() - body.trim_start_matches([' ', '\t']).len();
    body = &body[ws..];
    n += ws;
    let sep = body.as_bytes().first().copied()?;
    if sep == b'=' || (sep == b':' && quoted) {
        body = &body[1..];
        n += 1;
        let ws = body.len() - body.trim_start_matches([' ', '\t']).len();
        body = &body[ws..];
        n += ws;
        if body.starts_with(['"', '\'']) {
            n += 1;
        }
        return Some(n);
    }
    if sep == b':' {
        return scheme_separator(body, n);
    }
    None
}

/// Unquoted `Authorization: Bearer <token>` or `Basic`. `body` starts at the colon.
fn scheme_separator(body: &str, mut n: usize) -> Option<usize> {
    n += 1;
    let mut body = &body[1..];
    let ws = body.len() - body.trim_start_matches([' ', '\t']).len();
    body = &body[ws..];
    n += ws;
    let scheme = scheme_len(body)?;
    let mut after = &body[scheme..];
    if after
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
    if ws == 0 {
        return None;
    }
    after = &after[ws..];
    n += scheme + ws;
    if assignment_value_len(after) == 0 {
        return None;
    }
    Some(n)
}

fn scheme_len(body: &str) -> Option<usize> {
    for scheme in ["bearer", "basic"] {
        if body.len() >= scheme.len()
            && body.is_char_boundary(scheme.len())
            && body[..scheme.len()].eq_ignore_ascii_case(scheme)
        {
            return Some(scheme.len());
        }
    }
    None
}

fn assignment_value_len(rest: &str) -> usize {
    rest.find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | '&' | '}' | '\\'))
        .unwrap_or(rest.len())
}

fn remember(state: &Shared, job_id: &str, proc: RunningProc) {
    if let Ok(mut procs) = state.procs.lock() {
        procs.insert(job_id.to_string(), proc);
    }
}

fn remembered(state: &Shared, job_id: &str) -> Option<RunningProc> {
    state
        .procs
        .lock()
        .ok()
        .and_then(|procs| procs.get(job_id).cloned())
}

fn forget_run(state: &Shared, job_id: &str) {
    if let Ok(mut procs) = state.procs.lock() {
        procs.remove(job_id);
    }
    if let Ok(mut canceled) = state.canceled.lock() {
        canceled.remove(job_id);
    }
}

fn canceled(state: &Shared, job_id: &str) -> bool {
    state
        .canceled
        .lock()
        .ok()
        .is_some_and(|ids| ids.contains(job_id))
}

/// Drops the in-memory cancel marker of a job that was canceled while it
/// waited for a slot and never started. The cancel path already closed its
/// observation and the stored row reads `canceled`.
pub(crate) fn forget_queued(state: &Shared, job_id: &str) {
    if let Ok(mut canceled) = state.canceled.lock() {
        canceled.remove(job_id);
    }
}

async fn wait_child(
    state: &Shared,
    job_id: &str,
    mut child: tokio::process::Child,
    timeout_secs: u64,
    output_lines: u64,
    tofu_scrub: Option<Vec<String>>,
) -> Result<i32, RunnerError> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| RunnerError::runtime("stdout is missing"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| RunnerError::runtime("stderr is missing"))?;
    let out = tokio::spawn(pump(
        state.clone(),
        job_id.to_string(),
        "stdout".to_string(),
        stdout,
        output_lines,
        tofu_scrub,
    ));
    let err = tokio::spawn(pump(
        state.clone(),
        job_id.to_string(),
        "stderr".to_string(),
        stderr,
        output_lines,
        None,
    ));
    let timeout = Duration::from_secs(timeout_secs);
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => return Err(RunnerError::runtime(format!("Process: {err}"))),
        Err(_) => {
            log(
                state,
                job_id,
                "system",
                "Time limit reached, stopping the process.",
            );
            if let Some(proc) = remembered(state, job_id) {
                if !deliver_stop(proc, true, true).await {
                    log(
                        state,
                        job_id,
                        "system",
                        "The stop signal could not be delivered.",
                    );
                }
            }
            let _ = child.start_kill();
            let _ = child.wait().await;
            let _ = out.await;
            let _ = err.await;
            return Ok(124);
        }
    };
    let _ = out.await;
    let _ = err.await;
    Ok(status.code().unwrap_or(1))
}

fn output_split(limit: u64) -> (u64, u64) {
    let tail = limit / 4;
    let head = limit.saturating_sub(tail);
    (head, tail)
}

/// Tail lines wait in memory until the stream ends. One stream, 8 MiB.
const OUTPUT_TAIL_BYTES: usize = 8 * 1024 * 1024;

struct OutputTail {
    limit: u64,
    head_limit: u64,
    tail_limit: u64,
    byte_cap: usize,
    count: u64,
    omitted: u64,
    tail_bytes: usize,
    tail: VecDeque<String>,
    flushed: bool,
}

impl OutputTail {
    fn new(limit: u64) -> Self {
        Self::with_byte_cap(limit, OUTPUT_TAIL_BYTES)
    }

    fn with_byte_cap(limit: u64, byte_cap: usize) -> Self {
        let (head_limit, tail_limit) = output_split(limit);
        Self {
            limit,
            head_limit,
            tail_limit,
            byte_cap,
            count: 0,
            omitted: 0,
            tail_bytes: 0,
            tail: VecDeque::new(),
            flushed: false,
        }
    }

    /// A line to store now. `None` means the line is held for the tail.
    fn accept(&mut self, line: String) -> Option<String> {
        self.count += 1;
        if self.count <= self.head_limit {
            return Some(line);
        }
        if self.tail_limit == 0 {
            self.omitted += 1;
            return None;
        }
        self.push_tail(line);
        None
    }

    fn push_tail(&mut self, line: String) {
        let incoming = line.len();
        while !self.tail.is_empty()
            && (self.tail.len() as u64 >= self.tail_limit
                || self.tail_bytes.saturating_add(incoming) > self.byte_cap)
        {
            let Some(old) = self.tail.pop_front() else {
                break;
            };
            self.tail_bytes = self.tail_bytes.saturating_sub(old.len());
            self.omitted += 1;
        }
        self.tail_bytes = self.tail_bytes.saturating_add(line.len());
        self.tail.push_back(line);
    }
}

async fn pump<R>(
    state: Shared,
    job_id: String,
    stream: String,
    reader: R,
    output_lines: u64,
    tofu_scrub: Option<Vec<String>>,
) where
    R: AsyncRead + Unpin,
{
    let mut lines = BufReader::new(reader);
    let mut buf = Vec::new();
    let mut kept = OutputTail::new(output_lines);
    let mut queue = OutputQueue::new();
    let mut tofu = tofu_scrub.map(tofu_events::Capture::new);
    let mut discarded = false;
    let mut flush_tick = tokio::time::interval(crate::features::jobs::output::FLUSH_AFTER);
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let read = tokio::select! {
            _ = flush_tick.tick() => {
                queue.flush(state.store(), &job_id);
                continue;
            }
            read = lines.read_until(b'\n', &mut buf) => read,
        };
        match read {
            Ok(0) => break,
            Ok(_) => {
                let line = std::mem::take(&mut buf);
                if canceled(&state, &job_id) {
                    discard_after_cancel(
                        &state,
                        &job_id,
                        &stream,
                        &mut kept,
                        &mut queue,
                        &mut discarded,
                    );
                    continue;
                }
                pump_line(
                    &state,
                    &job_id,
                    &stream,
                    &mut kept,
                    &mut queue,
                    tofu.as_mut(),
                    line,
                );
            }
            Err(_) => break,
        }
    }
    if !discarded {
        flush_tail(&state, &job_id, &stream, &mut kept, &mut queue);
    }
    queue.flush(state.store(), &job_id);
    state.flush_pending_job_output(&job_id);
}

fn pump_line(
    state: &Shared,
    job_id: &str,
    stream: &str,
    kept: &mut OutputTail,
    queue: &mut OutputQueue,
    tofu: Option<&mut tofu_events::Capture>,
    mut line: Vec<u8>,
) {
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    let line = String::from_utf8_lossy(&line).to_string();
    accept_output_line(state, job_id, stream, kept, queue, tofu, line);
    if queue.due() {
        queue.flush(state.store(), job_id);
    }
}

fn accept_output_line(
    state: &Shared,
    job_id: &str,
    stream: &str,
    kept: &mut OutputTail,
    queue: &mut OutputQueue,
    tofu: Option<&mut tofu_events::Capture>,
    raw: String,
) {
    if let Some(capture) = tofu {
        if let Some(parsed) = capture.accept(&raw) {
            for event in parsed.structured {
                queue.push(tofu_events::STREAM, &event);
            }
            for human in parsed.human {
                store_human_line(state, job_id, stream, kept, queue, human);
            }
            return;
        }
    }
    store_human_line(state, job_id, stream, kept, queue, raw);
}

fn store_human_line(
    state: &Shared,
    job_id: &str,
    stream: &str,
    kept: &mut OutputTail,
    queue: &mut OutputQueue,
    line: String,
) {
    let mut line = line;
    if line.len() > 4_000 {
        line.truncate(4_000);
        line.push('…');
    }
    note_hosts(state, job_id, stream, &line);
    if stream == "stdout" {
        state.metrics.observe(job_id, &line);
    }
    if let Some(line) = kept.accept(line) {
        queue.push(stream, &line);
    }
}

fn flush_tail(
    state: &Shared,
    job_id: &str,
    stream: &str,
    kept: &mut OutputTail,
    queue: &mut OutputQueue,
) {
    if kept.flushed {
        return;
    }
    kept.flushed = true;
    if kept.omitted > 0 {
        let kept_tail = kept.tail.len();
        log(
            state,
            job_id,
            "system",
            &format!(
                "Omitted {} lines (limit {}; kept the first {} and the last {}).",
                kept.omitted, kept.limit, kept.head_limit, kept_tail
            ),
        );
    }
    for line in kept.tail.drain(..) {
        queue.push(stream, &line);
    }
}

fn note_hosts(state: &Shared, job_id: &str, stream: &str, line: &str) {
    if !(matches!(stream, "stdout" | "stderr") && host_line(line)) {
        return;
    }
    state.output.host_line(state.store(), job_id, line);
}

fn log(state: &Shared, job_id: &str, stream: &str, line: &str) {
    if state.store().insert_event(job_id, stream, line).is_err() {
        state.note_dropped_event(job_id);
    }
    note_hosts(state, job_id, stream, line);
}

fn host_line(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("fatal:") || line.contains("ok=")
}

fn with_saved_parameters(mut template: Template, job: &db::Job) -> Template {
    let params = db::json_object(&job.parameters);
    let Some(tool) = params.get("tool").and_then(Value::as_str) else {
        return template;
    };
    if known_tool(tool) {
        template.tool = tool.to_string();
    }
    if let Some(entrypoint) = params.get("entrypoint").and_then(Value::as_str) {
        template.entrypoint = entrypoint.to_string();
    }
    if let Some(spec) = params.get("spec").filter(|value| value.is_object()) {
        template.spec = spec.to_string();
    }
    if let Some(extra) = params.get("extra_vars").filter(|value| value.is_object()) {
        template.extra_vars = extra.to_string();
    }
    template.project_id = saved_id(&params, "project_id");
    template.inventory_id = saved_id(&params, "inventory_id");
    template.credential_id = saved_id(&params, "credential_id");
    template.environment_id = saved_id(&params, "environment_id");
    if let Some(update) = params.get("update_on_launch").and_then(Value::as_bool) {
        template.update_on_launch = update;
    }
    template
}

fn saved_id(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn finish(state: &Shared, job_id: &str, success: bool) {
    let status = if success { "successful" } else { "failed" };
    state.flush_job_output(job_id);
    match state.store().finish_job(job_id, status) {
        Ok(true) => crate::features::mail::notify_job(state, job_id),
        Ok(false) => {}
        Err(err) => tracing::error!(job_id, error = %err, "Could not record the finished job"),
    }
}

fn close_observation(state: &Shared, job_id: &str) {
    let loaded = state.store().job(job_id).ok().flatten();
    let (status, labels) = match &loaded {
        Some(job) => (job.status.clone(), Some(job_labels(job))),
        None => ("failed".to_string(), None),
    };
    let meta = labels.as_ref().map(|item| JobMeta {
        job_id,
        team_id: &item.team_id,
        tool: &item.tool,
        playbook: &item.playbook,
        template: &item.template,
    });
    let hosts = state.metrics.close(job_id, &status, meta.as_ref());
    if let Some(job) = &loaded {
        if !hosts.is_empty() {
            let params = crate::db::json_object(&job.parameters);
            let inventory_id = params
                .get("inventory_id")
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty());
            if let Err(err) = state.store().insert_host_results(
                job_id,
                &job.team_id,
                inventory_id,
                &hosts,
                &crate::db::now(),
            ) {
                tracing::warn!(
                    job_id,
                    error = %err,
                    "Host history could not be stored."
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "test modules use fixed fixture indices and long arrange blocks"
    )]
    use super::*;

    #[test]
    fn auto_without_a_runtime_names_the_remedy() {
        assert!(AUTO_WITHOUT_RUNTIME.contains("Mount the Docker socket"));
        assert!(AUTO_WITHOUT_RUNTIME.contains("set the runner mode to docker to fail instead"));
    }

    #[test]
    fn the_image_names_the_missing_socket_and_the_installation_page() {
        assert!(CONTAINER_SOCKET_MISSING.contains("/var/run/docker.sock"));
        assert!(CONTAINER_SOCKET_MISSING.contains("docs/installation.md"));
        assert!(!CONTAINER_SOCKET_MISSING.contains("stays on the controller"));
    }

    #[test]
    fn the_image_has_no_local_runner() {
        assert_eq!(RunnerMode::Local.in_container(true), RunnerMode::Docker);
        assert_eq!(RunnerMode::Local.in_container(false), RunnerMode::Local);
        assert_eq!(RunnerMode::Auto.in_container(true), RunnerMode::Auto);
    }

    #[test]
    fn an_environment_fits_any_or_its_own_tool() {
        assert!(environment_fits_tool("ansible", "any"));
        assert!(environment_fits_tool("opentofu", "opentofu"));
        assert!(environment_fits_tool("shell", "shell"));
        assert!(!environment_fits_tool("ansible", "opentofu"));
        assert!(!environment_fits_tool("shell", "ansible"));
    }

    fn environment_template(environment_id: Option<&str>, no_environment: bool) -> Template {
        Template {
            id: "template".into(),
            team_id: "team".into(),
            name: "Run".into(),
            description: String::new(),
            tool: "opentofu".into(),
            project_id: None,
            inventory_id: None,
            credential_id: None,
            environment_id: environment_id.map(str::to_string),
            no_environment,
            entrypoint: "module".into(),
            extra_vars: "{}".into(),
            spec: "{}".into(),
            created_at: String::new(),
            update_on_launch: false,
            admin_saved: true,
            prompt_on_launch: false,
            prompt_fields: "[]".into(),
            group_id: None,
            fact_cache: false,
            notify_recipients: "[]".into(),
            notify_events: "failed".into(),
        }
    }

    #[test]
    fn the_fact_cache_target_is_off_unless_asked_and_stays_in_one_team_and_inventory() {
        let mut template = environment_template(None, false);
        template.tool = "ansible".into();
        template.inventory_id = Some("inventory-x".into());
        let team_a = Path::new("/data/cache/team-a");
        let team_b = Path::new("/data/cache/team-b");
        assert_eq!(fact_cache_target(&template, team_a, false).unwrap(), None);
        template.fact_cache = true;
        let target = fact_cache_target(&template, team_a, false)
            .unwrap()
            .expect("fact cache");
        assert_eq!(target.0, team_a.join("facts/inventory-x"));
        assert_eq!(target.1, target.0.display().to_string());
        let container = fact_cache_target(&template, team_a, true)
            .unwrap()
            .expect("fact cache");
        assert_eq!(container.1, "/cache/facts/inventory-x");
        assert_ne!(
            fact_cache_target(&template, team_a, false).unwrap(),
            fact_cache_target(&template, team_b, false).unwrap()
        );
        template.inventory_id = None;
        assert_eq!(fact_cache_target(&template, team_a, false).unwrap(), None);
        template.inventory_id = Some("inventory-x".into());
        template.tool = "shell".into();
        assert_eq!(fact_cache_target(&template, team_a, false).unwrap(), None);
    }

    #[test]
    fn an_own_environment_beats_the_tool_default_and_none_stays_on_the_controller() {
        let own = environment_template(Some("own"), false);
        assert_eq!(
            resolved_environment_id(&own, "default", true).as_deref(),
            Some("own")
        );
        let inherited = environment_template(None, false);
        assert_eq!(
            resolved_environment_id(&inherited, "default", true).as_deref(),
            Some("default")
        );
        let explicit = environment_template(None, true);
        assert_eq!(resolved_environment_id(&explicit, "default", true), None);
        let no_default = environment_template(None, false);
        assert_eq!(resolved_environment_id(&no_default, "", true), None);
    }

    #[test]
    fn a_controller_without_the_tool_uses_the_tool_default_instead_of_none() {
        let explicit = environment_template(None, true);
        assert_eq!(
            resolved_environment_id(&explicit, "default", false).as_deref(),
            Some("default")
        );
        assert!(controller_can_run(RunnerMode::Local, false, false));
        assert!(!controller_can_run(RunnerMode::Local, true, true));
        assert!(controller_can_run(RunnerMode::Auto, false, true));
        assert!(!controller_can_run(RunnerMode::Auto, false, false));
        assert!(!controller_can_run(RunnerMode::Docker, false, true));
    }

    #[tokio::test]
    async fn a_runtime_probe_stops_when_the_command_hangs() {
        let started = std::time::Instant::now();
        let ok = command_ok("sleep", &["30"], Duration::from_millis(200)).await;
        assert!(!ok);
        assert!(
            started.elapsed() < Duration::from_secs(25),
            "the probe waited for the command instead of its timeout"
        );
    }

    #[tokio::test]
    async fn a_saved_checkout_can_run_without_a_pull() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-offline-{nanos}"));
        let checkout = dir.join("checkouts").join("offline");
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        let project = db::Project {
            id: "offline".into(),
            team_id: "team".into(),
            organization_id: String::new(),
            organization_name: String::new(),
            name: "Offline".into(),
            source_type: "git".into(),
            source: "https://example.invalid/offline.git".into(),
            revision: String::new(),
            credential_id: None,
            created_at: String::new(),
            team_ids: Vec::new(),
            last_sync_at: String::new(),
            last_sync_commit: String::new(),
            last_sync_status: String::new(),
            last_sync_by: String::new(),
            admin_saved: true,
        };
        let proxy = ProxySettings::inherit();
        let path = materialize_project(&project, &dir, &proxy, false, &[], None)
            .await
            .unwrap();
        assert_eq!(path, checkout);
        let missing = db::Project {
            id: "absent".into(),
            ..project
        };
        let err = materialize_project(&missing, &dir, &proxy, false, &[], None)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "sync_the_git_project_first");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn image_names_follow_the_oci_reference_grammar() {
        for image in [
            "quay.io/ansible/awx-ee:latest",
            "ghcr.io/ansible-community/community-ee-base:2.21.5-2@sha256:d42f2597080e8e34ce4d1f70f66f987fc841bd0bbeb680f8d234e94ef1afc60a",
            "ghcr.io/opentofu/opentofu:1.13.2@sha256:25bdfbe87000b8a88d44c7ef0cca53381da95f6203f7aed1e8cf5b81ecbe18eb",
            "mcr.microsoft.com/devcontainers/base:bookworm@sha256:99f5250dd2d5f8b11046d5662dd94c1e3c1dae56b560c7caad5ceb7edf349046",
            "registry.example.com:8443/team/ee:v1.2",
            "localhost:5000/app",
            "library/alpine:3.20",
            "alpine",
            "ghcr.io/example/ee@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ] {
            assert!(valid_image(image), "{image}");
        }
        for image in [
            "",
            "image with space",
            "bad$(image)",
            "./execution-environment",
            "../execution-environment",
            "/var/lib/koreograf/ee.tar",
            "https://quay.io/example/ee",
            "quay.io//example",
            "quay.io/example/",
            "/quay.io/example",
            "quay.io/Example/ee",
            "quay.io/example/ee:",
            "quay.io/example/ee:bad tag",
            "quay.io/example/ee:bad:tag",
            "quay.io/example/ee@",
            "quay.io/example/ee@sha256:",
            "quay.io/example/ee@sha256:not hex",
            "quay.io:0/example/ee",
            "quay.io:port/example/ee",
            "-quay.io/example",
        ] {
            assert!(!valid_image(image), "{image}");
        }
    }

    #[test]
    fn a_blank_tag_list_is_not_a_filter() {
        assert!(!tag_filter_is_set(&serde_json::json!({})));
        assert!(!tag_filter_is_set(
            &serde_json::json!({"tags": "  ", "skip_tags": ""})
        ));
        assert!(tag_filter_is_set(&serde_json::json!({"tags": "users"})));
        assert!(tag_filter_is_set(&serde_json::json!({"skip_tags": "slow"})));
    }

    #[test]
    fn ansible_check_tags_and_limit_become_env() {
        let spec = serde_json::json!({
            "job_type": "check",
            "tags": "ping,web",
            "skip_tags": "slow",
            "limit": "web:&db",
            "diff": true,
            "verbosity": 2,
            "forks": 5
        });
        let env = ansible_env(&spec).unwrap();
        assert!(env.contains(&("KOREOGRAF_CHECK".into(), "1".into())));
        assert!(env.contains(&("KOREOGRAF_TAGS".into(), "ping,web".into())));
        assert!(env.contains(&("KOREOGRAF_SKIP_TAGS".into(), "slow".into())));
        assert!(env.contains(&("KOREOGRAF_LIMIT".into(), "web:&db".into())));
        assert!(env.contains(&("KOREOGRAF_DIFF".into(), "1".into())));
        assert!(env.contains(&("KOREOGRAF_VERBOSITY".into(), "2".into())));
        assert!(env.contains(&("KOREOGRAF_FORKS".into(), "5".into())));
        assert!(check_ansible_spec(&serde_json::json!({"tags": "-evil"})).is_err());
        let wrapper = include_str!("wrapper.sh");
        assert!(wrapper.contains("--check"));
        assert!(wrapper.contains("--tags"));
        assert!(wrapper.contains("--skip-tags"));
        assert!(wrapper.contains("--limit"));
    }

    #[test]
    fn container_wrapper_registers_a_missing_uid() {
        let wrapper = include_str!("wrapper.sh");
        assert!(wrapper.contains("No user exists for uid"));
        assert!(wrapper.contains(">> /etc/passwd"));
        assert!(wrapper.contains("[ \"${KOREOGRAF_WORK}\" = \"/runner/work\" ]"));
        assert!(wrapper.contains("container user:"));
    }

    #[test]
    fn private_passwd_adds_only_a_missing_uid() {
        let image =
            "root:x:0:0:root:/root:/bin/bash\nnobody:x:65534:65534:nobody:/:/usr/sbin/nologin\n";
        let added = passwd_with_uid(image, "10001", "10001", "/runner/work").unwrap();
        assert!(added.ends_with("10001:x:10001:10001:container user:/runner/work:/bin/sh\n"));
        assert!(added.starts_with("root:x:0:0:root:/root:/bin/bash\n"));
        assert!(passwd_with_uid(&added, "10001", "10001", "/runner/work").is_none());
        assert!(passwd_with_uid(image, "0", "0", "/runner/work").is_none());
        let bare = "root:x:0:0:root:/root:/bin/bash";
        let added = passwd_with_uid(bare, "10001", "10001", "/runner/work").unwrap();
        assert!(added.contains("root:x:0:0:root:/root:/bin/bash\n10001:x:10001:"));
        assert!(passwd_with_uid(image, "10001", "10001", "/runner/work\n").is_none());
        let guest = job_ca_env("/runner/work/ca-bundle.pem");
        assert_eq!(
            guest,
            vec![
                ("GIT_SSL_CAINFO".into(), "/runner/work/ca-bundle.pem".into()),
                ("SSL_CERT_FILE".into(), "/runner/work/ca-bundle.pem".into()),
                (
                    "REQUESTS_CA_BUNDLE".into(),
                    "/runner/work/ca-bundle.pem".into()
                ),
                ("CURL_CA_BUNDLE".into(), "/runner/work/ca-bundle.pem".into()),
            ]
        );
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-ca-bundle-{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        write_job_ca_bundle(&dir, b"SYSTEM ROOTS\n").unwrap();
        let bundle = dir.join("ca-bundle.pem");
        assert_eq!(std::fs::read(&bundle).unwrap(), b"SYSTEM ROOTS\n");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&bundle).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mode, 0o644);
        assert_eq!(split_user("10001:10001"), Some(("10001", "10001")));
        assert!(split_user("10001").is_none());
        assert!(split_user("root:root").is_none());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("koreograf-passwd-{nanos}"));
        write_private_passwd(&path, &added).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_file(&path);
        assert_eq!(mode, 0o644);
    }

    #[test]
    fn docker_command_mounts_the_cache() {
        let spec = ContainerSpec {
            image: "quay.io/ansible/awx-ee:latest".into(),
            name: "koreograf-abc".into(),
            mounts: vec![(
                "/data/cache/team/collections".into(),
                "/cache/collections".into(),
                false,
            )],
            env_file: "/data/jobs/abc/container.env".into(),
            user: "0:0".into(),
            network: String::new(),
            command: vec!["/runner/work/wrapper.sh".into()],
        };
        let argv = container_argv(&spec);
        let user_at = argv.iter().position(|arg| arg == "--user").expect("user");
        let image_at = argv
            .iter()
            .position(|arg| arg == "quay.io/ansible/awx-ee:latest")
            .expect("image");
        assert!(user_at < image_at);
        assert_eq!(argv.get(user_at + 1).map(String::as_str), Some("0:0"));
        let opt_at = argv
            .iter()
            .position(|arg| arg == "--security-opt")
            .expect("security-opt");
        assert!(opt_at < image_at);
        assert_eq!(
            argv.get(opt_at + 1).map(String::as_str),
            Some("no-new-privileges")
        );
        let drop_at = argv
            .iter()
            .position(|arg| arg == "--cap-drop")
            .expect("cap-drop");
        assert!(drop_at < image_at);
        assert_eq!(argv.get(drop_at + 1).map(String::as_str), Some("ALL"));
        assert!(argv.iter().any(|arg| arg.contains("/cache/collections")));
        assert!(argv.iter().any(|arg| arg == "--mount"));
        assert!(!argv.iter().any(|arg| arg == "-v"));
        assert!(argv.iter().any(|arg| {
            arg == "type=bind,source=/data/cache/team/collections,target=/cache/collections"
        }));
        assert!(argv
            .iter()
            .any(|arg| arg == "quay.io/ansible/awx-ee:latest"));
        assert_eq!(
            argv.last().map(String::as_str),
            Some("/runner/work/wrapper.sh")
        );
        let readonly = ContainerSpec {
            mounts: vec![(
                "/data/jobs/abc/project".into(),
                "/runner/project".into(),
                true,
            )],
            ..spec
        };
        let argv = container_argv(&readonly);
        assert!(argv.iter().any(|arg| {
            arg == "type=bind,source=/data/jobs/abc/project,target=/runner/project,readonly"
        }));
        assert!(!argv.iter().any(|arg| arg == "--network"));
    }

    #[test]
    fn container_argv_passes_the_configured_network() {
        let spec = ContainerSpec {
            image: "quay.io/ansible/awx-ee:latest".into(),
            name: "koreograf-abc".into(),
            mounts: Vec::new(),
            env_file: "/data/jobs/abc/container.env".into(),
            user: "0:0".into(),
            network: String::new(),
            command: vec!["/runner/work/wrapper.sh".into()],
        };
        assert!(!container_argv(&spec).iter().any(|arg| arg == "--network"));
        let spec = ContainerSpec {
            network: "container:koreograf-koreograf-1".into(),
            ..spec
        };
        let argv = container_argv(&spec);
        let at = argv
            .iter()
            .position(|arg| arg == "--network")
            .expect("network");
        assert_eq!(
            argv.get(at + 1).map(String::as_str),
            Some("container:koreograf-koreograf-1")
        );
        let image_at = argv
            .iter()
            .position(|arg| arg == "quay.io/ansible/awx-ee:latest")
            .expect("image");
        assert!(at < image_at);
    }

    #[test]
    fn network_names_reject_option_injection() {
        assert!(valid_network(""));
        assert!(valid_network("bridge"));
        assert!(valid_network("koreograf_default"));
        assert!(valid_network("container:koreograf-koreograf-1"));
        assert!(!valid_network("--net=host"));
        assert!(!valid_network("-bridge"));
        assert!(!valid_network("host --privileged"));
        assert!(!valid_network("net;rm"));
        assert!(!valid_network("container:"));
    }

    #[cfg(unix)]
    #[test]
    fn directory_owner_keeps_a_secret_file_private() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("koreograf-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("container.env");
        write_secret(&secret, "TOKEN=value").unwrap();
        let before = std::fs::metadata(&secret).unwrap();
        let user = directory_user(&dir).unwrap();
        let after = std::fs::metadata(&secret).unwrap();
        assert_eq!(user, format!("{}:{}", before.uid(), before.gid()));
        assert_eq!(after.permissions().mode() & 0o777, 0o600);
        assert_eq!(after.uid(), before.uid());
        assert_eq!(after.gid(), before.gid());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rootless_runtime_uses_container_root() {
        assert!(!info_is_rootless(
            "docker",
            r#"["name=seccomp,profile=builtin","name=cgroupns"]"#
        ));
        assert!(info_is_rootless(
            "docker",
            r#"["name=rootless","name=seccomp,profile=builtin"]"#
        ));
        assert!(info_is_rootless("podman", "true\n"));
        assert!(!info_is_rootless("podman", "false"));
        assert_eq!(container_run_user("1000:1000", false), "1000:1000");
        assert_eq!(container_run_user("1000:1000", true), "0:0");
        let spec = ContainerSpec {
            image: "quay.io/ansible/awx-ee:latest".into(),
            name: "koreograf-rootless".into(),
            mounts: Vec::new(),
            env_file: "/data/jobs/abc/container.env".into(),
            user: container_run_user("1000:1000", true),
            network: String::new(),
            command: vec!["/runner/work/wrapper.sh".into()],
        };
        let argv = container_argv(&spec);
        let user_at = argv.iter().position(|arg| arg == "--user").expect("user");
        let image_at = argv
            .iter()
            .position(|arg| arg == "quay.io/ansible/awx-ee:latest")
            .expect("image");
        assert!(user_at < image_at);
        assert_eq!(argv.get(user_at + 1).map(String::as_str), Some("0:0"));
        assert!(!argv.iter().any(|arg| arg == "1000:1000"));
    }

    #[test]
    fn daemon_layout_uses_the_mounted_volume_and_refuses_a_mismatch() {
        let detected = Path::new("/var/lib/docker/volumes/koreograf_koreograf-data/_data");
        let host = layout_decision(None, None, false).expect("host");
        assert!(host.host_data.is_none());
        assert!(!host.probe);
        let seen = layout_decision(None, Some(detected), true).expect("detected");
        assert_eq!(seen.host_data.as_deref(), Some(detected));
        assert!(!seen.probe);
        let configured = layout_decision(Some(detected), None, true).expect("configured");
        assert!(configured.probe);
        let matched = layout_decision(
            Some(Path::new(
                "/var/lib/docker/volumes/koreograf_koreograf-data/_data/",
            )),
            Some(detected),
            true,
        )
        .expect("same directory");
        assert!(!matched.probe);
        let mismatch = layout_decision(Some(Path::new("/tmp/other-data")), Some(detected), true)
            .expect_err("mismatch");
        assert!(mismatch.to_string().contains("KOREOGRAF_DATA_HOST"));
        assert!(mismatch.to_string().contains("was not started"));
        assert!(mismatch.to_string().contains("server log"));
        assert!(!mismatch.to_string().contains("/var/lib/docker"));
        assert!(!mismatch.to_string().contains("other-data"));
        let missing = layout_decision(None, None, true).expect_err("container without a path");
        assert!(missing.to_string().contains("KOREOGRAF_DATA_HOST"));
        assert!(missing.to_string().contains("was not started"));
        assert!(missing.to_string().contains("server log"));
    }

    #[test]
    fn container_id_comes_from_the_runtime_files() {
        let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let mountinfo =
            format!("42 12 0:0 /var/lib/docker/containers/{id}/hostname /etc/hostname ro\n");
        assert_eq!(
            container_id_from_text(&mountinfo, "0::/"),
            Some(id.to_string())
        );
        let cgroup = format!("0::/system.slice/docker-{id}.scope\n");
        assert_eq!(container_id_from_text("", &cgroup), Some(id.to_string()));
        assert_eq!(
            container_id_from_text("", "0::/docker/abcd"),
            None,
            "a short id is not a container id"
        );
        assert_eq!(container_id_from_text("overlay2/abcdef", ""), None);
    }

    #[test]
    fn inspect_picks_the_data_volume_and_not_a_sibling() {
        let json = serde_json::json!([{
            "Mounts": [
                {
                    "Type": "bind",
                    "Source": "/host/var/lib",
                    "Destination": "/var/lib"
                },
                {
                    "Type": "volume",
                    "Source": "/var/lib/docker/volumes/proj_koreograf-data/_data",
                    "Destination": "/var/lib/koreograf"
                },
                {
                    "Type": "volume",
                    "Source": "/var/lib/docker/volumes/other/_data",
                    "Destination": "/var/lib/koreograf-extra"
                }
            ]
        }]);
        let root = inspect_data_root(&json, Path::new("/var/lib/koreograf")).expect("root");
        assert_eq!(
            root,
            Path::new("/var/lib/docker/volumes/proj_koreograf-data/_data")
        );
        assert!(inspect_data_root(&json, Path::new("/opt/missing")).is_none());
    }

    #[test]
    fn translated_mounts_stay_under_the_daemon_data_path() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let data = std::env::temp_dir().join(format!("koreograf-mount-{nanos}"));
        let work = data.join("jobs").join("job");
        std::fs::create_dir_all(&work).unwrap();
        let mounts = vec![(work.display().to_string(), "/runner/work".into(), false)];
        let host = Path::new("/var/lib/docker/volumes/proj_koreograf-data/_data");
        let translated = translate_mounts(&mounts, &data, host).expect("translate");
        assert_eq!(translated.len(), 1);
        assert_eq!(
            translated[0].0,
            host.join("jobs").join("job").display().to_string()
        );
        assert_eq!(translated[0].1, "/runner/work");
        let outside = vec![(
            std::env::temp_dir().display().to_string(),
            "/runner/work".into(),
            false,
        )];
        let err = translate_mounts(&outside, &data, host).expect_err("outside");
        assert!(err.to_string().contains("was not started"));
        assert!(!err
            .to_string()
            .contains(&std::env::temp_dir().display().to_string()));
        let missing = Path::new("/no/such/koreograf-mount");
        let absent = vec![(missing.display().to_string(), "/runner/work".into(), false)];
        let err = require_visible_sources(&absent).expect_err("missing");
        assert!(err.to_string().contains("was not started"));
        assert!(err.to_string().contains("server log"));
        assert!(!err.to_string().contains("/no/such/koreograf-mount"));
        let comma = vec![(work.display().to_string(), "/runner/work,ro".into(), false)];
        assert!(translate_mounts(&comma, &data, host).is_err());
        assert_eq!(probe_script(&mounts), "test -f /mnt0/wrapper.sh");
        let with_passwd = vec![
            (work.display().to_string(), "/runner/work".into(), false),
            (
                work.join("container.passwd").display().to_string(),
                "/etc/passwd".into(),
                true,
            ),
        ];
        assert_eq!(
            probe_script(&with_passwd),
            "test -f /mnt0/wrapper.sh && test -f /mnt1"
        );
        assert_eq!(
            mount_check_error(""),
            "The container daemon cannot see the job directory. The job was not started. See the server log for the daemon message."
        );
        let detail = mount_check_error("bind source path does not exist: /tmp/x\n");
        assert!(detail.contains("server log"));
        assert!(!detail.contains("/tmp/x"));
        let missing_shell = "exec: \"sh\": executable file not found in $PATH";
        assert!(shell_is_missing(missing_shell));
        assert!(shell_is_missing(
            "crun: executable file `sh` not found in $PATH"
        ));
        assert!(!shell_is_missing("bind source path does not exist: /tmp/x"));
        assert!(!shell_is_missing(
            "crun: executable file `wrapper.sh` not found in $PATH"
        ));
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn pull_failure_keeps_the_daemon_reason_and_masks_credentials() {
        let denied = pull_failure(
            "registry.example/app:missing",
            "progress\rError: Get \"https://robot:s3cret-token@registry.example/v2/app/manifests/missing\": manifest unknown\n",
        );
        assert!(denied.contains("manifest unknown"), "{denied}");
        assert!(denied.contains("registry.example/app:missing"), "{denied}");
        assert!(
            denied.contains("https://[redacted]@registry.example/v2/app/manifests/missing"),
            "{denied}"
        );
        assert!(!denied.contains("s3cret-token"), "{denied}");
        assert!(!denied.contains("robot:"), "{denied}");

        let digest = pull_failure(
            "registry.example/app:tag@sha256:0123456789abcdef",
            "Error: manifest unknown\n",
        );
        assert!(
            digest.contains("registry.example/app:tag@sha256:0123456789abcdef"),
            "{digest}"
        );
        assert!(digest.contains("manifest unknown"), "{digest}");
        assert!(!digest.contains("[redacted]"), "{digest}");

        let embedded = pull_failure(
            "user:s3cret-token@registry.example/app:missing",
            "Error: manifest unknown\n",
        );
        assert!(embedded.contains("manifest unknown"), "{embedded}");
        assert!(
            embedded.starts_with("Image [redacted]@registry.example/app:missing"),
            "{embedded}"
        );
        assert!(!embedded.contains("s3cret-token"), "{embedded}");

        let assigned = pull_failure(
            "app:missing",
            "denied password=s3cret-token token = \"other-secret\"\n",
        );
        assert!(assigned.contains("denied"), "{assigned}");
        assert!(assigned.contains("password=[redacted]"), "{assigned}");
        assert!(assigned.contains("token = \"[redacted]\""), "{assigned}");
        assert!(!assigned.contains("s3cret-token"), "{assigned}");
        assert!(!assigned.contains("other-secret"), "{assigned}");

        let json = pull_failure(
            "app:missing",
            "{\"message\":\"unauthorized\",\"password\":\"s3cret-token\"}\n",
        );
        assert!(json.contains("unauthorized"), "{json}");
        assert!(json.contains("\"password\":\"[redacted]\""), "{json}");
        assert!(!json.contains("s3cret-token"), "{json}");

        let bearer = pull_failure("app:missing", "Error: Authorization: Bearer s3cret-token\n");
        assert!(
            bearer.contains("Authorization: Bearer [redacted]"),
            "{bearer}"
        );
        assert!(bearer.contains("Error:"), "{bearer}");
        assert!(!bearer.contains("s3cret-token"), "{bearer}");
        let basic = pull_failure("app:missing", "Error: authorization: basic dXNlcjpwYXNz\n");
        assert!(basic.contains("authorization: basic [redacted]"), "{basic}");
        assert!(!basic.contains("dXNlcjpwYXNz"), "{basic}");

        let prose = pull_failure(
            "app:latest",
            "toomanyrequests: You have reached your pull rate limit. password: not a secret field\n",
        );
        assert_eq!(
            prose,
            "Image app:latest could not be pulled. toomanyrequests: You have reached your pull rate limit. password: not a secret field"
        );
        assert_eq!(
            pull_failure("app:missing", " \n"),
            "Image app:missing could not be pulled."
        );
    }

    #[cfg(unix)]
    #[test]
    fn git_auth_material_writes_private_files_and_removes_them() {
        use std::os::unix::fs::PermissionsExt;
        let secret = serde_json::json!({
            "username": "",
            "password": "token-value",
            "private_key": "test-key-material",
            "passphrase": "key-phrase"
        });
        let auth = git_auth_material(&secret, "https://gitlab.example.com/group/repo.git")
            .unwrap()
            .expect("material");
        let dir = auth.dir.clone();
        let env: std::collections::HashMap<String, String> = auth.env.iter().cloned().collect();
        assert_eq!(
            env.get("KOREOGRAF_GIT_USERNAME").map(String::as_str),
            Some("oauth2")
        );
        let password = PathBuf::from(env.get("KOREOGRAF_GIT_PASSWORD_FILE").unwrap());
        assert_eq!(
            std::fs::read_to_string(&password).unwrap().trim(),
            "token-value"
        );
        assert_eq!(
            std::fs::metadata(&password).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let askpass = PathBuf::from(env.get("GIT_ASKPASS").unwrap());
        assert!(
            std::fs::symlink_metadata(&askpass)
                .unwrap()
                .file_type()
                .is_symlink(),
            "{}",
            askpass.display()
        );
        assert!(!env.contains_key("GIT_SSH_COMMAND"), "{env:?}");
        assert_eq!(env.get("GIT_SSH_VARIANT").map(String::as_str), Some("ssh"));
        let ssh = PathBuf::from(env.get("GIT_SSH").unwrap());
        assert!(
            std::fs::symlink_metadata(&ssh)
                .unwrap()
                .file_type()
                .is_symlink(),
            "{}",
            ssh.display()
        );
        assert_eq!(
            std::fs::read_link(&ssh).unwrap(),
            std::env::current_exe().unwrap()
        );
        let ssh_key = PathBuf::from(env.get("KOREOGRAF_GIT_SSH_KEY").unwrap());
        assert_eq!(ssh_key, dir.join("git_key"));
        assert_eq!(
            env.get("SSH_ASKPASS_REQUIRE").map(String::as_str),
            Some("force")
        );
        for name in ["git_key", "key.pass"] {
            assert_eq!(
                std::fs::metadata(dir.join(name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600,
                "{name}"
            );
        }
        let ssh_askpass = PathBuf::from(env.get("SSH_ASKPASS").unwrap());
        assert!(
            std::fs::symlink_metadata(&ssh_askpass)
                .unwrap()
                .file_type()
                .is_symlink(),
            "{}",
            ssh_askpass.display()
        );
        drop(auth);
        assert!(!dir.exists());
    }

    #[test]
    fn token_only_git_credentials_choose_the_provider_user() {
        let github = git_auth_material(
            &serde_json::json!({"password": "token-value"}),
            "https://github.com/example/repo.git",
        )
        .unwrap()
        .expect("material");
        let env: std::collections::HashMap<String, String> = github.env.iter().cloned().collect();
        assert_eq!(
            env.get("KOREOGRAF_GIT_USERNAME").map(String::as_str),
            Some("x-access-token")
        );
        let dir = github.dir.clone();
        drop(github);
        assert!(!dir.exists());
    }

    #[test]
    fn galaxy_credential_env_uses_the_project_username_fallback() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let work = std::env::temp_dir().join(format!("koreograf-galaxy-env-{nanos}"));
        std::fs::create_dir_all(&work).unwrap();
        let secret = serde_json::json!({"password": "token-value"});
        let mut env = Vec::new();
        galaxy_credential_env(
            &secret,
            "https://gitlab.example.com/group/repo.git",
            false,
            &work,
            &mut env,
        )
        .unwrap();
        let map: std::collections::HashMap<String, String> = env.iter().cloned().collect();
        assert_eq!(
            map.get("KOREOGRAF_GIT_USERNAME").map(String::as_str),
            Some("oauth2")
        );
        let password = PathBuf::from(map.get("KOREOGRAF_GIT_PASSWORD_FILE").unwrap());
        assert_eq!(
            std::fs::read_to_string(&password).unwrap().trim(),
            "token-value"
        );
        assert!(!format!("{env:?}").contains("token-value"));

        let mut github = Vec::new();
        galaxy_credential_env(
            &secret,
            "https://github.com/example/repo.git",
            false,
            &work,
            &mut github,
        )
        .unwrap();
        assert!(github
            .iter()
            .any(|(key, value)| key == "KOREOGRAF_GIT_USERNAME" && value == "x-access-token"));
        let _ = std::fs::remove_dir_all(work);
    }

    fn test_git(repo: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", repo)
            .output()
            .expect("git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn test_serve_git_http(mut stream: std::net::TcpStream, root: &Path) {
        use std::io::{BufRead, BufReader, Write};
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request = String::new();
        if reader.read_line(&mut request).unwrap_or(0) == 0 {
            return;
        }
        let path = request
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .split('?')
            .next()
            .unwrap_or("/");
        use base64::Engine as _;
        let expected = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("galaxy-user:galaxy-secret-token")
        );
        let mut authorized = false;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("authorization") && value.trim() == expected {
                    authorized = true;
                }
            }
        }
        let refused = |stream: &mut std::net::TcpStream, status: &str, extra: &str| {
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
        };
        if !authorized {
            refused(
                &mut stream,
                "401 Unauthorized",
                "WWW-Authenticate: Basic realm=\"git\"\r\n",
            );
            return;
        }
        let relative = path.trim_start_matches('/');
        if relative
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            refused(&mut stream, "404 Not Found", "");
            return;
        }
        let file = root.join(relative);
        if !file.is_file() {
            refused(&mut stream, "404 Not Found", "");
            return;
        }
        let body = std::fs::read(&file).unwrap();
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(&body);
    }

    fn test_git_http_server(root: PathBuf) -> std::net::SocketAddr {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let root = root.clone();
                std::thread::spawn(move || test_serve_git_http(stream, &root));
            }
        });
        addr
    }

    fn test_galaxy_repo(root: &Path) -> std::net::SocketAddr {
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        test_git(&source, &["init", "-b", "main"]);
        test_git(&source, &["config", "user.email", "test@example.com"]);
        test_git(&source, &["config", "user.name", "Koreograf Test"]);
        std::fs::write(source.join("README.md"), "role\n").unwrap();
        test_git(&source, &["add", "README.md"]);
        test_git(&source, &["commit", "-m", "one"]);
        let www = root.join("www");
        std::fs::create_dir_all(&www).unwrap();
        let bare = www.join("repo.git");
        let output = std::process::Command::new("git")
            .args(["clone", "--bare"])
            .arg(&source)
            .arg(&bare)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", root)
            .output()
            .expect("git clone");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        test_git(&bare, &["update-server-info"]);
        test_git_http_server(www)
    }

    fn test_ansible_command(
        root: &Path,
        work: &Path,
        project: &Path,
        galaxy_env: &[(String, String)],
    ) -> std::process::Command {
        let bin = root.join("bin");
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let mut cmd = std::process::Command::new("sh");
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/wrapper.sh"))
            .env_clear()
            .env("PATH", &path)
            .env("HOME", work)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("KOREOGRAF_TOOL", "ansible")
            .env("KOREOGRAF_WORK", work)
            .env("KOREOGRAF_PROJECT", project)
            .env("KOREOGRAF_COLLECTIONS", root.join("collections"))
            .env("KOREOGRAF_ROLES", root.join("roles"))
            .env("KOREOGRAF_TOFU", root.join("tofu"))
            .env("KOREOGRAF_INVENTORY", work.join("hosts"))
            .env("KOREOGRAF_ENTRYPOINT", "site.yml")
            .env("KOREOGRAF_EXTRA", work.join("extra.yml"));
        for (key, value) in galaxy_env {
            cmd.env(key, value);
        }
        cmd
    }

    fn test_ansible_wrapper(
        root: &Path,
        work: &Path,
        project: &Path,
        galaxy_env: &[(String, String)],
    ) -> std::process::Output {
        test_ansible_command(root, work, project, galaxy_env)
            .output()
            .expect("wrapper")
    }

    fn test_galaxy_bin(root: &Path) {
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            r#"#!/bin/sh
req=""
dest=""
while [ $# -gt 0 ]; do
  case "$1" in
    -r) req=$2; shift 2 ;;
    -p) dest=$2; shift 2 ;;
    *) shift ;;
  esac
done
src=$(sed -n 's/^[[:space:]]*-[[:space:]]*src:[[:space:]]*//p' "$req" | head -n 1)
mkdir -p "$dest"
git clone "$src" "$dest/role"
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            "#!/bin/sh\nexit 0\n",
        );
    }

    fn test_rev(repo: &Path) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("git");
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn test_role_repo(root: &Path, name: &str) -> (PathBuf, String) {
        let source = root.join(name);
        std::fs::create_dir_all(source.join("meta")).unwrap();
        std::fs::create_dir_all(source.join("tasks")).unwrap();
        std::fs::write(
            source.join("meta").join("main.yml"),
            "galaxy_info:\n  role_name: demo\n",
        )
        .unwrap();
        std::fs::write(source.join("tasks").join("main.yml"), "one\n").unwrap();
        test_git(&source, &["init", "-b", "main"]);
        test_git(&source, &["config", "user.email", "test@example.com"]);
        test_git(&source, &["config", "user.name", "Koreograf Test"]);
        test_git(&source, &["add", "."]);
        test_git(&source, &["commit", "-m", "one"]);
        let first = test_rev(&source);
        (source, first)
    }

    fn test_galaxy_args_bin(root: &Path, exit_code: &str) {
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$GALAXY_TEST_ARGS\"\nexit {exit_code}\n"
            ),
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            "#!/bin/sh\nexit 0\n",
        );
    }

    fn test_role_install_bin(root: &Path) {
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            r#"#!/bin/sh
printf '%s
' "$*" >> "$GALAXY_TEST_ARGS"
force=0
req=""
dest=""
while [ $# -gt 0 ]; do
  case "$1" in
    -r) req=$2; shift 2 ;;
    -p) dest=$2; shift 2 ;;
    --force) force=1; shift ;;
    *) shift ;;
  esac
done
if [ -d "$dest/demo" ] && [ "$force" -eq 0 ]; then
  exit 0
fi
src=$(sed -n 's/^[[:space:]]*-[[:space:]]*src:[[:space:]]*//p' "$req" | head -n 1)
rm -rf "$dest/demo"
git clone -q "$src" "$dest/demo"
mkdir -p "$dest/demo/meta"
version=$(sed -n 's/^[[:space:]]*-[[:space:]]*version:[[:space:]]*//p' "$req" | head -n 1 | tr -d '"')
printf '{"version": "%s"}
' "${version:-null}" > "$dest/demo/meta/.galaxy_install_info"
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            "#!/bin/sh\nexit 0\n",
        );
    }

    fn test_role_project(
        root: &Path,
        requirements: &str,
        args: &Path,
    ) -> (PathBuf, PathBuf, Vec<(String, String)>) {
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("requirements.yml"), requirements).unwrap();
        let env = vec![("GALAXY_TEST_ARGS".to_string(), args.display().to_string())];
        (work, project, env)
    }

    fn test_output_text(output: &std::process::Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    fn only_set(root: &Path, kind: &str) -> PathBuf {
        let sets = root.join(kind).join("sets");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&sets)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
            .map(|entry| entry.path())
            .collect();
        dirs.sort();
        assert_eq!(dirs.len(), 1, "{}", sets.display());
        dirs.remove(0)
    }

    fn clear_sets(root: &Path) {
        let _ = std::fs::remove_dir_all(root.join("roles").join("sets"));
        let _ = std::fs::remove_dir_all(root.join("collections").join("sets"));
    }

    fn test_role_set_bin(root: &Path) {
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            r#"#!/bin/sh
if [ "$1" != "role" ]; then
  exit 0
fi
printf '%s\n' "$*" >> "$GALAXY_TEST_ARGS"
force=0
req=""
dest=""
shift
while [ $# -gt 0 ]; do
  case "$1" in
    -r) req=$2; shift 2 ;;
    -p) dest=$2; shift 2 ;;
    --force) force=1; shift ;;
    *) shift ;;
  esac
done
if [ -d "$dest/demo" ] && [ "$force" -eq 0 ]; then
  exit 0
fi
version=$(sed -n 's/^[[:space:]]*version:[[:space:]]*//p' "$req" | head -n 1 | tr -d '"')
mkdir -p "$dest/demo/meta" "$dest/demo/tasks"
printf '{"version": "%s"}\n' "$version" > "$dest/demo/meta/.galaxy_install_info"
printf '%s\n' "$version" > "$dest/demo/tasks/main.yml"
printf 'install\n' >> "$GALAXY_TEST_COUNT"
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
old_ifs=$IFS
IFS=:
for dir in $ANSIBLE_ROLES_PATH; do
  if [ -f "$dir/demo/tasks/main.yml" ]; then
    printf 'ROLE=%s\n' "$(cat "$dir/demo/tasks/main.yml")"
    IFS=$old_ifs
    exit 0
  fi
done
IFS=$old_ifs
exit 1
"#,
        );
    }

    fn test_collection_set_bin(root: &Path) {
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            r#"#!/bin/sh
if [ "$1" != "collection" ]; then
  exit 0
fi
printf '%s\n' "$*" >> "$GALAXY_TEST_ARGS"
upgrade=0
req=""
dest=""
shift
while [ $# -gt 0 ]; do
  case "$1" in
    -r) req=$2; shift 2 ;;
    -p) dest=$2; shift 2 ;;
    --upgrade) upgrade=1; shift ;;
    *) shift ;;
  esac
done
if [ -d "$dest/ansible_collections/acme/tools" ] && [ "$upgrade" -eq 0 ]; then
  exit 0
fi
version=$(sed -n 's/^[[:space:]]*version:[[:space:]]*//p' "$req" | head -n 1 | tr -d '"')
mkdir -p "$dest/ansible_collections/acme/tools"
printf '{"collection_info":{"version":"%s"}}\n' "$version" > "$dest/ansible_collections/acme/tools/MANIFEST.json"
printf 'install\n' >> "$GALAXY_TEST_COUNT"
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
old_ifs=$IFS
IFS=:
for dir in $ANSIBLE_COLLECTIONS_PATH; do
  if [ -f "$dir/ansible_collections/acme/tools/MANIFEST.json" ]; then
    version=$(sed -n 's/.*"version":"\([^"]*\)".*/\1/p' "$dir/ansible_collections/acme/tools/MANIFEST.json" | head -n 1)
    printf 'COLLECTION=%s\n' "$version"
    IFS=$old_ifs
    exit 0
  fi
done
IFS=$old_ifs
exit 1
"#,
        );
    }

    fn assert_git_role_refreshes(root: &Path, version_line: &str) {
        let (source, first) = test_role_repo(root, "source");
        let requirements = format!(
            "roles:\n  - src: {}\n    name: demo\n{version_line}",
            source.display()
        );
        let args = root.join("galaxy-args");
        test_role_install_bin(root);
        let (work, project, env) = test_role_project(root, &requirements, &args);
        let output = test_ansible_wrapper(root, &work, &project, &env);
        let text = test_output_text(&output);
        assert!(output.status.success(), "{text}");
        let role = only_set(root, "roles").join("demo");
        assert_eq!(
            std::fs::read_to_string(role.join("tasks/main.yml")).unwrap(),
            "one\n"
        );
        assert_eq!(
            std::fs::read_to_string(role.join(".koreograf_commit")).unwrap(),
            format!("{first}\n")
        );
        std::fs::write(source.join("tasks/main.yml"), "two\n").unwrap();
        test_git(&source, &["add", "tasks/main.yml"]);
        test_git(&source, &["commit", "-m", "two"]);
        let second = test_rev(&source);
        std::fs::write(&args, "").unwrap();
        let output = test_ansible_wrapper(root, &work, &project, &env);
        let text = test_output_text(&output);
        assert!(output.status.success(), "{text}");
        let recorded = std::fs::read_to_string(&args).unwrap();
        assert!(
            recorded
                .lines()
                .any(|line| line.starts_with("role install") && line.contains("--force")),
            "{recorded}"
        );
        assert_eq!(
            std::fs::read_to_string(role.join("tasks/main.yml")).unwrap(),
            "two\n"
        );
        assert_eq!(
            std::fs::read_to_string(role.join(".koreograf_commit")).unwrap(),
            format!("{second}\n")
        );
    }

    #[test]
    fn galaxy_git_role_on_main_refreshes_after_upstream_moves() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-git-role-main-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        assert_git_role_refreshes(&root, "    version: main\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_git_role_without_version_refreshes_after_upstream_moves() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-git-role-head-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        assert_git_role_refreshes(&root, "");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_git_role_exact_pin_is_not_reinstalled() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-git-role-pinned-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let (source, commit) = test_role_repo(&root, "source");
        test_git(&source, &["tag", "v1.0.0"]);
        test_galaxy_args_bin(&root, "0");
        let args = root.join("galaxy-args");
        for version in ["v1.0.0", commit.as_str()] {
            clear_sets(&root);
            let requirements = format!(
                "roles:\n  - src: {}\n    name: demo\n    version: {version}\n",
                source.display()
            );
            let (work, project, env) = test_role_project(&root, &requirements, &args);
            let output = test_ansible_wrapper(&root, &work, &project, &env);
            assert!(output.status.success(), "{}", test_output_text(&output));
            let role = only_set(&root, "roles").join("demo");
            std::fs::create_dir_all(role.join("meta")).unwrap();
            std::fs::write(role.join(".koreograf_commit"), format!("{commit}\n")).unwrap();
            std::fs::write(
                role.join("meta/.galaxy_install_info"),
                format!("{{\"version\": \"{version}\"}}\n"),
            )
            .unwrap();
            std::fs::write(&args, "").unwrap();
            let output = test_ansible_wrapper(&root, &work, &project, &env);
            let text = test_output_text(&output);
            assert!(output.status.success(), "{text}");
            let recorded = std::fs::read_to_string(&args).unwrap();
            assert!(
                recorded
                    .lines()
                    .any(|line| line.starts_with("role install") && !line.contains("--force")),
                "{version}: {recorded}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_git_role_rejects_option_like_src() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-git-role-inject-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_galaxy_args_bin(&root, "0");
        let leak = root.join("leak");
        let requirements = format!(
            "roles:\n  - name: demo\n    src: \"--upload-pack=sh -c 'touch {}' #\"\n    scm: git\n    version: evil\n",
            leak.display()
        );
        let args = root.join("galaxy-args");
        let (work, project, env) = test_role_project(&root, &requirements, &args);
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = test_output_text(&output);
        assert!(output.status.success(), "{text}");
        assert!(!leak.exists(), "{}", leak.display());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_git_role_short_sha_pin_is_not_reinstalled() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-git-role-short-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let (source, commit) = test_role_repo(&root, "source");
        let short = &commit[..7];
        test_galaxy_args_bin(&root, "0");
        let requirements = format!(
            "roles:\n  - src: {}\n    name: demo\n    version: {short}\n",
            source.display()
        );
        let args = root.join("galaxy-args");
        let (work, project, env) = test_role_project(&root, &requirements, &args);
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        assert!(output.status.success(), "{}", test_output_text(&output));
        let role = only_set(&root, "roles").join("demo");
        std::fs::create_dir_all(role.join("meta")).unwrap();
        std::fs::write(role.join(".koreograf_commit"), format!("{short}\n")).unwrap();
        std::fs::write(
            role.join("meta/.galaxy_install_info"),
            format!("{{\"version\": \"{short}\"}}\n"),
        )
        .unwrap();
        std::fs::write(&args, "").unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = test_output_text(&output);
        assert!(output.status.success(), "{text}");
        assert!(!text.contains("Role install failed"), "{text}");
        let recorded = std::fs::read_to_string(&args).unwrap();
        assert!(
            recorded
                .lines()
                .any(|line| line.starts_with("role install") && !line.contains("--force")),
            "{recorded}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_unreachable_git_role_keeps_the_cache() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-git-role-offline-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_galaxy_args_bin(&root, "1");
        let missing = root.join("missing.git");
        let requirements = format!(
            "roles:\n  - src: {}\n    name: demo\n    version: main\n",
            missing.display()
        );
        let args = root.join("galaxy-args");
        let (work, project, env) = test_role_project(&root, &requirements, &args);
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        assert!(output.status.success(), "{}", test_output_text(&output));
        let role = only_set(&root, "roles").join("demo");
        std::fs::create_dir_all(role.join("meta")).unwrap();
        std::fs::write(role.join("tasks.yml"), "cached\n").unwrap();
        std::fs::write(
            role.join("meta/.galaxy_install_info"),
            "{\"version\": \"main\"}\n",
        )
        .unwrap();
        let marker = "1111111111111111111111111111111111111111";
        std::fs::write(role.join(".koreograf_commit"), format!("{marker}\n")).unwrap();
        std::fs::write(&args, "").unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = test_output_text(&output);
        assert!(output.status.success(), "{text}");
        assert!(
            text.contains("Role install failed. The existing cache is used anyway."),
            "{text}"
        );
        assert_eq!(
            std::fs::read_to_string(role.join("tasks.yml")).unwrap(),
            "cached\n"
        );
        assert_eq!(
            std::fs::read_to_string(role.join(".koreograf_commit")).unwrap(),
            format!("{marker}\n")
        );
        let recorded = std::fs::read_to_string(&args).unwrap();
        assert!(!recorded.contains("--force"), "{recorded}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_server_role_moving_versions_refresh_and_exact_pins_do_not() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-galaxy-role-server-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_galaxy_args_bin(&root, "0");
        let args = root.join("galaxy-args");
        for (requirement, force) in [
            ("roles:\n  - name: demo\n    version: 1.2.3\n", false),
            ("roles:\n  - name: demo\n", true),
            ("roles:\n  - name: demo\n    version: \"*\"\n", true),
        ] {
            clear_sets(&root);
            let (work, project, env) = test_role_project(&root, requirement, &args);
            let output = test_ansible_wrapper(&root, &work, &project, &env);
            assert!(output.status.success(), "{}", test_output_text(&output));
            let role = only_set(&root, "roles").join("demo");
            std::fs::create_dir_all(role.join("meta")).unwrap();
            std::fs::write(
                role.join("meta/.galaxy_install_info"),
                "{\"version\": \"1.2.3\"}\n",
            )
            .unwrap();
            std::fs::write(&args, "").unwrap();
            let output = test_ansible_wrapper(&root, &work, &project, &env);
            let text = test_output_text(&output);
            assert!(output.status.success(), "{text}");
            let recorded = std::fs::read_to_string(&args).unwrap();
            let line = recorded
                .lines()
                .find(|line| line.starts_with("role install"))
                .unwrap_or("");
            assert_eq!(line.contains("--force"), force, "{requirement}: {recorded}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_role_install_uses_the_project_credential() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-galaxy-role-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_galaxy_bin(&root);
        let addr = test_galaxy_repo(&root);
        let url = format!("http://{addr}/repo.git");
        let requirements = format!("roles:\n  - src: {url}\n    name: role\n");
        let secret = serde_json::json!({
            "username": "galaxy-user",
            "password": "galaxy-secret-token"
        });

        let work = root.join("work-with");
        let project = root.join("project-with");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("requirements.yml"), &requirements).unwrap();
        let mut env = Vec::new();
        galaxy_credential_env(&secret, &url, false, &work, &mut env).unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        assert!(only_set(&root, "roles")
            .join("role")
            .join("README.md")
            .is_file());
        assert!(!text.contains("galaxy-secret-token"), "{text}");
        let _ = std::fs::remove_dir_all(root.join("roles"));

        let work = root.join("work-without");
        let project = root.join("project-without");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("requirements.yml"), &requirements).unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        assert!(
            text.contains("Role install failed. The existing cache is used anyway."),
            "{text}"
        );
        let role = only_set(&root, "roles").join("role");
        assert!(!role.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_role_pin_change_forces_the_install() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-galaxy-role-pin-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let args = root.join("galaxy-args");
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$GALAXY_TEST_ARGS"
exit 0
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            "#!/bin/sh\nexit 0\n",
        );
        std::fs::write(
            project.join("requirements.yml"),
            "roles:\n  - src: https://example.invalid/demo.git\n    version: 1.1.0\n",
        )
        .unwrap();
        let env = vec![("GALAXY_TEST_ARGS".to_string(), args.display().to_string())];
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        assert!(output.status.success(), "{}", test_output_text(&output));
        let role = only_set(&root, "roles").join("demo");
        std::fs::create_dir_all(role.join("meta")).unwrap();
        std::fs::write(
            role.join("meta").join(".galaxy_install_info"),
            "{\"version\": \"1.0.0\"}\n",
        )
        .unwrap();
        std::fs::write(&args, "").unwrap();

        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        let first = std::fs::read_to_string(&args).unwrap();
        assert!(
            first
                .lines()
                .any(|line| line.starts_with("role install") && line.contains("--force")),
            "{first}"
        );
        assert!(text.contains("requirements ask for 1.1.0"), "{text}");

        std::fs::write(
            role.join("meta").join(".galaxy_install_info"),
            "{\"version\": \"1.1.0\"}\n",
        )
        .unwrap();
        std::fs::write(&args, "").unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        let second = std::fs::read_to_string(&args).unwrap();
        assert!(
            second
                .lines()
                .any(|line| line.starts_with("role install") && !line.contains("--force")),
            "{second}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_collection_ranges_upgrade_and_exact_pins_do_not() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-galaxy-collection-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let args = root.join("galaxy-args");
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$GALAXY_TEST_ARGS"
exit 0
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            "#!/bin/sh\nexit 0\n",
        );
        let env = vec![("GALAXY_TEST_ARGS".to_string(), args.display().to_string())];
        for requirement in [
            "collections:\n  - name: ns.demo\n    version: \">=1.0.0\"\n",
            "collections:\n  - name: ns.demo\n    version: \"*\"\n",
            "collections:\n  - ns.demo\n",
        ] {
            std::fs::write(project.join("requirements.yml"), requirement).unwrap();
            std::fs::write(&args, "").unwrap();
            let output = test_ansible_wrapper(&root, &work, &project, &env);
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.status.success(), "{text}");
            let recorded = std::fs::read_to_string(&args).unwrap();
            assert!(
                recorded.lines().any(
                    |line| line.starts_with("collection install") && line.contains("--upgrade")
                ),
                "{requirement}: {recorded}"
            );
        }
        for requirement in [
            "collections:\n  - name: ns.demo\n    version: 1.1.0\n",
            "collections:\n  - ns.demo:1.1.0\n",
        ] {
            std::fs::write(project.join("requirements.yml"), requirement).unwrap();
            std::fs::write(&args, "").unwrap();
            let output = test_ansible_wrapper(&root, &work, &project, &env);
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.status.success(), "{text}");
            let recorded = std::fs::read_to_string(&args).unwrap();
            assert!(
                recorded
                    .lines()
                    .any(|line| line.starts_with("collection install")
                        && !line.contains("--upgrade")),
                "{requirement}: {recorded}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_role_pins_keep_separate_cache_sets() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-role-sets-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_role_set_bin(&root);
        let count = root.join("install-count");
        let args = root.join("galaxy-args");
        let projects: [(&str, &str); 2] = [
            ("a", "roles:\n  - name: demo\n    version: 1.0.0\n"),
            ("b", "roles:\n  - name: demo\n    version: 2.0.0\n"),
        ];
        for (name, requirements) in projects {
            let project = root.join("project").join(name);
            let work = root.join("work").join(name);
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            std::fs::write(project.join("requirements.yml"), requirements).unwrap();
        }
        let env = vec![
            ("GALAXY_TEST_ARGS".to_string(), args.display().to_string()),
            ("GALAXY_TEST_COUNT".to_string(), count.display().to_string()),
        ];
        let run = |name: &str, role: &str| {
            let output = test_ansible_wrapper(
                &root,
                &root.join("work").join(name),
                &root.join("project").join(name),
                &env,
            );
            let text = test_output_text(&output);
            assert!(output.status.success(), "{text}");
            assert!(text.contains(&format!("ROLE={role}")), "{text}");
            std::fs::read_to_string(&count)
                .unwrap_or_default()
                .lines()
                .count()
        };
        assert_eq!(run("a", "1.0.0"), 1);
        assert_eq!(run("b", "2.0.0"), 2);
        assert_eq!(run("a", "1.0.0"), 2);
        let mut versions: Vec<String> = std::fs::read_dir(root.join("roles").join("sets"))
            .unwrap()
            .flatten()
            .map(|entry| {
                std::fs::read_to_string(entry.path().join("demo/tasks/main.yml"))
                    .unwrap()
                    .trim()
                    .to_string()
            })
            .collect();
        versions.sort();
        assert_eq!(versions, ["1.0.0", "2.0.0"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_collection_pins_keep_separate_cache_sets() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-collection-sets-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_collection_set_bin(&root);
        let count = root.join("install-count");
        let args = root.join("galaxy-args");
        let projects: [(&str, &str); 2] = [
            (
                "a",
                "collections:\n  - name: acme.tools\n    version: 1.0.0\n",
            ),
            (
                "b",
                "collections:\n  - name: acme.tools\n    version: 2.0.0\n",
            ),
        ];
        for (name, requirements) in projects {
            let project = root.join("project").join(name);
            let work = root.join("work").join(name);
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            std::fs::write(project.join("requirements.yml"), requirements).unwrap();
        }
        let env = vec![
            ("GALAXY_TEST_ARGS".to_string(), args.display().to_string()),
            ("GALAXY_TEST_COUNT".to_string(), count.display().to_string()),
        ];
        let run = |name: &str, version: &str| {
            let output = test_ansible_wrapper(
                &root,
                &root.join("work").join(name),
                &root.join("project").join(name),
                &env,
            );
            let text = test_output_text(&output);
            assert!(output.status.success(), "{text}");
            assert!(text.contains(&format!("COLLECTION={version}")), "{text}");
            std::fs::read_to_string(&count)
                .unwrap_or_default()
                .lines()
                .count()
        };
        assert_eq!(run("a", "1.0.0"), 1);
        assert_eq!(run("b", "2.0.0"), 2);
        assert_eq!(run("a", "1.0.0"), 2);
        let mut versions: Vec<String> = std::fs::read_dir(root.join("collections").join("sets"))
            .unwrap()
            .flatten()
            .map(|entry| {
                std::fs::read_to_string(
                    entry
                        .path()
                        .join("ansible_collections/acme/tools/MANIFEST.json"),
                )
                .unwrap()
            })
            .map(|manifest| {
                serde_json::from_str::<serde_json::Value>(&manifest).unwrap()["collection_info"]
                    ["version"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        versions.sort();
        assert_eq!(versions, ["1.0.0", "2.0.0"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn parallel_galaxy_jobs_with_different_sets_keep_both_complete() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-parallel-sets-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_role_set_bin(&root);
        let count = root.join("install-count");
        let args = root.join("galaxy-args");
        let env = vec![
            ("GALAXY_TEST_ARGS".to_string(), args.display().to_string()),
            ("GALAXY_TEST_COUNT".to_string(), count.display().to_string()),
        ];
        let projects: [(&str, &str); 2] = [
            ("a", "roles:\n  - name: demo\n    version: 1.0.0\n"),
            ("b", "roles:\n  - name: demo\n    version: 2.0.0\n"),
        ];
        let mut children = Vec::new();
        for (name, requirements) in projects {
            let project = root.join("project").join(name);
            let work = root.join("work").join(name);
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            std::fs::write(project.join("requirements.yml"), requirements).unwrap();
            children.push(
                test_ansible_command(&root, &work, &project, &env)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .expect("wrapper"),
            );
        }
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        let mut versions: Vec<String> = std::fs::read_dir(root.join("roles").join("sets"))
            .unwrap()
            .flatten()
            .map(|entry| {
                std::fs::read_to_string(entry.path().join("demo/tasks/main.yml"))
                    .unwrap()
                    .trim()
                    .to_string()
            })
            .collect();
        versions.sort();
        assert_eq!(versions, ["1.0.0", "2.0.0"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn galaxy_sets_stay_bounded() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-bounded-sets-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        test_role_set_bin(&root);
        let count = root.join("install-count");
        let args = root.join("galaxy-args");
        let env = vec![
            ("GALAXY_TEST_ARGS".to_string(), args.display().to_string()),
            ("GALAXY_TEST_COUNT".to_string(), count.display().to_string()),
            ("KOREOGRAF_CACHE_MAX_SETS".to_string(), "2".to_string()),
        ];
        for (name, version) in [("a", "1.0.0"), ("b", "2.0.0"), ("c", "3.0.0")] {
            let project = root.join("project").join(name);
            let work = root.join("work").join(name);
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            std::fs::write(
                project.join("requirements.yml"),
                format!("roles:\n  - name: demo\n    version: {version}\n"),
            )
            .unwrap();
            let output = test_ansible_wrapper(&root, &work, &project, &env);
            assert!(output.status.success(), "{}", test_output_text(&output));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut versions: Vec<String> = std::fs::read_dir(root.join("roles").join("sets"))
            .unwrap()
            .flatten()
            .map(|entry| {
                std::fs::read_to_string(entry.path().join("demo/tasks/main.yml"))
                    .unwrap()
                    .trim()
                    .to_string()
            })
            .collect();
        versions.sort();
        assert_eq!(versions, ["2.0.0", "3.0.0"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn parallel_galaxy_jobs_with_same_set_run_together() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-parallel-same-set-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let markers = root.join("markers");
        std::fs::create_dir_all(&markers).unwrap();
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            "#!/bin/sh\nexit 0\n",
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
: > "$PLAY_MARKER_DIR/$PLAY_MARKER"
i=0
while [ ! -f "$PLAY_MARKER_DIR/$PLAY_WAIT" ]; do
  i=$((i + 1))
  if [ "$i" -ge 100 ]; then
    exit 1
  fi
  sleep 0.05
done
exit 0
"#,
        );
        let mut children = Vec::new();
        for (name, wait) in [("a", "b"), ("b", "a")] {
            let project = root.join("project").join(name);
            let work = root.join("work").join(name);
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            std::fs::write(
                project.join("requirements.yml"),
                "roles:\n  - name: demo\n    version: 1.0.0\n",
            )
            .unwrap();
            let env = vec![
                ("PLAY_MARKER_DIR".to_string(), markers.display().to_string()),
                ("PLAY_MARKER".to_string(), name.to_string()),
                ("PLAY_WAIT".to_string(), wait.to_string()),
            ];
            children.push(
                test_ansible_command(&root, &work, &project, &env)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .expect("wrapper"),
            );
        }
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        assert!(markers.join("a").is_file());
        assert!(markers.join("b").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn project_roles_run_from_the_checkout() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-project-roles-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(project.join("roles").join("demo").join("tasks")).unwrap();
        std::fs::create_dir_all(root.join("roles").join("demo").join("tasks")).unwrap();
        std::fs::write(
            project
                .join("roles")
                .join("demo")
                .join("tasks")
                .join("main.yml"),
            "project-one\n",
        )
        .unwrap();
        std::fs::write(
            root.join("roles")
                .join("demo")
                .join("tasks")
                .join("main.yml"),
            "cached-old\n",
        )
        .unwrap();
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
old_ifs=$IFS
IFS=:
for dir in $ANSIBLE_ROLES_PATH; do
  if [ -f "$dir/demo/tasks/main.yml" ]; then
    cat "$dir/demo/tasks/main.yml"
    IFS=$old_ifs
    exit 0
  fi
done
IFS=$old_ifs
exit 1
"#,
        );

        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        assert!(output.status.success(), "{text}");
        assert!(text.contains("project-one"), "{text}");
        assert!(!text.contains("cached-old"), "{text}");

        std::fs::write(
            project
                .join("roles")
                .join("demo")
                .join("tasks")
                .join("main.yml"),
            "project-two\n",
        )
        .unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        assert!(output.status.success(), "{text}");
        assert!(text.contains("project-two"), "{text}");
        assert!(!text.contains("project-one"), "{text}");
        assert_eq!(
            std::fs::read_to_string(
                root.join("roles")
                    .join("demo")
                    .join("tasks")
                    .join("main.yml")
            )
            .unwrap(),
            "cached-old\n"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn overlapping_galaxy_installs_serialize_on_the_team_cache() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-galaxy-lock-{nanos}"));
        let gate = root.join("gate");
        let overlap = root.join("overlap");
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            r#"#!/bin/sh
if ! mkdir "$GALAXY_TEST_GATE" 2>/dev/null; then
  printf 'overlap\n' >> "$GALAXY_TEST_OVERLAP"
fi
sleep 1
rmdir "$GALAXY_TEST_GATE" 2>/dev/null || true
exit 0
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            "#!/bin/sh\nexit 0\n",
        );
        let env = vec![
            ("GALAXY_TEST_GATE".to_string(), gate.display().to_string()),
            (
                "GALAXY_TEST_OVERLAP".to_string(),
                overlap.display().to_string(),
            ),
        ];
        let mut children = Vec::new();
        for index in 0..2 {
            let work = root.join(format!("work-{index}"));
            let project = root.join(format!("project-{index}"));
            std::fs::create_dir_all(&work).unwrap();
            std::fs::create_dir_all(&project).unwrap();
            std::fs::write(
                project.join("requirements.yml"),
                "collections:\n  - name: ns.demo\n",
            )
            .unwrap();
            children.push(
                test_ansible_command(&root, &work, &project, &env)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .expect("wrapper"),
            );
        }
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        assert!(root.join("collections").join(".galaxy.lock").is_file());
        assert!(!overlap.exists(), "{}", overlap.display());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn structured_capture_keeps_the_project_callbacks() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-callbacks-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("ansible.cfg"),
            "[defaults]\ncallback_plugins = /opt/project/callbacks\ncallbacks_enabled = timer\n",
        )
        .unwrap();
        write_executable(
            &root.join("bin").join("ansible-config"),
            r#"#!/bin/sh
path=$(sed -n 's/^callback_plugins *= *//p' "$KOREOGRAF_PROJECT/ansible.cfg" | head -n 1)
printf "DEFAULT_CALLBACK_PLUGIN_PATH(ansible.cfg) = ['%s']\n" "$path"
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-galaxy"),
            "#!/bin/sh\nexit 0\n",
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
printf 'CALLBACK_PLUGINS=%s\n' "$ANSIBLE_CALLBACK_PLUGINS"
printf 'CALLBACKS_ENABLED=%s\n' "${ANSIBLE_CALLBACKS_ENABLED:-unset}"
"#,
        );
        let env = vec![("ANSIBLE_CALLBACKS_ENABLED".to_string(), "timer".to_string())];
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        assert!(text.contains("CALLBACKS_ENABLED=timer"), "{text}");
        let expected = format!(
            "CALLBACK_PLUGINS={}/callback_plugins:/opt/project/callbacks",
            work.display()
        );
        assert!(text.contains(&expected), "{text}");
        assert!(!text.contains("koreograf_events"), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn collections_path_puts_the_cache_before_the_image_paths() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-collections-path-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        write_executable(
            &root.join("bin").join("ansible-config"),
            r#"#!/bin/sh
printf "COLLECTIONS_PATHS(default) = ['/opt/image/collections', '/usr/share/ansible/collections']\n"
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
printf 'COLLECTIONS_PATH=%s\n' "$ANSIBLE_COLLECTIONS_PATH"
"#,
        );
        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        let expected = format!(
            "COLLECTIONS_PATH={}:/opt/image/collections:/usr/share/ansible/collections",
            root.join("collections").display()
        );
        assert!(text.contains(&expected), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn collections_path_keeps_the_project_config_without_duplicates() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-collections-config-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("ansible.cfg"),
            "[defaults]\ncollections_path = /opt/project/collections\n",
        )
        .unwrap();
        write_executable(
            &root.join("bin").join("ansible-config"),
            r#"#!/bin/sh
path=$(sed -n 's/^collections_path *= *//p' "$KOREOGRAF_PROJECT/ansible.cfg" | head -n 1)
printf "COLLECTIONS_PATHS(%s/ansible.cfg) = ['%s', '%s', '%s', '/opt/image/collections']\n" "$KOREOGRAF_PROJECT" "$path" "$path" "$KOREOGRAF_COLLECTIONS"
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
printf 'COLLECTIONS_PATH=%s\n' "$ANSIBLE_COLLECTIONS_PATH"
"#,
        );
        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        let expected = format!(
            "COLLECTIONS_PATH={}:/opt/project/collections:/opt/image/collections\n",
            root.join("collections").display()
        );
        assert!(text.contains(&expected), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn collections_path_falls_back_without_ansible_config() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-collections-missing-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
printf 'COLLECTIONS_PATH=%s\n' "$ANSIBLE_COLLECTIONS_PATH"
"#,
        );
        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        let expected = format!(
            "COLLECTIONS_PATH={}:{}/.ansible/collections:/usr/share/ansible/collections",
            root.join("collections").display(),
            work.display()
        );
        assert!(text.contains(&expected), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn collections_path_falls_back_when_ansible_config_fails() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-collections-fail-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        write_executable(
            &root.join("bin").join("ansible-config"),
            r#"#!/bin/sh
printf "COLLECTIONS_PATHS(default) = ['/opt/image/collections']\n"
exit 1
"#,
        );
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
printf 'COLLECTIONS_PATH=%s\n' "$ANSIBLE_COLLECTIONS_PATH"
"#,
        );
        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        let expected = format!(
            "COLLECTIONS_PATH={}:{}/.ansible/collections:/usr/share/ansible/collections",
            root.join("collections").display(),
            work.display()
        );
        assert!(text.contains(&expected), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ansible_playbook_does_not_see_the_galaxy_git_credential() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-galaxy-clear-{nanos}"));
        let work = root.join("work");
        let project = root.join("project");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        write_executable(
            &root.join("bin").join("ansible-playbook"),
            r#"#!/bin/sh
status=0
printf 'ASKPASS=%s\n' "${GIT_ASKPASS:-unset}"
printf 'GITSSH=%s\n' "${GIT_SSH:-unset}"
printf 'GITSSHVARIANT=%s\n' "${GIT_SSH_VARIANT:-unset}"
printf 'USERNAME=%s\n' "${KOREOGRAF_GIT_USERNAME:-unset}"
printf 'PASSFILE=%s\n' "${KOREOGRAF_GIT_PASSWORD_FILE:-unset}"
printf 'SSHKEY=%s\n' "${KOREOGRAF_GIT_SSH_KEY:-unset}"
printf 'PASSPHRASE=%s\n' "${KOREOGRAF_GIT_KEY_PASSPHRASE_FILE:-unset}"
for path in "$KOREOGRAF_WORK"/project-* "$KOREOGRAF_WORK"/git-askpass "$KOREOGRAF_WORK"/git-ssh; do
  if [ -e "$path" ]; then
    printf 'LEFTOVER=%s\n' "$(basename "$path")"
    status=1
  fi
done
if grep -R -q 'galaxy-secret-token' "$KOREOGRAF_WORK" 2>/dev/null; then
  printf 'LEFTOVER=token\n'
  status=1
fi
exit "$status"
"#,
        );
        let secret = serde_json::json!({
            "username": "galaxy-user",
            "password": "galaxy-secret-token",
            "private_key": "test-key",
            "passphrase": "key-pass"
        });
        let mut env = Vec::new();
        galaxy_credential_env(
            &secret,
            "https://gitlab.example.com/group/repo.git",
            false,
            &work,
            &mut env,
        )
        .unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &env);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        for key in [
            "ASKPASS",
            "GITSSH",
            "GITSSHVARIANT",
            "USERNAME",
            "PASSFILE",
            "SSHKEY",
            "PASSPHRASE",
        ] {
            assert!(text.contains(&format!("{key}=unset")), "{key}: {text}");
        }
        assert!(!text.contains("LEFTOVER"), "{text}");
        assert!(!text.contains("galaxy-secret-token"), "{text}");
        assert!(!text.contains("test-key"), "{text}");

        let work = root.join("work-plain");
        let project = root.join("project-plain");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let output = test_ansible_wrapper(&root, &work, &project, &[]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        assert!(!text.contains("LEFTOVER"), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn git_output_masks_embedded_credentials() {
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(
                "printf '%s\\n' \"fatal: Authentication failed for 'https://robot:s3cret-token@gitlab.example/repo.git/'\" 'password=hunter2' >&2; exit 1",
            )
            .output()
            .expect("shell");
        let text = git_text(&output);
        assert!(!text.contains("s3cret-token"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(
            text.contains("https://[redacted]@gitlab.example/repo.git"),
            "{text}"
        );
        assert!(text.contains("password=[redacted]"), "{text}");
    }

    #[test]
    fn dubious_ownership_becomes_a_translated_message() {
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(
                "printf '%s\\n' \"fatal: detected dubious ownership in repository at '/var/lib/koreograf/checkouts/abc'\" >&2; exit 1",
            )
            .output()
            .expect("shell");
        assert_eq!(
            git_text(&output),
            "the_git_checkout_is_owned_by_another_user"
        );
    }

    #[test]
    fn git_addresses_with_userinfo_are_credentials() {
        assert!(git_address_has_credentials(
            "https://user:secret@example.com/repo.git"
        ));
        assert!(git_address_has_credentials(
            "https://token@example.com/repo.git"
        ));
        assert!(git_address_has_credentials(
            "ssh://user:secret@example.com/repo.git"
        ));
        assert!(!git_address_has_credentials(
            "ssh://git@example.com/repo.git"
        ));
        assert!(!git_address_has_credentials(
            "git@example.com:group/repo.git"
        ));
        assert_eq!(
            mask_git_url("https://user:secret@example.com/repo.git"),
            "https://[redacted]@example.com/repo.git"
        );
        assert_eq!(
            mask_git_url("https://token@example.com/repo.git"),
            "https://[redacted]@example.com/repo.git"
        );
        assert_eq!(
            mask_git_url("ssh://git@example.com/repo.git"),
            "ssh://git@example.com/repo.git"
        );
    }

    #[tokio::test]
    async fn a_failed_pull_logs_the_daemon_reason_without_stalling() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-pull-{nanos}"));
        let fail = dir.join("docker-fail");
        let ok_bin = dir.join("docker-ok");
        write_executable(
            &fail,
            r#"#!/bin/sh
i=0
while [ "$i" -lt 2000 ]; do
  printf '%s\n' 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx' >&2
  i=$((i + 1))
done
printf '%s\n' 'Error: Get "https://robot:s3cret-token@registry.example/v2/missing/manifests/nope": manifest unknown' >&2
exit 1
"#,
        );
        write_executable(
            &ok_bin,
            "#!/bin/sh\nprintf '%s\n' 'secret-line' >&2\nexit 0\n",
        );
        let fail_arg = fail.display().to_string();
        let ok_arg = ok_bin.display().to_string();
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            pull_image(&fail_arg, "missing:nope"),
        )
        .await;
        let ok = pull_image(&ok_arg, "app:latest").await;
        let _ = std::fs::remove_dir_all(&dir);
        let err = result
            .expect("pull stalled on stderr")
            .expect_err("pull fails");
        assert!(err.to_string().contains("manifest unknown"), "{err}");
        assert!(err.to_string().contains("missing:nope"), "{err}");
        assert!(err.to_string().contains("[redacted]"), "{err}");
        assert!(!err.to_string().contains("s3cret-token"), "{err}");
        assert!(ok.is_ok(), "{ok:?}");
    }

    struct StderrAfterError {
        errors: u32,
        data: Vec<u8>,
        pos: usize,
    }

    impl AsyncRead for StderrAfterError {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let this = self.get_mut();
            if this.errors > 0 {
                this.errors -= 1;
                return std::task::Poll::Ready(Err(std::io::Error::other("again")));
            }
            if this.pos >= this.data.len() {
                return std::task::Poll::Ready(Ok(()));
            }
            let n = buf.remaining().min(this.data.len() - this.pos);
            buf.put_slice(&this.data[this.pos..this.pos + n]);
            this.pos += n;
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn pull_stderr_keeps_the_reason_after_a_read_error() {
        let reader = StderrAfterError {
            errors: 1,
            data: b"noise\nError: manifest unknown\n".to_vec(),
            pos: 0,
        };
        let tail = read_stderr_tail(reader, PULL_STDERR_TAIL).await;
        let text = String::from_utf8_lossy(&tail);
        assert!(text.contains("manifest unknown"), "{text}");
    }

    #[tokio::test]
    async fn pull_stderr_stops_after_repeated_read_errors() {
        let reader = StderrAfterError {
            errors: 100,
            data: b"never\n".to_vec(),
            pos: 0,
        };
        let tail = tokio::time::timeout(
            Duration::from_secs(30),
            read_stderr_tail(reader, PULL_STDERR_TAIL),
        )
        .await;
        assert!(tail.is_ok(), "repeated read errors stalled");
    }

    #[test]
    fn merge_lets_the_event_override_defaults() {
        let base = serde_json::json!({"heal_action": "noop", "alertname": "manual"});
        let event = serde_json::json!({"alertname": "DiskSpaceLow"});
        let merged = merge_vars(&base, &event);
        assert_eq!(merged["alertname"], "DiskSpaceLow");
        assert_eq!(merged["heal_action"], "noop");
    }

    #[test]
    fn accepts_file_urls_and_rejects_traversal() {
        assert!(valid_git("file:///tmp/demo.git"));
        assert!(valid_git("https://example.com/demo.git"));
        assert!(valid_git("git@example.com:demo.git"));
        assert!(!valid_git("file:///tmp/../etc"));
        assert!(!valid_git("file:///tmp/demo.git extra"));
        assert!(!valid_git("/tmp/demo.git"));
        assert!(valid_revision("main"));
        assert!(valid_revision(""));
        assert!(!valid_revision("-rf"));
        assert!(!valid_revision("feature branch"));
    }

    #[test]
    fn rejects_path_escape() {
        assert!(check_relative("site.yml").is_ok());
        assert!(check_relative("../site.yml").is_err());
        assert!(check_relative("/etc/passwd").is_err());
    }

    #[test]
    fn a_rejected_spec_reports_the_spec_class() {
        let err = check_ansible_spec(&serde_json::json!({"diff": "maybe"})).unwrap_err();
        assert!(matches!(err, RunnerError::Spec(_)));
        assert_eq!(err.to_string(), "diff_is_yes_or_no");
    }

    #[test]
    fn an_unreadable_directory_reports_the_filesystem_class() {
        let path = std::env::temp_dir().join(format!("koreograf-missing-{}", std::process::id()));
        let err = set_private(&path).unwrap_err();
        assert!(matches!(err, RunnerError::Filesystem(_)));
    }

    #[test]
    fn a_missing_daemon_data_path_reports_the_runtime_class() {
        let err = layout_decision(None, None, true).unwrap_err();
        assert!(matches!(err, RunnerError::Runtime(_)));
        assert!(err.to_string().contains("KOREOGRAF_DATA_HOST"));
    }

    #[test]
    fn tofu_state_dir_is_per_team_and_template() {
        let team_a = Path::new("/data/cache/team-a");
        let team_b = Path::new("/data/cache/team-b");
        let a = tofu_state_dir(team_a, "tpl-1").unwrap();
        let b = tofu_state_dir(team_b, "tpl-1").unwrap();
        assert_eq!(a, team_a.join("tofu-state").join("tpl-1"));
        assert_eq!(b, team_b.join("tofu-state").join("tpl-1"));
        assert_ne!(a, b);
        assert!(tofu_state_dir(team_a, "").is_err());
        assert!(tofu_state_dir(team_a, "../tpl").is_err());
        assert!(tofu_state_dir(team_a, "tpl/other").is_err());
        assert!(tofu_state_dir(team_a, &"x".repeat(81)).is_err());
    }

    fn write_executable(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        }
    }

    fn run_wrapper(root: &Path, action: &str, state: &Path, module: &str) -> String {
        run_wrapper_files(root, action, state, module, &[])
    }

    fn run_wrapper_files(
        root: &Path,
        action: &str,
        state: &Path,
        module: &str,
        extras: &[(&str, &str)],
    ) -> String {
        let bin = root.join("bin");
        let project = root.join("project");
        let work = root.join("work");
        let module_dir = project.join("tofu");
        // Each job has its own work directory. TF_DATA_DIR lives there, so a
        // reused directory would still remember the previous backend path.
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&module_dir).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(module_dir.join("main.tf"), module).unwrap();
        for (rel, body) in extras {
            let path = module_dir.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, body).unwrap();
        }
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let output = std::process::Command::new("sh")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/wrapper.sh"))
            .env_clear()
            .env("PATH", &path)
            .env("HOME", &work)
            .env("KOREOGRAF_TOOL", "opentofu")
            .env("KOREOGRAF_ACTION", action)
            .env("KOREOGRAF_WORK", &work)
            .env("KOREOGRAF_PROJECT", &project)
            .env("KOREOGRAF_COLLECTIONS", root.join("collections"))
            .env("KOREOGRAF_ROLES", root.join("roles"))
            .env("KOREOGRAF_TOFU", root.join("plugins"))
            .env("KOREOGRAF_TOFU_STATE", state)
            .env("KOREOGRAF_INVENTORY", work.join("hosts"))
            .env("KOREOGRAF_ENTRYPOINT", "tofu")
            .env("KOREOGRAF_EXTRA", work.join("extra.json"))
            .output()
            .expect("wrapper");
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        let err = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(
            output.status.success(),
            "status {:?} stdout={text} stderr={err}",
            output.status
        );
        text
    }

    #[test]
    fn opentofu_apply_keeps_state_for_the_team_and_template() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-tofu-state-{nanos}"));
        let fake = root.join("bin").join("tofu");
        write_executable(
            &fake,
            r#"#!/bin/sh
state=""
if [ -f koreograf-local-backend.tf ]; then
  state=$(sed -n 's/.*path = "\(.*\)".*/\1/p' koreograf-local-backend.tf)
fi
printf '%s\n' "plugin=$TF_PLUGIN_CACHE_DIR"
printf '%s\n' "data=$TF_DATA_DIR"
if [ "$1" = "apply" ]; then
  if [ -n "$state" ] && [ -f "$state" ]; then
    printf '%s\n' "No changes. Your infrastructure matches the configuration."
  else
    printf '%s\n' "Apply complete! Resources: 1 added, 0 changed, 0 destroyed."
    if [ -n "$state" ]; then
      printf '%s\n' '{"version":4}' > "$state"
    fi
  fi
fi
exit 0
"#,
        );
        let module = "resource \"terraform_data\" \"marker\" {\n  input = \"koreograf\"\n}\n";
        let team_a = root.join("cache").join("team-a").join("tpl");
        let first = run_wrapper(&root, "apply", &team_a, module);
        assert!(first.contains("1 added"), "{first}");
        assert!(first.contains("no remote backend"), "{first}");
        assert!(
            first.contains(&format!(
                "OpenTofu state: {}/terraform.tfstate",
                team_a.display()
            )),
            "{first}"
        );
        assert!(
            first.contains(&format!("plugin={}", root.join("plugins").display())),
            "{first}"
        );
        let state_file = team_a.join("terraform.tfstate");
        assert!(state_file.is_file(), "state file missing");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&team_a).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700, "state directory mode {dir_mode:o}");
        }
        assert!(!state_file.starts_with(root.join("work")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&state_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "state mode {mode:o}");
        }
        let second = run_wrapper(&root, "apply", &team_a, module);
        assert!(second.contains("No changes"), "{second}");
        assert!(!second.contains("1 added"), "{second}");
        let team_b = root.join("cache").join("team-b").join("tpl");
        let other = run_wrapper(&root, "apply", &team_b, module);
        assert!(other.contains("1 added"), "{other}");
        assert!(team_b.join("terraform.tfstate").is_file());
        let remote =
            "terraform {\n  backend \"s3\" {\n    bucket = \"demo\"\n    key = \"demo\"\n  }\n}\n";
        let logged = run_wrapper(&root, "apply", &team_a, remote);
        assert!(logged.contains("does not keep a copy"), "{logged}");
        assert!(!logged.contains("no remote backend"), "{logged}");
        let stage = root
            .join("work")
            .join("tfsrc")
            .join("koreograf-local-backend.tf");
        assert!(!stage.exists(), "remote backend must not be replaced");
        let rejected = root.join("cache").join("..").join("escaped");
        let bounced = run_wrapper(&root, "apply", &rejected, module);
        assert!(bounced.contains("state path was rejected"), "{bounced}");
        assert!(!rejected.join("terraform.tfstate").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opentofu_backend_detection_stays_in_the_root_module() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-tofu-backend-{nanos}"));
        write_executable(&root.join("bin").join("tofu"), "#!/bin/sh\nexit 0\n");
        let plain = "resource \"terraform_data\" \"marker\" {\n  input = \"koreograf\"\n}\n";
        let state = root.join("cache").join("team-a").join("tpl");
        let commented = run_wrapper_files(
            &root,
            "apply",
            &state,
            "# backend \"s3\" {\n#   bucket = \"demo\"\n# }\n// backend \"gcs\" {}\n",
            &[],
        );
        assert!(commented.contains("no remote backend"), "{commented}");
        assert!(root
            .join("work")
            .join("tfsrc")
            .join("koreograf-local-backend.tf")
            .is_file());
        let nested = run_wrapper_files(
            &root,
            "apply",
            &state,
            plain,
            &[(
                "modules/child/main.tf",
                "terraform {\n  backend \"s3\" {\n    bucket = \"demo\"\n  }\n}\n",
            )],
        );
        assert!(nested.contains("no remote backend"), "{nested}");
        assert!(root
            .join("work")
            .join("tfsrc")
            .join("koreograf-local-backend.tf")
            .is_file());
        let cloud = run_wrapper_files(
            &root,
            "apply",
            &state,
            "terraform {\n  cloud {\n    organization = \"demo\"\n  }\n}\n",
            &[],
        );
        assert!(cloud.contains("does not keep a copy"), "{cloud}");
        assert!(!cloud.contains("no remote backend"), "{cloud}");
        assert!(!root
            .join("work")
            .join("tfsrc")
            .join("koreograf-local-backend.tf")
            .exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opentofu_plan_and_apply_use_json_but_init_stays_human() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-tofu-json-{nanos}"));
        let fake = root.join("bin").join("tofu");
        write_executable(&fake, "#!/bin/sh\nprintf '%s\\n' \"$*\"\n");
        let module = "terraform {\n  required_version = \">= 1.5.0\"\n}\n";
        let state = root.join("cache").join("team-a").join("tpl");
        let plan = run_wrapper(&root, "plan", &state, module);
        let init = plan
            .lines()
            .find(|line| line.starts_with("init "))
            .unwrap_or_else(|| panic!("no init line in {plan}"));
        assert!(init.contains("-no-color"), "{init}");
        assert!(!init.contains("-json"), "{init}");
        assert!(
            plan.lines()
                .any(|line| line == "plan -input=false -no-color -json"),
            "{plan}"
        );
        let apply = run_wrapper(&root, "apply", &state, module);
        assert!(
            apply
                .lines()
                .any(|line| line == "apply -input=false -auto-approve -no-color -json"),
            "{apply}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn container_mounts_the_template_state_only_for_opentofu() {
        let cache = Path::new("/data/cache/team-a");
        let stage = Path::new("/data/jobs/job/project");
        let work = Path::new("/data/jobs/job");
        let ansible = container_mounts(stage, work, cache, None, None, "tpl-1");
        assert!(ansible
            .iter()
            .all(|(_, guest, _)| guest != "/cache/tofu-state"));
        assert!(ansible
            .iter()
            .all(|(_, guest, _)| !guest.starts_with("/cache/tofu-state")));
        let state = cache.join("tofu-state").join("tpl-1");
        let tofu = container_mounts(stage, work, cache, Some(&state), None, "tpl-1");
        let mounted: Vec<_> = tofu
            .iter()
            .filter(|(_, guest, _)| guest.starts_with("/cache/tofu-state"))
            .collect();
        assert_eq!(mounted.len(), 1);
        assert_eq!(mounted[0].0, state.display().to_string());
        assert_eq!(mounted[0].1, "/cache/tofu-state/tpl-1");
        assert!(!mounted[0].2);
    }

    #[test]
    fn container_mounts_the_fact_cache_only_when_the_job_has_one() {
        let cache = Path::new("/data/cache/team-a");
        let stage = Path::new("/data/jobs/job/project");
        let work = Path::new("/data/jobs/job");
        let plain = container_mounts(stage, work, cache, None, None, "tpl-1");
        assert!(plain
            .iter()
            .all(|(_, guest, _)| !guest.starts_with("/cache/facts")));
        let facts = cache.join("facts").join("inventory-x");
        let cached = container_mounts(
            stage,
            work,
            cache,
            None,
            Some((&facts, "/cache/facts/inventory-x")),
            "tpl-1",
        );
        let mounted: Vec<_> = cached
            .iter()
            .filter(|(_, guest, _)| guest.starts_with("/cache/facts"))
            .collect();
        assert_eq!(mounted.len(), 1);
        assert_eq!(mounted[0].0, facts.display().to_string());
        assert_eq!(mounted[0].1, "/cache/facts/inventory-x");
        assert!(!mounted[0].2);
    }

    #[test]
    fn opentofu_apply_is_a_no_op_the_second_time() {
        let tofu = std::process::Command::new("tofu")
            .arg("version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !tofu {
            eprintln!("tofu is not installed; the live state test was skipped");
            return;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-tofu-live-{nanos}"));
        let module = "terraform {\n  required_version = \">= 1.5.0\"\n}\nresource \"terraform_data\" \"marker\" {\n  input = \"koreograf\"\n}\n";
        let team_a = root.join("cache").join("team-a").join("tpl");
        let planned = run_wrapper(&root, "plan", &team_a, module);
        assert!(planned.contains("\"type\":\"planned_change\""), "{planned}");
        assert!(planned.contains("\"add\":1"), "{planned}");
        let first = run_wrapper(&root, "apply", &team_a, module);
        assert!(first.contains("\"operation\":\"apply\""), "{first}");
        assert!(first.contains("\"add\":1"), "{first}");
        let second = run_wrapper(&root, "apply", &team_a, module);
        assert!(
            second.contains("Apply complete! Resources: 0 added, 0 changed, 0 destroyed."),
            "{second}"
        );
        assert!(second.contains("\"add\":0"), "{second}");
        let replanned = run_wrapper(&root, "plan", &team_a, module);
        assert!(
            replanned.contains("Plan: 0 to add, 0 to change, 0 to destroy."),
            "{replanned}"
        );
        assert!(replanned.contains("\"add\":0"), "{replanned}");
        assert!(team_a.join("terraform.tfstate").is_file());
        let team_b = root.join("cache").join("team-b").join("tpl");
        let other = run_wrapper(&root, "apply", &team_b, module);
        assert!(other.contains("\"operation\":\"apply\""), "{other}");
        assert!(other.contains("\"add\":1"), "{other}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn recap_replaces_fatal_lines_with_failed_hosts() {
        let mut stored = String::new();
        for line in [
            "fatal: [ghost]: FAILED! => {\"msg\": \"no\"}",
            "fatal: [web-1]: UNREACHABLE! => {}",
            "PLAY RECAP *********************************************************************",
            "web-1                      : ok=1    changed=0    unreachable=0    failed=1    skipped=0    rescued=0    ignored=0",
            "db-1                       : ok=1    changed=0    unreachable=1    failed=0    skipped=0    rescued=0    ignored=0",
            "ok-1                       : ok=2    changed=0    unreachable=0    failed=0    skipped=1    rescued=0    ignored=0",
        ] {
            if let Some(next) = observe_host_line(&stored, line) {
                stored = next;
            }
        }
        assert_eq!(
            failed_host_names(&stored),
            vec!["web-1".to_string(), "db-1".to_string()]
        );
        let limit = limit_from_hosts(&failed_host_names(&stored)).unwrap();
        assert_eq!(limit, "web-1,db-1");
        let params = parameters_with_limit(r#"{"spec":{"tags":"ping"}}"#, &limit).unwrap();
        let parsed: Value = serde_json::from_str(&params).unwrap();
        assert_eq!(parsed["spec"]["limit"], "web-1,db-1");
        assert_eq!(parsed["spec"]["tags"], "ping");
        assert!(limit_from_hosts(&["all:&rest".into()]).is_err());
    }

    #[test]
    fn fatal_lines_stay_when_the_recap_never_arrives() {
        let stored = observe_host_line("", "fatal: [web-1]: FAILED! => {}").unwrap();
        assert_eq!(failed_host_names(&stored), vec!["web-1".to_string()]);
        assert!(observe_host_line(&stored, "ok: [web-1]").is_none());
    }

    #[test]
    fn output_limit_keeps_three_quarters_and_a_quarter() {
        assert_eq!(output_split(8_000), (6_000, 2_000));
        assert_eq!(output_split(100), (75, 25));
    }

    #[test]
    fn output_tail_stays_within_the_byte_cap() {
        let mut kept = OutputTail::with_byte_cap(8_000, 64);
        for i in 0..8_100 {
            let line = format!("row-{i:05}-xxxxxxxx");
            if let Some(stored) = kept.accept(line) {
                assert!(stored.starts_with("row-"), "{stored}");
            }
        }
        assert!(kept.tail_bytes <= 64, "{}", kept.tail_bytes);
        assert!(kept.omitted > 0);
        assert!(kept.accept("MARKER-TAIL-19".into()).is_none());
        assert!(kept.tail_bytes <= 64, "{}", kept.tail_bytes);
        assert_eq!(kept.tail.back().map(String::as_str), Some("MARKER-TAIL-19"));
        assert!(kept.tail.iter().all(|line| line.len() <= 64));
    }

    #[tokio::test]
    async fn oversized_stdout_keeps_the_tail_and_the_failed_hosts() {
        let state = output_state(8_000);
        insert_output_job(&state, "job-1");
        state.metrics.begin(&JobMeta {
            job_id: "job-1",
            team_id: "team",
            tool: "ansible",
            playbook: "site.yml",
            template: "Overflow",
        });
        let mut lines = Vec::new();
        for i in 1..=8_010 {
            lines.push(format!("bulk-{i}"));
        }
        lines[6_000] = "TASK [hidden.role : drop]".into();
        lines[6_001] = "ok: [h1]".into();
        lines.push("TASK [kept.role : stay]".into());
        lines.push("ok: [h2]".into());
        lines.push("fatal: [ghost]: FAILED! => {}".into());
        lines.push("PLAY RECAP".into());
        lines.push(
            "web-9 : ok=1    changed=0    unreachable=0    failed=1    skipped=0    rescued=0    ignored=0"
                .into(),
        );
        lines.push("MARKER-TAIL-19".into());
        let body = lines.join("\n") + "\n";
        pump(
            state.clone(),
            "job-1".into(),
            "stdout".into(),
            std::io::Cursor::new(body.into_bytes()),
            8_000,
            None,
        )
        .await;
        let text = event_text(&state, "job-1");
        assert!(text.contains("MARKER-TAIL-19"), "{text}");
        assert!(text.contains("bulk-1\n"), "{text}");
        assert!(text.contains("bulk-6000\n"), "{text}");
        assert!(
            text.contains("Omitted 16 lines (limit 8000; kept the first 6000 and the last 2000)."),
            "{text}"
        );
        assert!(!text.contains("bulk-6016"), "{text}");
        let head_at = text.find("bulk-6000").expect("head");
        let omit_at = text.find("Omitted 16 lines").expect("omission");
        let tail_at = text.find("bulk-6017").expect("tail");
        assert!(head_at < omit_at && omit_at < tail_at);
        let hosts = {
            let db = state.db().unwrap();
            let job = crate::features::jobs::store::job(&db, "job-1")
                .unwrap()
                .unwrap();
            failed_host_names(&job.failed_hosts)
        };
        assert_eq!(hosts, vec!["web-9".to_string()]);
        let metrics = state.metrics.render(&[], 0);
        assert!(metrics.contains("role=\"hidden.role\""), "{metrics}");
        assert!(metrics.contains("role=\"kept.role\""), "{metrics}");
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[tokio::test]
    async fn structured_ansible_events_stay_on_their_own_stream() {
        let state = output_state(8_000);
        insert_output_job(&state, "job-structured");
        let work = state.cfg.data_dir.join("jobs").join("job-structured");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(
            work.join(crate::ansible_events::FILE),
            concat!(
                "{\"type\":\"play_start\",\"play\":\"Site\",\"index\":1}\n",
                "{\"type\":\"task_start\",\"play\":\"Site\",\"play_index\":1,\"index\":1,\"task\":\"Deploy\"}\n",
                "{\"type\":\"host_result\",\"play\":\"Site\",\"play_index\":1,\"index\":1,\"task\":\"Deploy\",\"host\":\"web-1\",\"status\":\"failed\",\"duration\":1.5,\"msg\":\"boom\"}\n",
                "{\"type\":\"playbook_end\"}\n"
            ),
        )
        .unwrap();
        let tailer = crate::ansible_events::Tailer::start(
            state.clone(),
            "job-structured".into(),
            work,
            state.cfg.data_dir.clone(),
        );
        tailer.finish().await;
        let db = state.db().unwrap();
        let structured =
            crate::features::jobs::store::ansible_events_after(&db, "job-structured", 0, 10)
                .unwrap();
        assert_eq!(structured.len(), 4, "events: {structured:?}");
        assert!(structured
            .iter()
            .all(|event| event.stream == crate::ansible_events::STREAM));
        assert!(structured[2].line.contains("\"status\":\"failed\""));
        assert!(
            crate::features::jobs::store::events_after(&db, "job-structured", 0, 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            crate::features::jobs::store::events_all_after(&db, "job-structured", 0, 10)
                .unwrap()
                .len(),
            4
        );
        drop(db);
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[tokio::test]
    async fn structured_tofu_events_stay_on_their_own_stream_and_keep_a_human_log() {
        let state = output_state(8_000);
        insert_output_job(&state, "job-tofu");
        let work = state.cfg.data_dir.join("jobs").join("job-tofu");
        let body = concat!(
            "OpenTofu was initialized.\n",
            "{\"type\":\"version\",\"@message\":\"OpenTofu v1.8.0\"}\n",
            "{\"type\":\"planned_change\",\"@message\":\"terraform_data.web: Plan to create\",\"change\":{\"resource\":{\"addr\":\"terraform_data.web\"},\"action\":\"create\"}}\n",
            "{\"type\":\"change_summary\",\"changes\":{\"add\":1,\"change\":0,\"remove\":0,\"operation\":\"plan\"}}\n",
            "{\"type\":\"diagnostic\",\"diagnostic\":{\"severity\":\"warning\",\"summary\":\"failed in ",
        );
        let body = format!(
            "{body}{}/project\"}}}}\n{{\"type\":\"outputs\",\"outputs\":{{\"message\":{{\"sensitive\":false,\"value\":\"hello\"}},\"secret\":{{\"sensitive\":true,\"value\":\"hunter2\"}}}}}}\nWRAPPER MARKER\n",
            work.display()
        );
        pump(
            state.clone(),
            "job-tofu".into(),
            "stdout".into(),
            std::io::Cursor::new(body.into_bytes()),
            8_000,
            Some(crate::tofu_events::scrub_paths(&work, &state.cfg.data_dir)),
        )
        .await;
        let text = event_text(&state, "job-tofu");
        assert!(text.contains("OpenTofu was initialized."), "{text}");
        assert!(text.contains("OpenTofu v1.8.0"), "{text}");
        assert!(
            text.contains("terraform_data.web: Plan to create"),
            "{text}"
        );
        assert!(text.contains("1 to add"), "{text}");
        assert!(text.contains("[work]/project"), "{text}");
        assert!(
            !text.contains(work.display().to_string().as_str()),
            "{text}"
        );
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("\"@level\""), "{text}");
        assert!(!text.contains("\"type\":"), "{text}");
        assert!(text.contains("Output message: hello"), "{text}");
        assert!(text.contains("Output secret: (sensitive value)"), "{text}");
        assert!(text.contains("WRAPPER MARKER"), "{text}");
        let db = state.db().unwrap();
        let events =
            crate::features::jobs::store::tofu_events_after(&db, "job-tofu", 0, 20).unwrap();
        assert_eq!(events.len(), 4, "events: {events:?}");
        assert!(events
            .iter()
            .all(|event| event.stream == crate::tofu_events::STREAM));
        assert!(!events.iter().any(|event| event.line.contains("hunter2")));
        assert!(
            crate::features::jobs::store::events_after(&db, "job-tofu", 0, 20)
                .unwrap()
                .iter()
                .all(|event| event.stream == "stdout")
        );
        drop(db);
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[tokio::test]
    async fn a_short_log_is_stored_without_an_omission_line() {
        let state = output_state(8_000);
        insert_output_job(&state, "job-short");
        pump(
            state.clone(),
            "job-short".into(),
            "stdout".into(),
            std::io::Cursor::new(b"one\ntwo\nthree\n".to_vec()),
            8_000,
            None,
        )
        .await;
        let text = event_text(&state, "job-short");
        assert_eq!(text, "one\ntwo\nthree");
        assert!(!text.contains("Omitted"));
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[tokio::test]
    async fn job_end_flushes_the_last_output_batch_in_order() {
        let state = output_state(8_000);
        insert_output_job(&state, "job-batch");
        let body: String = (1..=120).map(|i| format!("row-{i:03}\n")).collect();
        pump(
            state.clone(),
            "job-batch".into(),
            "stdout".into(),
            std::io::Cursor::new(body.into_bytes()),
            8_000,
            None,
        )
        .await;
        let db = state.db().unwrap();
        let events = crate::features::jobs::store::events_after(&db, "job-batch", 0, 200).unwrap();
        let lines: Vec<&str> = events.iter().map(|event| event.line.as_str()).collect();
        assert_eq!(events.len(), 120);
        assert_eq!(lines.first(), Some(&"row-001"));
        assert_eq!(lines.last(), Some(&"row-120"));
        assert!(events.windows(2).all(|pair| pair[0].id < pair[1].id));
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[tokio::test]
    async fn a_partial_line_survives_a_flush_tick() {
        use tokio::io::AsyncWriteExt;

        let state = output_state(8_000);
        insert_output_job(&state, "job-partial");
        let (mut writer, reader) = tokio::io::duplex(64);
        let writing = tokio::spawn(async move {
            writer.write_all(b"first-half-").await.unwrap();
            writer.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(700)).await;
            writer.write_all(b"second-half\n").await.unwrap();
            writer.shutdown().await.unwrap();
        });
        pump(
            state.clone(),
            "job-partial".into(),
            "stdout".into(),
            reader,
            8_000,
            None,
        )
        .await;
        writing.await.unwrap();
        let text = event_text(&state, "job-partial");
        assert_eq!(text, "first-half-second-half");
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[tokio::test]
    async fn a_daemon_layout_keeps_the_host_path_out_of_the_job_log() {
        let host_data = PathBuf::from("/var/lib/docker/volumes/test_kg-ee-data/_data");
        let state = output_state_with_host(8_000, Some(host_data.clone()));
        insert_output_job(&state, "job-host-path");
        let work = state.cfg.data_dir.join("jobs").join("job-host-path");
        let stage = work.join("stage");
        let cache = state.cfg.data_dir.join("cache");
        for dir in [
            &stage,
            &work,
            &cache.join("collections"),
            &cache.join("roles"),
            &cache.join("tofu"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let bin = state.cfg.data_dir.join("fake-docker");
        write_executable(
            &bin,
            r#"#!/bin/sh
if [ "$1" = "run" ]; then
  for arg in "$@"; do
    if [ "$arg" = "cat" ]; then
      printf '%s\n' 'root:x:0:0:root:/root:/bin/sh'
      exit 0
    fi
  done
fi
exit 0
"#,
        );
        let environment = Environment {
            id: "env".into(),
            team_id: None,
            organization_id: None,
            name: "Test".into(),
            tool: "ansible".into(),
            image: "quay.io/ansible/awx-ee:latest".into(),
            pull_policy: "never".into(),
            network: String::new(),
            description: String::new(),
            created_at: String::new(),
            scope: String::new(),
            organization_name: String::new(),
            team_name: String::new(),
        };
        let run = ContainerRun {
            bin: bin.to_str().unwrap(),
            environment: &environment,
            work: &work,
            stage: &stage,
            cache: &cache,
            env: &[],
            timeout_secs: 30,
            output_lines: 8_000,
            tofu_state: None,
            fact_cache: None,
            template_id: "tpl",
            tofu_scrub: None,
        };
        run_container(&state, "job-host-path", run)
            .await
            .expect("run");
        let text = event_text(&state, "job-host-path");
        assert!(
            text.contains("The container daemon can see the data directory."),
            "{text}"
        );
        assert!(!text.contains(host_data.to_str().unwrap()), "{text}");
        assert!(!text.contains("/var/lib/docker"), "{text}");
        assert!(!text.contains("test_kg-ee-data"), "{text}");
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[tokio::test]
    async fn cancel_still_discards_the_rest_of_the_log() {
        let state = output_state(8_000);
        insert_output_job(&state, "job-cancel");
        state
            .canceled
            .lock()
            .unwrap()
            .insert("job-cancel".to_string());
        let body = "bulk-1\nfatal: [ghost]: FAILED! => {}\nweb-9 : ok=1 changed=0 unreachable=0 failed=1 skipped=0 rescued=0 ignored=0\n";
        pump(
            state.clone(),
            "job-cancel".into(),
            "stdout".into(),
            std::io::Cursor::new(body.as_bytes().to_vec()),
            8_000,
            None,
        )
        .await;
        let text = event_text(&state, "job-cancel");
        assert_eq!(
            text,
            "Further output is discarded because the job was canceled."
        );
        let hosts = {
            let db = state.db().unwrap();
            let job = crate::features::jobs::store::job(&db, "job-cancel")
                .unwrap()
                .unwrap();
            failed_host_names(&job.failed_hosts)
        };
        assert!(hosts.is_empty(), "{hosts:?}");
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    fn output_state(lines: u64) -> Shared {
        output_state_with_host(lines, None)
    }

    fn output_state_with_host(lines: u64, data_host: Option<PathBuf>) -> Shared {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-output-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        crate::boot(crate::Config {
            bind: "127.0.0.1:0".into(),
            data_dir: dir,
            web_dir: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web"),
            examples_dir: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples"),
            admin_user: "admin".into(),
            admin_password: Some("test-admin-pass".into()),
            runner: crate::config::RunnerMode::Local,
            container_image: false,
            job_timeout_secs: 60,
            job_output_lines: lines,
            job_log_retention_days: 30,
            workflow_run_retention_days: 90,
            hook_delivery_retention_days: 30,
            max_concurrent_jobs: 4,
            max_concurrent_jobs_per_team: 4,
            local_jobs: crate::config::LocalJobs::All,
            project_roots: Vec::new(),
            smtp: None,
            hsts: false,
            cookie_secure: crate::config::CookieSecure::Auto,
            trusted_proxy: false,
            mcp: true,
            public_url: Vec::new(),
            data_host,
            ldap: None,
        })
        .expect("boot")
    }

    fn insert_output_job(state: &Shared, id: &str) {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_job(
            &db,
            &db::Job {
                id: id.into(),
                team_id: "team".into(),
                template_id: None,
                workflow_job_id: None,
                workflow_node_id: None,
                name: "Overflow".into(),
                tool: "ansible".into(),
                status: "running".into(),
                extra_vars: "{}".into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                started_at: None,
                finished_at: None,
                created_at: "2026-01-01T00:00:00Z".into(),
                parameters: "{}".into(),
                failed_hosts: "[]".into(),
            },
        )
        .unwrap();
    }

    fn event_text(state: &Shared, job_id: &str) -> String {
        let db = state.db().unwrap();
        let mut after = 0;
        let mut lines = Vec::new();
        loop {
            let batch =
                crate::features::jobs::store::events_after(&db, job_id, after, 500).unwrap();
            if batch.is_empty() {
                break;
            }
            for event in &batch {
                after = event.id;
                lines.push(event.line.clone());
            }
            if batch.len() < 500 {
                break;
            }
        }
        lines.join("\n")
    }

    #[test]
    fn an_empty_vault_id_reaches_ansible_playbook() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-vault-{nanos}"));
        let bin = root.join("bin");
        let project = root.join("project");
        let work = root.join("work");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let fake = bin.join("ansible-playbook");
        std::fs::write(&fake, "#!/bin/sh\nprintf '%s\\n' \"$*\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&fake).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake, perms).unwrap();
        }
        let default_pass = work.join("default.pass");
        let prod_pass = work.join("prod.pass");
        let unnamed = vault_list_line("", &default_pass.display().to_string()).unwrap();
        let named = vault_list_line("prod", &prod_pass.display().to_string()).unwrap();
        assert!(unnamed.starts_with('|'), "{unnamed}");
        assert!(vault_list_line("bad|id", "/tmp/vault.pass").is_err());
        let list = work.join("vault.list");
        std::fs::write(&list, format!("{unnamed}\n{named}\n")).unwrap();
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let output = std::process::Command::new("sh")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/wrapper.sh"))
            .env_clear()
            .env("PATH", &path)
            .env("KOREOGRAF_TOOL", "ansible")
            .env("KOREOGRAF_WORK", &work)
            .env("KOREOGRAF_PROJECT", &project)
            .env("KOREOGRAF_COLLECTIONS", root.join("collections"))
            .env("KOREOGRAF_ROLES", root.join("roles"))
            .env("KOREOGRAF_TOFU", root.join("tofu"))
            .env("KOREOGRAF_INVENTORY", work.join("hosts"))
            .env("KOREOGRAF_ENTRYPOINT", "site.yml")
            .env("KOREOGRAF_EXTRA", work.join("extra.json"))
            .env("KOREOGRAF_VAULT_LIST", &list)
            .output()
            .expect("wrapper");
        let text = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "status {:?} stdout={text} stderr={err}",
            output.status
        );
        assert!(
            text.contains(&format!("--vault-password-file {}", default_pass.display())),
            "{text}"
        );
        assert!(
            text.contains(&format!("--vault-id prod@{}", prod_pass.display())),
            "{text}"
        );
        assert!(text.contains("Starting:"), "{text}");
        assert!(!text.contains("Starte:"), "{text}");
        assert!(!text.contains("Shell-Skript"), "{text}");
        assert!(!text.contains("Unbekanntes Werkzeug"), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_wrapper_configures_the_fact_cache_only_when_the_job_asks_for_it() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-fact-cache-{nanos}"));
        let bin = root.join("bin");
        let project = root.join("project");
        let work = root.join("work");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        write_executable(
            &bin.join("ansible-playbook"),
            r#"#!/bin/sh
printf 'PLUGIN=%s\n' "${ANSIBLE_CACHE_PLUGIN:-}"
printf 'CONNECTION=%s\n' "${ANSIBLE_CACHE_PLUGIN_CONNECTION:-}"
printf 'TIMEOUT=%s\n' "${ANSIBLE_CACHE_PLUGIN_TIMEOUT:-}"
printf 'GATHERING=%s\n' "${ANSIBLE_GATHERING:-}"
"#,
        );
        let run = |cache: Option<&Path>| {
            let mut cmd = test_ansible_command(&root, &work, &project, &[]);
            if let Some(cache) = cache {
                cmd.env("KOREOGRAF_FACT_CACHE", cache);
            }
            cmd.output().expect("wrapper")
        };
        let plain = run(None);
        let plain_text = String::from_utf8_lossy(&plain.stdout);
        assert!(plain.status.success(), "{plain_text}");
        assert!(plain_text.contains("PLUGIN=\n"), "{plain_text}");
        assert!(plain_text.contains("CONNECTION=\n"), "{plain_text}");
        assert!(plain_text.contains("GATHERING=\n"), "{plain_text}");

        let cache = root.join("facts");
        let cached = run(Some(&cache));
        let cached_text = String::from_utf8_lossy(&cached.stdout);
        assert!(cached.status.success(), "{cached_text}");
        assert!(cached_text.contains("PLUGIN=jsonfile\n"), "{cached_text}");
        assert!(
            cached_text.contains(&format!("CONNECTION={}\n", cache.display())),
            "{cached_text}"
        );
        assert!(cached_text.contains("TIMEOUT=86400\n"), "{cached_text}");
        assert!(cached_text.contains("GATHERING=smart\n"), "{cached_text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_fact_cache_serves_the_first_server_outside_the_limit() {
        if !ansible_available("ansible-playbook") {
            return;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-fact-run-{nanos}"));
        let bin = root.join("bin");
        let project = root.join("project");
        let work = root.join("work");
        let cache = root.join("facts");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(
            work.join("hosts"),
            "[servers]\nserver ansible_connection=local\n\n[agents]\nagent ansible_connection=local\n",
        )
        .unwrap();
        std::fs::write(
            project.join("gather.yml"),
            "- hosts: all\n  gather_facts: true\n",
        )
        .unwrap();
        std::fs::write(
            project.join("assert.yml"),
            "\
- hosts: all
  gather_facts: true
  tasks:
    - ansible.builtin.assert:
        that:
          - (hostvars[groups['servers'][0]].ansible_facts.default_ipv4.address | length) > 0
",
        )
        .unwrap();
        std::fs::write(work.join("extra.yml"), "{}\n").unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let run = |entry: &str, limit: &str, cache: Option<&Path>| {
            let mut cmd = std::process::Command::new("sh");
            cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/wrapper.sh"))
                .env_clear()
                .current_dir(&work)
                .env("PATH", &path)
                .env("HOME", &work)
                .env("KOREOGRAF_TOOL", "ansible")
                .env("KOREOGRAF_WORK", &work)
                .env("KOREOGRAF_PROJECT", &project)
                .env("KOREOGRAF_COLLECTIONS", root.join("collections"))
                .env("KOREOGRAF_ROLES", root.join("roles"))
                .env("KOREOGRAF_TOFU", root.join("tofu"))
                .env("KOREOGRAF_INVENTORY", work.join("hosts"))
                .env("KOREOGRAF_ENTRYPOINT", entry)
                .env("KOREOGRAF_EXTRA", work.join("extra.yml"))
                .env("KOREOGRAF_LIMIT", limit)
                .env("ANSIBLE_DEPRECATION_WARNINGS", "false");
            if let Some(cache) = cache {
                cmd.env("KOREOGRAF_FACT_CACHE", cache);
            }
            cmd.output().expect("wrapper")
        };

        let gathered = run("gather.yml", "servers", Some(&cache));
        assert!(
            gathered.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&gathered.stdout),
            String::from_utf8_lossy(&gathered.stderr)
        );
        let cached = run("assert.yml", "agents", Some(&cache));
        assert!(
            cached.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&cached.stdout),
            String::from_utf8_lossy(&cached.stderr)
        );
        let plain = run("assert.yml", "agents", None);
        assert!(
            !plain.status.success(),
            "without the cache the server has no facts for the agent"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn runner_env_wins_over_extra_vars() {
        let extra = serde_json::json!({
            "KOREOGRAF_ENTRYPOINT": "/tmp/evil.sh",
            "PATH": "/tmp/evil",
            "LD_PRELOAD": "/tmp/lib.so",
            "alertname": "DiskFull"
        });
        let mut env = Vec::new();
        export_plain_vars(&extra, &mut env);
        assert!(env
            .iter()
            .any(|(key, value)| key == "alertname" && value == "DiskFull"));
        assert!(!env.iter().any(|(key, _)| key == "KOREOGRAF_ENTRYPOINT"));
        assert!(!env.iter().any(|(key, _)| key == "PATH"));
        assert!(!env.iter().any(|(key, _)| key == "LD_PRELOAD"));
        env.extend(base_env(false, Path::new("/work")));
        env.push(("KOREOGRAF_ENTRYPOINT".into(), "health.sh".into()));
        let entry = env
            .iter()
            .rev()
            .find(|(key, _)| key == "KOREOGRAF_ENTRYPOINT")
            .expect("entrypoint");
        assert_eq!(entry.1, "health.sh");
    }

    #[test]
    fn ansible_extra_vars_are_unsafe_yaml() {
        let extra = serde_json::json!({
            "alertname": "{{ lookup('pipe', 'id') }}",
            "count": 2,
            "ok": true,
            "missing": null,
            "labels": {"instance": "web-1"},
            "hosts": ["a"],
            "empty_object": {},
            "empty_array": [],
            "nested_empty": [{}]
        });
        let yaml = ansible_extra_yaml(&extra);
        assert!(yaml.starts_with("---\n"), "{yaml}");
        assert!(
            yaml.contains("alertname: !unsafe '{{ lookup(''pipe'', ''id'') }}'"),
            "{yaml}"
        );
        assert!(yaml.contains("count: 2"), "{yaml}");
        assert!(yaml.contains("ok: true"), "{yaml}");
        assert!(yaml.contains("missing: null"), "{yaml}");
        assert!(yaml.contains("instance: !unsafe 'web-1'"), "{yaml}");
        assert!(yaml.contains("- !unsafe 'a'"), "{yaml}");
        assert!(yaml.contains("empty_object: {}\n"), "{yaml}");
        assert!(yaml.contains("empty_array: []\n"), "{yaml}");
        assert!(yaml.contains("nested_empty:\n  - {}\n"), "{yaml}");
        assert!(!yaml.contains("lookup('pipe'"), "{yaml}");
    }

    #[test]
    fn scrub_removes_secret_files_and_keeps_notes() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let work = std::env::temp_dir().join(format!("koreograf-scrub-{nanos}"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("ssh_key"), "secret\n").unwrap();
        std::fs::write(work.join("0-connection.pass"), "secret\n").unwrap();
        std::fs::write(work.join("git-askpass"), "secret\n").unwrap();
        std::fs::write(work.join("git-ssh"), "secret\n").unwrap();
        std::fs::write(work.join("notes.txt"), "keep\n").unwrap();
        std::fs::write(work.join("extra.json"), "{}\n").unwrap();
        scrub_work_dir(&work);
        assert!(!work.join("ssh_key").exists());
        assert!(!work.join("0-connection.pass").exists());
        assert!(!work.join("git-askpass").exists());
        assert!(!work.join("git-ssh").exists());
        assert_eq!(
            std::fs::read_to_string(work.join("notes.txt")).unwrap(),
            "keep\n"
        );
        assert!(work.join("extra.json").exists());
        let _ = std::fs::remove_dir_all(work);
    }

    #[test]
    fn scrub_reports_a_secret_file_it_cannot_remove() {
        use std::os::unix::fs::PermissionsExt;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let work = std::env::temp_dir().join(format!("koreograf-scrub-readonly-{nanos}"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("ssh_key"), "secret\n").unwrap();
        std::fs::write(work.join("notes.txt"), "keep\n").unwrap();
        let mut perms = std::fs::metadata(&work).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(&work, perms).unwrap();
        let failed = scrub_work_dir(&work);
        if !nix::unistd::Uid::effective().is_root() {
            assert_eq!(failed, 1);
            assert!(work.join("ssh_key").exists());
        }
        assert_eq!(
            std::fs::read_to_string(work.join("notes.txt")).unwrap(),
            "keep\n"
        );
        let mut perms = std::fs::metadata(&work).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&work, perms).unwrap();
        let _ = std::fs::remove_dir_all(work);
    }

    #[test]
    fn scrub_removes_files_from_every_credential_kind() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("koreograf-scrub-root-{nanos}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, "keep-outside\n").unwrap();
        std::fs::write(work.join("notes.txt"), "keep\n").unwrap();
        std::fs::write(work.join("future.secret"), "new-kind\n").unwrap();
        let mut written = std::collections::BTreeSet::new();
        for kind in crate::features::credentials::KINDS {
            let prepared =
                crate::features::credentials::prepare(kind, &sample_secret(kind), false, &work)
                    .unwrap_or_else(|err| panic!("{kind}: {err}"));
            for (name, body) in prepared.files {
                write_secret(&work.join(&name), &body)
                    .unwrap_or_else(|err| panic!("{name}: {err}"));
                written.insert(name);
            }
        }
        write_secret(&work.join("vault.list"), "prod|/tmp/vault.pass").unwrap();
        write_env_file(
            &work.join("container.env"),
            &[("TOKEN".into(), "value".into())],
        )
        .unwrap();
        written.insert("vault.list".into());
        written.insert("container.env".into());
        for required in ["ssh_key", "vault.pass", "git.pass", "gce.json", "auth.json"] {
            assert!(
                written.contains(required),
                "missing {required} in {written:?}"
            );
        }
        use std::io::Write;
        let mut manifest = std::fs::OpenOptions::new()
            .append(true)
            .open(work.join(SECRET_MANIFEST))
            .unwrap();
        writeln!(manifest, "future.secret").unwrap();
        writeln!(manifest, "../outside.txt").unwrap();
        writeln!(manifest, "/etc/passwd").unwrap();
        scrub_work_dir(&work);
        for name in &written {
            assert!(!work.join(name).exists(), "{name} was left behind");
        }
        assert!(!work.join("future.secret").exists());
        assert!(!work.join(SECRET_MANIFEST).exists());
        assert_eq!(
            std::fs::read_to_string(work.join("notes.txt")).unwrap(),
            "keep\n"
        );
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep-outside\n");
        let _ = std::fs::remove_dir_all(root);
    }

    fn sample_secret(kind: &str) -> serde_json::Value {
        match kind {
            "ssh" => serde_json::json!({
                "username": "alice",
                "password": "pw",
                "private_key": "test-key",
                "passphrase": "pp",
                "become_method": "sudo",
                "become_username": "root",
                "become_password": "bp"
            }),
            "vault" => serde_json::json!({"password": "vault", "vault_id": "prod"}),
            "scm" => serde_json::json!({
                "username": "git",
                "password": "pw",
                "private_key": "test-key",
                "passphrase": "pp"
            }),
            "net" => serde_json::json!({
                "username": "net",
                "password": "pw",
                "private_key": "test-key",
                "authorize_password": "auth"
            }),
            "aws" => serde_json::json!({
                "access_key": "AKIA",
                "secret_key": "secret",
                "security_token": "tok"
            }),
            "azure" => serde_json::json!({
                "subscription_id": "sub",
                "client_id": "client",
                "secret": "secret",
                "tenant": "tenant"
            }),
            "gce" => serde_json::json!({"service_account": "{\"type\":\"service_account\"}"}),
            "vmware" => serde_json::json!({
                "host": "vcenter.example",
                "username": "user",
                "password": "pw"
            }),
            "openstack" => serde_json::json!({
                "auth_url": "https://cloud.example",
                "username": "user",
                "password": "pw",
                "project": "demo",
                "domain": "Default"
            }),
            "registry" => serde_json::json!({
                "host": "ghcr.io",
                "username": "user",
                "password": "pw"
            }),
            "github" | "gitlab" => serde_json::json!({"token": "token-value"}),
            "galaxy" => serde_json::json!({
                "token": "token-value",
                "url": "https://galaxy.example"
            }),
            "kubernetes" => {
                serde_json::json!({"host": "https://k8s.example", "token": "token-value"})
            }
            "insights" => serde_json::json!({"username": "user", "password": "pw"}),
            "env" => serde_json::json!({"CUSTOM_TOKEN": "value"}),
            "netbox" => serde_json::json!({
                "token": "token-value",
                "url": "https://netbox.example"
            }),
            other => panic!("add a sample secret for {other}"),
        }
    }

    #[test]
    fn path_projects_reject_sensitive_directories() {
        let data = std::env::temp_dir().join(format!(
            "koreograf-paths-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&data).unwrap();
        assert_eq!(
            authorize_project_source("path", "/etc", &data, &[], true),
            Err(ProjectPathError::Denied)
        );
        assert_eq!(
            authorize_project_source("path", "/etc-custom-not-real", &data, &[], true),
            Err(ProjectPathError::NotDirectory)
        );
        assert_eq!(
            authorize_project_source("path", &data.display().to_string(), &data, &[], true),
            Err(ProjectPathError::Denied)
        );
        let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/demo");
        authorize_project_source("path", &examples.display().to_string(), &data, &[], true)
            .expect("admin examples");
        assert_eq!(
            authorize_project_source("path", &examples.display().to_string(), &data, &[], false),
            Err(ProjectPathError::AdminsOnly)
        );
        authorize_project_source(
            "path",
            &examples.display().to_string(),
            &data,
            &[examples.parent().unwrap().to_path_buf()],
            false,
        )
        .expect("operator under root");
        assert_eq!(
            authorize_project_source("git", "file:///etc", &data, &[], true),
            Err(ProjectPathError::Denied)
        );
        assert_eq!(
            authorize_project_source("git", "file://localhost/etc", &data, &[], true),
            Err(ProjectPathError::Denied)
        );
        assert_eq!(
            authorize_project_source("git", "file://evil.example/tmp", &data, &[], true),
            Err(ProjectPathError::Denied)
        );
        assert!(!file_clone_allowed("https://example.com/demo.git", &data, &[]).unwrap());
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn the_seeded_demo_stays_inside_the_examples_root() {
        let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
        let demo = examples.join("demo");
        let data = std::env::temp_dir().join("koreograf-demo-root");
        let roots = crate::config::effective_project_roots(Vec::new(), &examples);
        let canonical = stored_directory(&demo, &data, &roots).expect("demo");
        assert_eq!(canonical, demo.canonicalize().unwrap());
    }

    #[tokio::test]
    async fn a_swapped_symlink_is_outside_the_project_root() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let base = std::env::temp_dir().join(format!("koreograf-symlink-{nanos}"));
        let root = base.join("root");
        let inside = root.join("project");
        let outside = base.join("outside");
        let data = base.join("data");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&inside, &link).unwrap();
        let roots = [root.clone()];
        authorize_project_source("path", &link.display().to_string(), &data, &roots, false)
            .expect("link inside the root");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let project = db::Project {
            id: "linked".into(),
            team_id: "team".into(),
            organization_id: String::new(),
            organization_name: String::new(),
            name: "Linked".into(),
            source_type: "path".into(),
            source: link.display().to_string(),
            revision: String::new(),
            credential_id: None,
            created_at: String::new(),
            team_ids: Vec::new(),
            last_sync_at: String::new(),
            last_sync_commit: String::new(),
            last_sync_status: String::new(),
            last_sync_by: String::new(),
            admin_saved: true,
        };
        let proxy = ProxySettings::inherit();
        let err = materialize_project(&project, &data, &proxy, true, &roots, None)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "the_project_path_is_not_allowed");
        let file_url = format!("file://{}", link.display());
        let file_err = file_clone_allowed(&file_url, &data, &roots).unwrap_err();
        assert_eq!(file_err.to_string(), "the_project_path_is_not_allowed");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&inside, &link).unwrap();
        let outside_roots = materialize_project(&project, &data, &proxy, true, &[], None)
            .await
            .unwrap_err();
        assert_eq!(outside_roots.to_string(), "the_project_path_is_not_allowed");
        let path = materialize_project(&project, &data, &proxy, true, &roots, None)
            .await
            .unwrap();
        assert_eq!(path, inside.canonicalize().unwrap());
        assert!(file_clone_allowed(&file_url, &data, &roots).unwrap());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_mount_of_the_data_dir_is_rejected() {
        let data = std::env::temp_dir();
        assert!(covers_data_dir(&data, &data));
        assert!(covers_data_dir(Path::new("/"), &data));
        let child = data.join("koreograf-cache-child");
        std::fs::create_dir_all(&child).unwrap();
        assert!(!covers_data_dir(&child, &data));
        let _ = std::fs::remove_dir(child);
    }
    #[tokio::test]
    async fn a_process_group_signal_stops_the_children() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-kill-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("sleep 60 & echo $! > child.pid; wait")
            .current_dir(&dir)
            .process_group(0)
            .kill_on_drop(true)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().unwrap();
        let pid = child.id().expect("pid");
        let marker = dir.join("child.pid");
        let mut grandchild = String::new();
        for _ in 0..50 {
            if let Ok(text) = std::fs::read_to_string(&marker) {
                grandchild = text.trim().to_string();
                if !grandchild.is_empty() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!grandchild.is_empty(), "child did not start");
        let before = std::fs::read_to_string(format!("/proc/{grandchild}/status")).ok();
        assert!(signal_process_group(pid, false), "signal");
        let finished = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("group did not exit");
        assert!(finished.is_ok());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut after = None;
        let mut status = before;
        let mut gone = false;
        while tokio::time::Instant::now() < deadline {
            let current = std::fs::read_to_string(format!("/proc/{grandchild}/status")).ok();
            after = std::fs::read_to_string(format!("/proc/{grandchild}/cmdline")).ok();
            let zombie = current.as_deref().is_some_and(|text| {
                text.lines()
                    .any(|line| line.starts_with("State:") && line.contains('Z'))
            });
            if current.is_none() || zombie {
                gone = true;
                break;
            }
            status = current;
            if after
                .as_deref()
                .is_none_or(|text| text.is_empty() || !text.contains("sleep"))
            {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            gone,
            "grandchild {grandchild} is still sleep; status={status:?} cmdline={after:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn stop_after_grace_kills_a_detached_child() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-kill-detached-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("( trap '' TERM; sleep 60 & echo $! > child.pid; wait ) >/dev/null 2>&1 & wait")
            .current_dir(&dir)
            .process_group(0)
            .kill_on_drop(true)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().unwrap();
        let pid = child.id().expect("pid");
        struct KillGroup(u32);
        impl Drop for KillGroup {
            fn drop(&mut self) {
                let _ = signal_process_group(self.0, true);
            }
        }
        let _kill = KillGroup(pid);
        let marker = dir.join("child.pid");
        let mut grandchild = String::new();
        for _ in 0..50 {
            if let Ok(text) = std::fs::read_to_string(&marker) {
                grandchild = text.trim().to_string();
                if !grandchild.is_empty() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!grandchild.is_empty(), "detached child did not start");
        let mut started = false;
        for _ in 0..100 {
            if let Ok(text) = std::fs::read_to_string(format!("/proc/{grandchild}/cmdline")) {
                if text.contains("sleep") {
                    started = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(started, "detached child did not exec sleep");
        assert!(
            signal_process_group(pid, false),
            "the group did not accept SIGTERM"
        );
        let finished = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        assert!(finished.is_ok(), "the leader stayed up after SIGTERM");
        let still = std::fs::read_to_string(format!("/proc/{grandchild}/cmdline")).ok();
        assert!(
            still.as_deref().is_some_and(|text| text.contains("sleep")),
            "SIGTERM stopped the detached child; cmdline={still:?}"
        );
        assert!(
            process_group_alive(pid),
            "the group was gone before the grace kill"
        );
        let proc = RunningProc {
            pid,
            container: None,
            bin: None,
        };
        assert!(stop_after_grace(&proc, false).await, "grace kill failed");
        let mut gone = false;
        let mut after = None;
        for _ in 0..40 {
            after = std::fs::read_to_string(format!("/proc/{grandchild}/cmdline")).ok();
            if after
                .as_deref()
                .is_none_or(|text| text.is_empty() || !text.contains("sleep"))
            {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            gone,
            "detached child {grandchild} survived SIGKILL; cmdline={after:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn vars_json(files: &[(&str, &str)]) -> String {
        let rows: Vec<Value> = files
            .iter()
            .map(|(path, body)| serde_json::json!({"path": path, "body": body}))
            .collect();
        serde_json::to_string(&rows).unwrap()
    }

    fn vars_state() -> (Shared, String) {
        let state = output_state(1_000);
        let team_id = {
            let db = state.db().unwrap();
            db.query_row("SELECT id FROM teams LIMIT 1", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
        };
        (state, team_id)
    }

    fn insert_vars_inventory(
        state: &Shared,
        team_id: &str,
        id: &str,
        sources: &[(&str, &str, &str)],
    ) {
        let created_at = db::now();
        let item = db::Inventory {
            id: id.into(),
            team_id: team_id.into(),
            name: id.into(),
            body: sources
                .first()
                .map(|(_, body, _)| *body)
                .unwrap_or("")
                .into(),
            created_at: created_at.clone(),
            source_kind: "ini".into(),
            source_json: "{}".into(),
            credential_id: None,
            last_sync_at: String::new(),
            last_sync_status: String::new(),
            last_sync_by: String::new(),
            vars_json: sources
                .first()
                .map(|(_, _, vars)| (*vars).to_string())
                .unwrap_or_else(|| "[]".into()),
            admin_saved: true,
        };
        let rows: Vec<db::InventorySource> = sources
            .iter()
            .enumerate()
            .map(|(position, (name, body, vars))| db::InventorySource {
                id: format!("{id}-source-{position}"),
                inventory_id: id.into(),
                name: (*name).into(),
                kind: if position == 0 { "project" } else { "ini" }.into(),
                source_json: "{}".into(),
                credential_id: None,
                body: (*body).into(),
                position: position as i64,
                created_at: created_at.clone(),
                vars_json: (*vars).into(),
            })
            .collect();
        state.store().insert_inventory(&item, &rows, true).unwrap();
    }

    fn vars_template(team_id: &str, inventory_id: &str) -> Template {
        let mut template = environment_template(None, false);
        template.team_id = team_id.into();
        template.tool = "ansible".into();
        template.inventory_id = Some(inventory_id.into());
        template
    }

    fn insert_constructed_inventory(
        state: &Shared,
        team_id: &str,
        id: &str,
        body: &str,
        inputs: &[&str],
    ) {
        let item = db::Inventory {
            id: id.into(),
            team_id: team_id.into(),
            name: id.into(),
            body: body.into(),
            created_at: db::now(),
            source_kind: "constructed".into(),
            source_json: "{}".into(),
            credential_id: None,
            last_sync_at: String::new(),
            last_sync_status: String::new(),
            last_sync_by: String::new(),
            vars_json: "[]".into(),
            admin_saved: true,
        };
        state.store().insert_inventory(&item, &[], false).unwrap();
        let ids: Vec<String> = inputs.iter().map(|input| (*input).to_string()).collect();
        state.store().set_constructed_inputs(id, &ids).unwrap();
    }

    fn ansible_available(binary: &str) -> bool {
        std::process::Command::new(binary)
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn job_inventory_writes_adjacent_vars_for_one_source_and_a_directory() {
        let (state, team_id) = vars_state();
        let single = vars_json(&[
            ("group_vars/all/accounts.yml", "accounts_users: [ada]\n"),
            ("host_vars/web-1.yml", "web_only: yes\n"),
        ]);
        insert_vars_inventory(
            &state,
            &team_id,
            "vars-single",
            &[("project", "[web]\nweb-1\n", &single)],
        );
        let work = state.cfg.data_dir.join("jobs").join("vars-single");
        fs::create_dir_all(&work).unwrap();
        let template = vars_template(&team_id, "vars-single");
        assert_eq!(
            write_job_inventory(&state, &template, &work).unwrap(),
            "inventory"
        );
        assert_eq!(
            fs::read_to_string(work.join("group_vars/all/accounts.yml")).unwrap(),
            "accounts_users: [ada]\n"
        );
        assert_eq!(
            fs::read_to_string(work.join("host_vars/web-1.yml")).unwrap(),
            "web_only: yes\n"
        );

        let first = vars_json(&[
            ("group_vars/web.yml", "from_first: yes\n"),
            ("group_vars/all/10-base.yml", "from_all: yes\n"),
        ]);
        let second = vars_json(&[("group_vars/web.yml", "from_second: yes\n")]);
        insert_vars_inventory(
            &state,
            &team_id,
            "vars-many",
            &[
                ("project", "[web]\nweb-1\n", &first),
                ("manual", "[web]\nweb-2\n", &second),
            ],
        );
        let work = state.cfg.data_dir.join("jobs").join("vars-many");
        fs::create_dir_all(&work).unwrap();
        let template = vars_template(&team_id, "vars-many");
        assert_eq!(
            write_job_inventory(&state, &template, &work).unwrap(),
            "inventory.d"
        );
        assert_eq!(
            fs::read_to_string(work.join("inventory.d/group_vars/web/00-web.yml")).unwrap(),
            "from_first: yes\n"
        );
        assert_eq!(
            fs::read_to_string(work.join("inventory.d/group_vars/web/01-web.yml")).unwrap(),
            "from_second: yes\n"
        );
        assert_eq!(
            fs::read_to_string(work.join("inventory.d/group_vars/all/00-10-base.yml")).unwrap(),
            "from_all: yes\n"
        );
        assert!(!work.join("inventory.d/group_vars/web.yml").exists());
        assert!(work.join("inventory.d/00.ini").is_file());
        assert!(work.join("inventory.d/01.ini").is_file());

        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[test]
    fn constructed_inventory_writes_the_result_and_input_vars() {
        let (state, team_id) = vars_state();
        let first_vars = vars_json(&[
            ("group_vars/web.yml", "from_first: yes\n"),
            ("host_vars/web-1.yml", "label: from_file\n"),
        ]);
        insert_vars_inventory(
            &state,
            &team_id,
            "constructed-first",
            &[(
                "project",
                "[web]\nweb-1 role=web env=prod\n[db]\ndb-1\n",
                &first_vars,
            )],
        );
        let second_vars = vars_json(&[("group_vars/web.yml", "from_second: yes\n")]);
        insert_vars_inventory(
            &state,
            &team_id,
            "constructed-second",
            &[("manual", "[web]\nweb-2 role=web env=dev\n", &second_vars)],
        );
        let body = "plugin: ansible.builtin.constructed\n\
limit: web\n\
compose:\n  label: role ~ \"-\" ~ env\n\
groups:\n  production: env == \"prod\"\n";
        insert_constructed_inventory(
            &state,
            &team_id,
            "constructed-job",
            body,
            &["constructed-first", "constructed-second"],
        );
        let work = state.cfg.data_dir.join("jobs").join("constructed-job");
        fs::create_dir_all(&work).unwrap();
        let template = vars_template(&team_id, "constructed-job");
        assert_eq!(
            write_job_inventory(&state, &template, &work).unwrap(),
            "inventory"
        );
        let inventory = fs::read_to_string(work.join("inventory")).unwrap();
        assert!(inventory.contains("web-1"), "{inventory}");
        assert!(inventory.contains("web-2"), "{inventory}");
        assert!(!inventory.contains("db-1"), "{inventory}");
        assert!(inventory.contains("production"), "{inventory}");
        assert_eq!(
            fs::read_to_string(work.join("group_vars/web/00-web.yml")).unwrap(),
            "from_first: yes\n"
        );
        assert_eq!(
            fs::read_to_string(work.join("group_vars/web/01-web.yml")).unwrap(),
            "from_second: yes\n"
        );
        let host_vars =
            fs::read_to_string(work.join("host_vars/web-1/zz-constructed.yml")).unwrap();
        assert!(host_vars.contains("label: web-prod"), "{host_vars}");
        if ansible_available("ansible-inventory") {
            let output = std::process::Command::new("ansible-inventory")
                .args([
                    "-i",
                    &work.join("inventory").to_string_lossy(),
                    "--host",
                    "web-1",
                ])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("web-prod"), "{text}");
        }
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[test]
    fn constructed_inventory_keeps_unsafe_variable_tags() {
        let (state, team_id) = vars_state();
        insert_vars_inventory(
            &state,
            &team_id,
            "constructed-unsafe",
            &[(
                "project",
                "all:\n  hosts:\n    web-1:\n      cc: !unsafe '{{ 7 * 7 }}'\n",
                "[]",
            )],
        );
        let body = "plugin: ansible.builtin.constructed\n\
limit: all\n\
compose:\n  copied: \"missing | default(cc)\"\n  templated: \"{{ cc }}\"\n";
        insert_constructed_inventory(
            &state,
            &team_id,
            "constructed-unsafe-job",
            body,
            &["constructed-unsafe"],
        );
        let work = state
            .cfg
            .data_dir
            .join("jobs")
            .join("constructed-unsafe-job");
        fs::create_dir_all(&work).unwrap();
        let template = vars_template(&team_id, "constructed-unsafe-job");
        assert_eq!(
            write_job_inventory(&state, &template, &work).unwrap(),
            "inventory"
        );
        let inventory = fs::read_to_string(work.join("inventory")).unwrap();
        let host_vars =
            fs::read_to_string(work.join("host_vars/web-1/zz-constructed.yml")).unwrap();
        for text in [&inventory, &host_vars] {
            let lookups = text.lines().filter(|line| line.contains("{{ 7 * 7 }}"));
            assert!(lookups.clone().count() >= 3, "{text}");
            for line in lookups {
                assert!(line.contains("!unsafe"), "{line}");
            }
        }
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[test]
    fn ansible_loads_the_written_vars_and_decrypts_a_vault_file() {
        if !ansible_available("ansible-playbook") {
            return;
        }
        let (state, team_id) = vars_state();
        let vault = "\
$ANSIBLE_VAULT;1.1;AES256
34666261373263613565633732633131363864373533313736366664343238306234633230353135
3835366361373161306139653436353163623536663435330a346131303630393263616437663032
31666635313766376337656135663234323362613830383161373039326432633032386265353735
3038316435346337630a636433383337313066383330353334393363636639323962353639336536
64393965303365306537303733623362356331363966623637356436316664323837386631653266
6130666235376463623264633566663766646531316466666465
";
        let vars = vars_json(&[
            ("group_vars/all/00-base.yml", "level: all\n"),
            ("group_vars/child/10-child.yml", "level: child\n"),
            ("host_vars/host1.yml", "level: host\n"),
            ("group_vars/all/vault.yml", vault),
        ]);
        insert_vars_inventory(
            &state,
            &team_id,
            "vars-ansible",
            &[("project", "[child]\nhost1\n", &vars)],
        );
        let work = state.cfg.data_dir.join("jobs").join("vars-ansible");
        fs::create_dir_all(&work).unwrap();
        let template = vars_template(&team_id, "vars-ansible");
        write_job_inventory(&state, &template, &work).unwrap();
        fs::write(
            work.join("playbook.yml"),
            "\
- hosts: all
  connection: local
  gather_facts: false
  tasks:
    - debug: var=level
    - copy:
        content: \"{{ vaulted_secret }}\"
        dest: \"{{ playbook_dir }}/decrypted.txt\"
        mode: \"0600\"
",
        )
        .unwrap();
        fs::write(work.join("vault.pass"), "koreograf-test\n").unwrap();

        let with_vault = std::process::Command::new("ansible-playbook")
            .current_dir(&work)
            .args([
                "-i",
                "inventory",
                "playbook.yml",
                "--vault-password-file",
                "vault.pass",
            ])
            .env("ANSIBLE_DEPRECATION_WARNINGS", "false")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&with_vault.stdout);
        assert!(
            with_vault.status.success(),
            "stdout:\n{text}\nstderr:\n{}",
            String::from_utf8_lossy(&with_vault.stderr)
        );
        assert!(text.contains("\"level\": \"host\""), "{text}");
        assert_eq!(
            fs::read_to_string(work.join("decrypted.txt"))
                .unwrap()
                .trim(),
            "s3cr3t-from-vault"
        );

        let without_vault = std::process::Command::new("ansible-playbook")
            .current_dir(&work)
            .args(["-i", "inventory", "playbook.yml"])
            .env("ANSIBLE_DEPRECATION_WARNINGS", "false")
            .output()
            .unwrap();
        assert!(
            !without_vault.status.success(),
            "Ansible must not decrypt a vault file without a credential"
        );

        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[test]
    fn ansible_loads_vars_inside_an_inventory_directory() {
        if !ansible_available("ansible-inventory") {
            return;
        }
        let (state, team_id) = vars_state();
        let first = vars_json(&[("group_vars/web.yml", "from_first: yes\nshared: first\n")]);
        let second = vars_json(&[("group_vars/web.yml", "from_second: yes\nshared: second\n")]);
        insert_vars_inventory(
            &state,
            &team_id,
            "vars-directory",
            &[
                ("project", "[web]\nweb-1\n", &first),
                ("manual", "[web]\nweb-2\n", &second),
            ],
        );
        let work = state.cfg.data_dir.join("jobs").join("vars-directory");
        fs::create_dir_all(&work).unwrap();
        let template = vars_template(&team_id, "vars-directory");
        write_job_inventory(&state, &template, &work).unwrap();

        let output = std::process::Command::new("ansible-inventory")
            .current_dir(&work)
            .args(["-i", "inventory.d", "--list"])
            .env("ANSIBLE_DEPRECATION_WARNINGS", "false")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
        let hostvars = parsed
            .get("_meta")
            .and_then(|meta| meta.get("hostvars"))
            .and_then(|hosts| hosts.get("web-1"))
            .expect("host variables");
        assert_eq!(
            hostvars.get("from_first").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            hostvars.get("from_second").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            hostvars.get("shared").and_then(Value::as_str),
            Some("second")
        );

        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[test]
    fn a_vars_directory_shadows_a_sibling_file_in_a_multi_source_job() {
        let (state, team_id) = vars_state();
        let first = vars_json(&[
            ("group_vars/web.yml", "from_file: yes\n"),
            ("group_vars/web/10.yml", "from_dir: yes\n"),
        ]);
        let second = vars_json(&[("group_vars/web.yml", "from_second: yes\n")]);
        insert_vars_inventory(
            &state,
            &team_id,
            "vars-shadowed",
            &[
                ("project", "[web]\nweb-1\n", &first),
                ("manual", "[web]\nweb-2\n", &second),
            ],
        );
        let work = state.cfg.data_dir.join("jobs").join("vars-shadowed");
        fs::create_dir_all(&work).unwrap();
        let template = vars_template(&team_id, "vars-shadowed");
        write_job_inventory(&state, &template, &work).unwrap();
        let vars = work.join("inventory.d/group_vars/web");
        assert!(vars.join("00-10.yml").exists());
        assert!(vars.join("01-web.yml").exists());
        assert!(
            !vars.join("00-web.yml").exists(),
            "the directory must shadow the sibling file"
        );
        let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
    }

    #[test]
    fn inspect_errors_are_not_a_stopped_container() {
        assert!(matches!(
            classify_inspect(true, "true\n", ""),
            ContainerPresence::Running
        ));
        assert!(matches!(
            classify_inspect(true, "false\n", ""),
            ContainerPresence::Stopped
        ));
        assert!(matches!(
            classify_inspect(false, "", "Error: No such container: job"),
            ContainerPresence::Stopped
        ));
        assert!(matches!(
            classify_inspect(false, "", "Error: No such object: job"),
            ContainerPresence::Stopped
        ));
        assert!(matches!(
            classify_inspect(false, "", "Cannot connect to the Docker daemon"),
            ContainerPresence::Unknown
        ));
        assert!(matches!(
            container_state("koreograf-missing-runtime", "job"),
            ContainerPresence::Unknown
        ));
    }
}

#[cfg(test)]
mod prop;
