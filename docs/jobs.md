# Jobs

## After a restart

The runner is one process per installation ([beta contract](beta.md)). A restart therefore leaves no live owner for work that was in flight. On start, Koreograf reconciles that work after migrations and the demo seed. It does this before the HTTP port opens. Every `jobs` row in `pending` or `running` becomes `failed` with `finished_at` set. Every `workflow_jobs` run in either state becomes `failed` with `finished_at` set.

A run's unfinished nodes become `failed` when they were `running`. They become `skipped` when they were still `pending`. The run graph therefore does not show live nodes inside a failed run. One transaction covers the status updates and the event lines, so a failure leaves the whole set untouched. Each reconciled job gets one `system` event line, `The server restarted before this job finished.`, through the normal job-event path. A log line records how many jobs and runs changed.

Finished work (`successful`, `failed`, `canceled`) stays as it is. Nothing is replayed. Launch the work again when it should run. Koreograf drops the in-memory cancel and observation state for the reconciled ids. A later cancel or relaunch reads the stored row. A second start finds no unfinished row and changes nothing.

## What the cache changes

Collections, roles, and OpenTofu providers stay in a cache until an owner clears it.

AWX installs collections on every run because the execution environment is ephemeral. Koreograf keeps the Galaxy and role cache under `data/cache/<team>/` and mounts it into every run. Each `requirements.yml` content gets its own set directory, named from the SHA-256 hash of the file: `collections/sets/<hash>` and `roles/sets/<hash>`. A job installs into the set for its own requirements and puts that set first on the Ansible paths, before the older flat cache. Different pins of the same role or collection therefore stay side by side, and alternating jobs reuse their own set. An older flat cache in `collections/ansible_collections` or directly under `roles/` stays readable as a fallback. The next job installs into its set without a manual clear. Koreograf keeps at most eight sets per team, removes the oldest unlocked set, and leaves sets that a running job still holds.

Koreograf installs a changed role pin with `--force`. Koreograf refreshes a Galaxy server role without `version` or with `version: "*"` with `--force`. Koreograf leaves an unchanged exact version pin alone. For a Git role, Koreograf compares the remote commit for the requested ref with the `.koreograf_commit` marker in the cached role directory. Koreograf passes `--force` when the remote commit changed or the marker is missing. After a successful install, Koreograf writes the new marker. A Git role on a branch or default ref follows upstream commits. Koreograf does not reinstall a Git role pinned to an exact tag or commit SHA when the pin did not change. Koreograf does not query the remote for a commit SHA pin of seven to 64 hex characters. Koreograf installs an unpinned or range collection requirement with `--upgrade`. Koreograf leaves an unchanged collection pin alone. If `git ls-remote` or `ansible-galaxy` fails, Koreograf keeps the existing cache and logs `Role install failed. The existing cache is used anyway.`

The team cache is first on `ANSIBLE_COLLECTIONS_PATH`. Then come the effective collections paths from `ansible-config dump` in the execution environment. These include a project `ansible.cfg` `collections_path`. If that command fails, the fallback paths are `~/.ansible/collections` and `/usr/share/ansible/collections`. Duplicate paths are removed. A collection that exists only in the image is therefore usable. The cache wins when both contain the same collection.

An in-project `roles/` directory runs from the project checkout and comes before the team cache on `ANSIBLE_ROLES_PATH`. Only Galaxy roles come from the cache. Each job holds a shared lock on its set. Jobs that use the same set run in parallel. Koreograf locks the team cache while it checks role commits and while `ansible-galaxy` installs. Thus, two jobs of the same team do not leave a partial role or collection. Jobs with different sets do not overwrite each other's role or collection versions. A Git project's `scm` credential is passed to `git ls-remote`, `ansible-galaxy collection install`, and `ansible-galaxy role install`. Private Git collections and roles therefore work over HTTPS or SSH.

Only that step sees the credential. `ansible-playbook` starts without the Git askpass or SSH helper.

OpenTofu uses `TF_PLUGIN_CACHE_DIR` on that same cache (`data/cache/<team>/tofu`). `TF_DATA_DIR` stays in the job directory. The state file does not. A module with no backend block gets a local backend. Its path is `data/cache/<team>/tofu-state/<template>/terraform.tfstate`. `plan` reads the saved state and does not change resources.

The next `plan` or `apply` of that template sees the resources from the last run. The launch dialog and **Launch with options** can pick `plan` or `apply` for one run, and the template keeps its saved action. Plan and then apply on the same template therefore share one state, and a second apply reports no changes. Two templates for the same module still have separate local state. A `plan` template therefore does not see what an `apply` template created. Another team has its own directory, so the state does not cross `team_id`.

The directory is mode `0700` and the file is mode `0600`. An execution environment mounts that one template directory, and only when the job is OpenTofu. The state is part of the cache, so the backup zip leaves it out. Use a remote backend when the state must be shared between templates. Use one also when the state must outlive this data directory or serve more than one machine. `apply` writes a warning when the module has no remote backend.

A module that already sets `backend "local"` keeps that path, and a relative path is still removed with the job directory. A module that sets any other backend keeps its own state, and this controller does not copy it.

An owner of the team can manage the disposable part of the cache on the Administration **Dependency cache** page (`#/cache`). The page lists cached roles, collections, and OpenTofu providers with name, version or commit, size, and last change time. An owner can clear the full cache there with **Clear cache** or with `DELETE /api/v1/cache`, or remove one entry with `DELETE /api/v1/cache/entries/{path}`. The full clear removes `data/cache/<team>/collections` and `data/cache/<team>/roles`, including every set and lock, and `data/cache/<team>/tofu`. It keeps `tofu-state`, so OpenTofu resources stay known. It keeps every entry it does not recognise. It does not follow a symlink and treats a missing directory as already clear. A single delete takes a path relative to `data/cache/<team>/`. It refuses traversal, absolute paths, encoded separators, and symlinks. It removes only that entry. Both routes answer `409 a_job_is_running` while that team has a pending or running job.

Maintenance mode blocks it like any other write. A requirements change does not need a clear, because the next job applies it. A clear appends a `delete` entry on `cache` to the activity log. A refused clear appends nothing.

## Concurrency

Every launch goes through one queue. Template launches, relaunches, hook deliveries, schedules, and workflow node jobs all wait for a slot. Then the runner marks the job `running`. `KOREOGRAF_MAX_CONCURRENT_JOBS` sets how many slots exist. The default is 4, and the value is clamped to 1 to 64. An empty value, a value that is not a number, and `0` use the default.

The value comes from the environment, not from Settings.

`KOREOGRAF_MAX_CONCURRENT_JOBS_PER_TEAM` bounds how many of those slots one team may hold. The default is 2. The value is clamped to 1 to 64 and never above the global limit. An empty value, a value that is not a number, and `0` use the default. A value above the global limit is clamped at startup and written to the log once. A single team with a per-team value at least as large as the global value sees the old behavior.

A freed slot goes to the oldest waiting job across all teams. The queue skips a job whose team already holds its own number of slots, so the remaining slots serve other teams. With a global limit of 4 and a per-team limit of 2, three jobs in team A and three in team B run two each. The two waiting jobs start in arrival order as places free. A team cannot refill its own place ahead of an older waiting job from another team.

A job that waits for a slot stays `pending`. The jobs list and the pending gauge on `/metrics` show it that way. Waiting jobs start in the order they were queued, subject to their team's limit. Canceling a waiting job sets `canceled`, and it never starts. This includes a job that already had a slot offered. The slot then passes to the oldest remaining waiter.

Cancel at the workflow run level does the same for each pending node job of that run.

Workflow runs are not jobs themselves. A run whose fan-out is wider than the per-team limit still makes progress. Its nodes queue in the same way, and the run waits until they finish. Neither limit deadlocks the workflow.

## Job log

Each of stdout and stderr keeps the first three quarters of the line limit and the last quarter. The tail lines wait in memory and stay within 8 MiB per stream. The default is 8000 lines: the first 6000 and the last 2000. A system line between them records how many lines were left out. `KOREOGRAF_JOB_OUTPUT_LINES` sets the limit, from 100 to 100000. A value outside that range is clamped.

Settings can replace that value for the next job. `GET /api/jobs/{id}/output` downloads the kept log and stops at 8 MiB with a final `… output truncated.` line. The job page shows that log and says when the download is capped. When the stored log is longer than 2000 lines, the page shows the start and the end. It adds a translated marker with the number of lines left out in the middle. Play recap lines and `fatal:` lines are read from the whole stream, including lines the log does not keep.

Failed hosts therefore follow the real end of the play.

On the job page, `fatal:`, `UNREACHABLE!`, `ERROR!`, and a recap line with `failed` or `unreachable` above zero are marked as the failure. The first of those lines stays pinned at the top of the log. Output from `ansible-galaxy`, including its `ERROR!` lines, stays a warning, because the run continues with the cache. A successful job does not take the failure color from that Galaxy line.

In the structured view, an Ansible job shows a host summary. The summary comes from the compact `stats` event that the callback writes from `v2_playbook_on_stats`. The `PLAY RECAP` lines are the fallback for a job from an older release. The totals bar shows the host total and one count per status: `ok`, `changed`, `unreachable`, `failed`, `skipped`, `rescued`, and `ignored`. A host belongs to the first matching status (`unreachable` before `failed`, then `rescued`, `ignored`, `changed`, `ok`, `skipped`). The counts therefore add up to the host total.

Clicking a count filters the host list and the plays tree. Clicking it again clears the filter. A **Hosts** section under the bar holds the detailed list. It starts with the failed and unreachable hosts and is collapsible. It offers a substring search, a status filter, a sort, and pages of 25, 50, or 100 rows (50 by default). Each row shows the host, its status, and its non-zero counters.

A host name in that list fills the tree's host field. The field is a searchable input with up to eight suggestions, not a list of every host. The **Status** filter and **Failed first** stay beside it.

The runner writes the compact event in chunks. A job with more hosts than the 2,000-event per-task cap therefore still has a complete totals bar and problem-host list. The runner keeps a separate budget for those chunks, and the page returns them after the per-task stream. When a chunk is missing, the page says that the recap is incomplete. It does not show a silent partial recap. The totals bar and the host list update while the job runs and stay hidden when the output has no recap.

The search field highlights every match without changing the log text. It shows `n of m` and moves to the next or previous match with Enter or Shift+Enter. It keeps working while output streams in. **Jump to first failure** scrolls to the first line that the page marks as a failure. **Wrap lines** is off by default. The log scrolls to the end only while the reader is already at the bottom.

Scrolling up stops that, and **Jump to end** turns it back on. The log renders a small, safe subset of ANSI. SGR colours, bold, dim, italic, and underline become allowlisted span classes. OSC, cursor movement, erase, and every other escape sequence are stripped. The payload is never treated as markup, so a line with `<script>` or `&lt;` is shown literally, including while a search match is highlighted. stderr keeps its own stream and has a light background and a left gutter in addition to its colour.

When the process exits, the runner writes one `Exit code: N` system line. A finished job and its download therefore keep the code, and the job header shows it next to the duration.

## Structured Ansible output

An Ansible job also writes a structured event stream next to its stdout. The runner writes a small Koreograf callback plugin into `callback_plugins/koreograf_events.py` in the job work directory. The wrapper prepends that directory to the effective `DEFAULT_CALLBACK_PLUGIN_PATH`. It reads that path with `ansible-config dump`, so a project's own `callback_plugins` setting is kept. The wrapper loads the plugin as a notification callback without touching `callbacks_enabled`. The default stdout callback stays in place, so `stdout` and `stderr` remain unchanged.

A container job sees the same directory through its `/runner/work` mount, so no image or execution environment needs a new file. Shell jobs write no structured events. OpenTofu has its own [structured output](#structured-opentofu-output).

The callback appends one JSON object per line to `ansible-events.jsonl` in the work directory. A tailer in the runner reads that file while the job runs and stores each event in `job_events` under the `ansible` stream. The raw log queries leave that stream out. `GET /api/jobs/{id}/output`, the stored page events, the line budget, the 8 MiB cap, and the gap notice therefore work exactly as before. The stream survives job retention pruning, because it lives in the same table and is deleted with the job's other events.

The event types are:

```json
{"type":"play_start","play":"Site","index":1}
{"type":"task_start","play":"Site","play_index":1,"index":1,"task":"Deploy","role":"web","handler":false}
{"type":"host_result","play":"Site","play_index":1,"index":1,"task":"Deploy","role":"web","host":"web-1","status":"failed","duration":1.25,"msg":"boom","stdout":"…","stderr":"…","diff":"…","rc":2,"changed":true}
{"type":"stats","total":5000,"part":1,"parts":20,"hosts":[{"host":"web-1","ok":3,"changed":1,"unreachable":0,"failed":1,"skipped":0,"rescued":0,"ignored":0}]}
{"type":"playbook_end"}
{"type":"limit","events":2000,"bytes":4194304}
```

`status` is one of `ok`, `changed`, `failed`, `skipped`, or `unreachable`. `duration` is seconds as a float and is present when Ansible reported the task start. `msg`, `stdout`, `stderr`, and `diff` are optional. `diff` is the JSON text of Ansible's diff value. The `stats` event is written once per chunk of hosts before `playbook_end`. Its `hosts` rows carry the same seven counters as `PLAY RECAP`.

`part` and `parts` let the page detect a missing chunk. A chunk holds at most 250 hosts and stays under 24 KiB. A long host name therefore cannot push one line over the runner's line bound.

A result with `_ansible_no_log` or Ansible's `censored` marker stores only `"censored": true`. `msg`, `stdout`, `stderr`, and `diff` are not written at all. The runner sanitises every line again. It accepts only the fields above and trims each text field to 4,000 characters, the same bound as a raw log line. It replaces the job work directory and data directory with `[work]`. It stops the per-task stream after 2,000 events or 4 MiB with one final `limit` event.

The compact `stats` chunks use a separate budget of 256 events and 3 MiB and are still accepted after that cap. The totals and the problem-host list therefore stay complete. A malformed line is skipped. Paths on the remote host are left as Ansible reported them. The structured view shows the message and output of an `ok` or `changed` result, which the default stdout callback hides at verbosity 0. A task whose output must not be visible to Viewers therefore needs `no_log: true`, exactly as it does for verbose raw output.

The job page shows a **Structured** and a **Raw log** switch when the job is Ansible and events exist. The structured view starts with the compact host summary and the detailed host list described under [Job log](#job-log). It then shows a plays → tasks → hosts tree with a status colour and label on every node. The tree has per-task duration, collapsible sections, a host filter, a status filter, and a failed-first order. A task renders at most 50 host rows and a **Show more hosts** button. A task with thousands of hosts therefore does not grow the DOM without bound.

A host row expands to its message, standard output, standard error, return code, and diff. The raw log keeps its `PLAY RECAP` text and every raw-log tool. The switch stores the choice in `localStorage` under `koreograf.job-output-view`. Without events, for a Shell job, and after a pruned job, the page stays on the raw log and does not show an empty tree. Live events arrive on the existing `/api/jobs/{id}/events` SSE stream as `ansible` events. The page does not poll.

Selecting a host whose result is past the 2,000-event cap asks `GET /api/jobs/{id}/ansible?host=<name>` for that host only. The sidecar still holds every result while the work directory exists. The page can therefore add the missing task and host rows without a full re-read. The tree shows a loading note while the request runs. It keeps the result in a per-job cache of the eight most recently selected hosts. It applies the existing host, status, and failed-first filters to the added rows.

A response with `truncated: true` says that only the first stored events are shown. The page shows the translated `reason` note instead of an empty tree in three cases. The sidecar is missing or pruned, the host has no result there, or the bounded sidecar scan stops before a match. A failed request keeps its note and is retried when the host is selected again. The server runs at most four sidecar reads at once, so a burst of selections cannot occupy every blocking thread. The raw log, the stats summary, and the host totals stay unchanged.

## Structured OpenTofu output

An OpenTofu job captures the machine-readable UI instead of a human transcript. The wrapper runs `tofu plan -input=false -no-color -json` and `tofu apply -input=false -auto-approve -no-color -json`. `tofu init -input=false -no-color` stays human-readable because the supported minimum is OpenTofu 1.6. The runner's existing stdout pump parses each JSON object as it arrives, so there is no sidecar file and no second tailer.

A recognised line becomes one bounded event in `job_events` under the `tofu` stream. The raw log queries leave that stream out. `GET /api/jobs/{id}/output`, the stored page events, the line budget, and the 8 MiB cap behave as for every other job. Search, wrap, follow, the download, and the gap notice do too. Retention deletes the stream with the job's other events.

The event types are:

```json
{"type":"planned_change","action":"create","addr":"terraform_data.web"}
{"type":"change_summary","operation":"plan","add":1,"change":1,"remove":1,"import":0}
{"type":"apply_start","action":"create","addr":"terraform_data.web"}
{"type":"apply_progress","action":"create","addr":"terraform_data.web","elapsed_seconds":1}
{"type":"apply_complete","action":"create","addr":"terraform_data.web","elapsed_seconds":2}
{"type":"apply_errored","action":"create","addr":"terraform_data.web"}
{"type":"diagnostic","severity":"warning","summary":"Deprecated attribute","detail":"Use id instead."}
{"type":"outputs","outputs":{"message":{"sensitive":false,"value":"koreograf"},"secret":{"sensitive":true}}}
{"type":"limit","events":2000,"bytes":4194304}
```

`action` is one of `create`, `update`, `delete`, `replace`, `read`, or `no-op`. A `change_summary` keeps the counts from the plan or the apply. The page uses it for the add / change / destroy bar and falls back to the planned resources while the summary has not arrived. `elapsed_seconds` is present when OpenTofu reported progress for that resource. A diagnostic keeps `error` or `warning`, its summary, and its optional detail. For `outputs`, a sensitive value is not stored at all.

The entry has `"sensitive": true` and no `value`. A non-sensitive value is stored as text.

The runner sanitises every line. It accepts only the fields above and trims each text field to 4,000 characters. It replaces the job work directory and data directory with `[work]`. It stops the structured stream after 2,000 events or 4 MiB with one final `limit` event. A single JSON line above 64 KiB is dropped. Unknown UI event types keep only their `@message` as a raw line and write no structured event.

The raw log therefore never becomes a wall of JSON. A recognised type with an unexpected shape falls back to the same clipped raw path. After the cap, a late `change_summary` still uses a separate budget of 16 events and 64 KiB. A very large apply therefore keeps a complete add / change / destroy summary.

For the raw `stdout` stream, each parsed line is replaced by its `@message`. A short derived line replaces a missing message, such as `terraform_data.web: Plan to create` or `Output message: koreograf`. An output line with a sensitive value says `(sensitive value)` and never contains the value. Lines that are not JSON stay exactly as they are. This includes every `tofu init` and each `KOREOGRAF` wrapper line.

The job page shows the same **Structured** and **Raw log** switch and the same `koreograf.job-output-view` preference when the job is OpenTofu and `tofu_events` exist. The structured view has a live add / change / destroy summary. It shows a resource list with an action badge and the apply status or elapsed time. It shows diagnostics with their severity and the outputs with sensitive values hidden. It does not reuse the Ansible host tree. A Shell job and an OpenTofu job without events stay on the raw log and do not show an empty view.

Live events arrive on the existing `/api/jobs/{id}/events` SSE stream as `tofu` events. The page does not poll. The view uses `textContent` and allowlisted classes, never event data as markup.

## Retention

`KOREOGRAF_JOB_LOG_RETENTION_DAYS` bounds the output and the work directory. The default is 30 days. `0` turns pruning off. Only finished jobs count. A job needs a status of `successful`, `failed`, or `canceled` and a `finished_at` older than the cutoff. `pending` and `running` jobs and a job without `finished_at` keep their events and directory.

A prune runs once shortly after startup and then at most once every 24 hours while the process is up. The first pass runs in the background after the port is open, on the blocking pool. A large history therefore does not delay the first start. It deletes `job_events` only for finished jobs that still have events, in bounded batches of at most 20,000 event rows. It releases the database lock between batches, so a large prune does not stall other requests. A separate sweep removes `data/jobs/<id>` for every finished job past the cutoff.

It reads the work-directory listing and asks the database about only those ids, so it does not walk the whole job history. A second run therefore does no event delete for a job whose output is already gone. The directory removal never follows a symlink and treats a missing directory as already gone. The `jobs` row stays with its status, timings, name, trigger, launch actor, failed hosts, and workflow references. History, the dashboard, metrics, and host run history therefore keep working. The prune does not read or log a credential file, an extra variable, or another secret.

When a pass removes events or directories it writes one log line. The line has the job, event, and directory counts, and names `KOREOGRAF_JOB_LOG_RETENTION_DAYS`. An operator can use that line to see why old output disappeared.

A pruned job still opens from the job list. Its log area shows the normal empty state, and `GET /api/jobs/{id}/output` returns no lines.

### Upgrading

Installations that predate retention kept every finished job's output and work directory. The default of 30 days now applies on the first start after the upgrade. Output and `data/jobs/<id>` directories older than 30 days are removed shortly after the port opens. To keep more, set `KOREOGRAF_JOB_LOG_RETENTION_DAYS` before that first start. `0` keeps everything. The `jobs` rows stay either way, so history, metrics, and host run history are unaffected.

Workflow runs follow their own bound, `KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS`; see [Workflows and webhooks](workflows-webhooks.md#retention). That prune removes the `workflow_jobs` and `workflow_nodes` rows of a finished run. It never deletes a job or its output.

## Prompt on launch

A template can ask before it starts. Every launch from the template list, the overview quick launch, or an inventory host opens the launch dialog. Its title names the template. An Ansible dialog shows the inventory even when the inventory is not prompted. **Prompt on launch** opens the full dialog for every field its tool supports. Ansible offers inventory, credentials, limit, tags, skip tags, job type, verbosity, and extra variables.

OpenTofu offers credentials, the action, and extra variables. Shell offers credentials and extra variables. Cancel starts nothing. Confirm runs that one job with the dialog values and leaves the template row unchanged.

A template can instead mark single fields with **Prompt for these fields**. The launch button then opens the same dialog with only those fields, pre-filled from the template. A template with no prompts opens the dialog with no fields and confirms the stored values. **Prompt on launch** selects every field the tool supports and ticks the list. Clearing one field narrows the prompt to the remaining subset. A non-empty list is authoritative, and an empty list with the flag on still means every supported field.

`action` applies only to OpenTofu. The Ansible spec fields (`limit`, `tags`, `skip_tags`, `job_type`, and `verbosity`) apply only to Ansible. Shell offers only `credentials` and `extra_vars`. Forks, diff, the project, the entry path, and the execution environment stay unprompted.

An Ansible or OpenTofu template without prompt on launch and without per-field prompts also offers **Launch with options** for operators. That action opens the full dialog and sends `launch_with_options: true` with the run overrides. The flag is an explicit operator choice and unlocks every field the tool supports. The template's per-field list controls its own launch dialog, not that options run. `POST /api/templates/{id}/launch` with only `extra_vars`, or with none of the prompted fields, still uses the template. The same applies to hooks and scripts.

An override field is accepted in three cases. The template's non-empty list contains that field, prompt on launch is on with an empty list, or the body sets `launch_with_options: true`. Otherwise the API answers 400 `prompt_on_launch_is_off` when nothing is prompted. It answers `field_is_not_prompted` when some fields are prompted and this one is not. Hook extra variables still merge without that flag.

A successful, failed, or canceled job also offers **Relaunch with changes** for operators. The action appears when its current template has prompt on launch or at least one prompted field. The dialog is the launch dialog, pre-filled from the job's stored values instead of the current template. Confirm starts a new job with `trigger` `relaunch`. Fields that are not prompted stay as the job stored them, and prompted fields take the dialog values. The `POST /api/jobs/{id}/relaunch` body follows the same override rules as a template launch, including `launch_with_options`.

Relaunch never changes the original job or the template.

## Template groups

The Templates page lists the selected team's templates in collapsible group sections, in the saved group order. Groups belong to that team. The **Groups** button next to the list opens a manager for operators. It creates, renames, reorders, and deletes groups. Deleting a group keeps its templates and leaves them ungrouped. A template belongs to at most one group and picks it in the template form, where **Ungrouped** is the default.

The group filter above the list narrows the page to one group, all groups, or the ungrouped templates. It is hidden and the templates stay in one flat table when the team has no groups. A search or tool filter omits sections without a match. A group without matching templates shows only a compact hint. Choosing one group in the filter expands that section and ignores its collapsed state. A section collapses and expands on click, and the browser remembers the collapsed state for each team.

## Execution environments

An environment is an image, a pull policy (`if_not_present`, `always`, `never`), an optional `network`, and a tool (`ansible`, `opentofu`, or `shell`). The tool says which binaries the image must contain: `ansible-playbook` for Ansible, `tofu` for OpenTofu, and a shell for Shell. Koreograf does not add them. A new environment must choose one of the three tools, and the environment form preselects Ansible. Environments created before this field have `any` and keep working for every tool. An unchanged save keeps `any`, while creating one or changing the image requires a tool.

They appear under every tool as **any tool (legacy)** until someone edits them. A template may only use an environment whose tool is `any` or matches the template's tool. The API rejects a mismatch on save. A job stops before the container starts when an existing template no longer fits.

An environment has one of three scopes. **Global** is visible to every team, and only an administrator can create or change it. **Organization** is visible to every team in that organization. An owner of a team in the organization, or an administrator, can manage it. The organization is the organization of the team selected in the UI. **Team** stays private to that one team, and an owner of that team manages it.

A template may use any environment the selected team can see. The demo creates `quay.io/ansible/awx-ee:latest` on the demo team and attaches it to no template, so the first run works without an image pull.

Settings has one default execution environment for each tool under **Jobs**: Ansible, OpenTofu, and Shell. Each list offers only global environments of that tool, plus legacy `any` ones. Koreograf rejects a default of another tool, a non-global environment, or a missing id. Deleting an environment clears a default that pointed at it. The template overlay shows `Name (scope, tool)`. It lists matching environments first and legacy `any` ones last, and puts the default first as `Default: <name>`.

A template without its own environment uses its tool's default. The second empty choice, **No environment (run on the controller)**, stores an explicit decision and does not start a container even when a default exists. The API stores `no_environment: true` for that choice. Templates from before this change were marked that way, so they keep running on the controller after an upgrade. With runner mode `local` the environment is still ignored, and the job logs it. With `auto` and no container runtime the existing notice appears.

The container image has no local mode. `auto` uses the container runtime, and a saved `local` mode becomes `docker`. A job without a reachable `/var/run/docker.sock` fails at start with a line that names the socket and links to [Installation](installation.md).

On the first start Koreograf adds one global environment per tool and makes it the default for that tool: `Ansible (curated)`, `OpenTofu (curated)`, and `Shell (curated)`. The images are maintained upstream and pinned by digest. Renovate keeps the digests current. The step runs once and is idempotent. An existing installation gets the three environments added without changing or removing an environment an administrator created. An existing default stays.

If an administrator renames or deletes a seeded environment, a later start does not create it again. Set `KOREOGRAF_SEED_ENVIRONMENTS=0` to skip the step, for example on an air-gapped installation that loads its own images.

The **No environment** option appears only when this machine has the tool. The container image hides it. A template that still stores `no_environment: true` uses the tool default on its next run. When the runner must use a container and no environment is set, the job fails before it starts with `No default execution environment is set for <tool>. Set one under Settings → Jobs.` A job stores the resolved environment name and image in its parameters, so the Parameters tab shows which environment ran.

The Runtime page lists environments first and shows who each one applies to. `GET` and `PUT /api/environments/{id}` read and change the name, tool, image, pull policy, network, description, and scope. Omitting `scope` on create stores a team environment. Omitting it on update keeps the current scope. The image may be a tag or a digest reference (`name@sha256:…`). Collections, roles, and the OpenTofu cache stay under `data/cache/<team>/` for that team.

Without a `network` the job container gets the daemon's default bridge. A target that only lives in a Compose network or another user-defined network is then unreachable. Its service name resolves through the upstream DNS and times out. An address in that subnet times out too. Set `network` to a network the daemon knows. The Compose default network is the project name plus `_default`, for example `koreograf_default`, and that is the recommended value.

It reaches the targets by service name and does not tie the job to this container. `container:<name>` shares the network stack of another running container. It reaches everything that container reaches, including its published ports. The job then inherits that container's addresses. It fails when the container is recreated under another name or is not running. Only a plain name (letters, digits, `.`, `_`, `-`) or `container:<name>` is accepted.

An empty value keeps the default. The value is one argument to `docker run` or `podman run`, so it cannot add another option. The mount probe still runs with `--network none`.

Only an administrator may set `host` or `container:<name>`. The form and the API refuse it for every other account, including a team owner. `host` puts the job in the host network namespace, so the job reaches every service the host reaches and loses the isolation of the bridge. `container:<name>` gives the job the addresses and published ports of another container and follows that container's lifecycle. Both depend on the host and are therefore administrator-only. A non-administrator keeps plain named networks plus `bridge` and `none`.

Under `KOREOGRAF_LOCAL_RUNNER_FOR=admins` a stored environment with a privileged network is also refused at launch. This applies when a non-administrator starts the job, even though that account only attached an existing environment.

In the container the runner mounts the project read-only at `/runner/project`, the work directory at `/runner/work`, and the cache at `/cache`. The mount source has to be a path the container daemon can see. On the host that is the data directory. When Koreograf itself runs in a container, a path inside that container is not a daemon path. The source is then the daemon path of the data volume. Koreograf reads that path from its own container.

`KOREOGRAF_DATA_HOST` replaces it when the lookup is wrong. `--env-file` is not one of those mounts. This process reads the file and passes the values, so that path stays inside the Koreograf container.

The job container uses the controller's CA bundle. That is the system trust store of the process that started the job, with the certificates from `/etc/koreograf/ca` appended when that directory has any. The bundle is written to `/runner/work/ca-bundle.pem`. It is exported as `GIT_SSL_CAINFO`, `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE`, and `CURL_CA_BUNDLE`. A host that already trusts an internal Git server therefore trusts it inside the execution environment as well. A missing or empty system bundle leaves the image store unchanged.

The job process keeps the uid of the job directory. OpenSSH looks that uid up in `/etc/passwd` before it connects. A missing entry fails with `No user exists for uid` before the key or the password is used. When the image has no such entry, Koreograf reads `/etc/passwd` with `cat`, adds the uid, and mounts that copy read-only over `/etc/passwd`. An image without `cat` keeps the previous warning, and SSH can still fail.

The work directory contains the decrypted credential files for that job, including `container.env`. They are mode `0600` and owned by the user the container runs as, so the job can read them. Koreograf removes them when the job ends. The job container does not receive the Docker socket.

The container runs as the numeric owner of the work directory. An image whose default user is not root can therefore still create `/runner/work/tmp` when this process is root. A rootless Podman or Docker daemon maps that host user to container uid 0, so the job then uses `0:0`. Secret files stay mode `0600` and are not given to another user. The container is started with `--security-opt no-new-privileges` and `--cap-drop ALL`. Without `CAP_DAC_OVERRIDE` and `CAP_CHOWN`, a job running as `0:0` cannot write image paths owned by another uid, such as `/runner` in `awx-ee`.

The image gets a cleaned environment. `PATH` is local only, `HOME` is the work directory, `LANG=C.UTF-8`, and the `KOREOGRAF_*` variables. The server environment is not inherited. A configured HTTP proxy is added as `http_proxy` and `https_proxy`. That file is mode `0600` because the proxy password can sit in those values.

Runner modes are in [Configuration](configuration.md#environment-variables).

## Tools

Before a job does any work, the runner checks the tool it needs. In `auto`, a job fails at start when its tool is missing locally and no container runtime answers. `local` starts the job, and the missing tool fails the run in the job log. Missing `git` blocks project sync. Missing `ssh` is reported for Ansible. The failure line is the same as the overview notice.

It names the tool, the affected templates, and what to install. `koreograf doctor` prints the complete check. `GET /api/runner/preflight` runs it again for an administrator and refreshes the cached overview report. Installation paths are in [Installation](installation.md#run-on-a-machine).

The registry lives in `runner::tools()`. Another CLI tool needs an entry there and a branch in `src/wrapper.sh`. The three built-in tools:

| Id | Run |
| --- | --- |
| `ansible` | `ansible-playbook`, Galaxy into the team cache |
| `opentofu` | `tofu init`, then `plan` or `apply` |
| `shell` | a script from the project, or `spec.script` written as `inline.sh` |

A template stores one credential of each kind its tool uses. Ansible Vault is the exception. Several vault credentials can be attached, each with its own vault id, and only one of them may omit the id. The kinds follow the built-in types in AWX and the two useful Semaphore key-store types (SSH, and login with password). Semaphore's empty "None" type is left out. There is no custom credential-type designer, and no external lookup such as CyberArk, HashiCorp Vault, or a cloud secret manager.

| Kind | What the job receives |
| --- | --- |
| `ssh` | Machine login. A private key, a password, or both. Optional username, key passphrase, and become (`sudo`, `su`, `pbrun`, `pfexec`, `doas`, `dzdo`, `ksu`, `runas`). The password is a file with mode `0600`, not a command argument. |
| `vault` | Ansible Vault password, and an optional vault id. |
| `scm` | Git username and password, or an SSH key, for the Sync button and Galaxy step of a project that selects it. |
| `net` | Network username, password, optional key, and an enable password. |
| `aws`, `azure`, `gce`, `vmware`, `openstack` | Cloud credentials as environment variables. Google is a service-account file. |
| `registry` | Host, username, and password visible to the job. Koreograf does not run `docker login`. |
| `github`, `gitlab`, `galaxy`, `kubernetes`, `insights` | A token, or a username and password, for that service. |
| `env` | Extra environment variables as `KEY=value` lines. |
| `netbox` | An API address and a token. Inventory sources take both from this credential and never store the address. |

The template form offers only the kinds the selected tool uses:

| Tool | Kinds |
| --- | --- |
| `ansible` | `ssh`, `vault` |
| `opentofu` | `aws`, `azure`, `gce`, `vmware`, `openstack`, `kubernetes`, `env` |
| `shell` | `ssh`, `env` |

The runner writes every prepared credential into the job environment, but these are the kinds each tool reads. `scm`, `net`, `registry`, `github`, `gitlab`, `galaxy`, `insights`, and `netbox` belong to projects, inventory sources, or other services. The template never offers them. The API rejects a newly added kind that the tool does not use. A template from an older release keeps an assignment of another kind on save. The form shows it as a pill with a remove button until someone removes it.

Switching the tool in the form hides the kinds the new tool does not use and leaves them out of the save.

Secrets are stored with AES-GCM. The list API returns the name and the kind, never the secret. Opening one credential returns public fields such as the username and the names of stored secrets, still without the secret values. An owner can change the name and the secret. A stored password, private key, passphrase, or become password is shown with the usual password dots. Replacing those dots stores the new value.

Leaving them, or leaving the field empty, keeps the stored value. `clear` removes named secret fields. The kind stays as it was created. Files written for the job, including the container environment file, use mode `0600`.

## Job environment

The runner starts each job with its own `KOREOGRAF_*` variables. The server does not read them as its configuration, and they are not part of the [beta configuration contract](configuration.md#environment-variables). Set them from a template, a launch form, or a credential. A value exported in the server environment does not reach the job.

| Variable | Set from |
| --- | --- |
| `KOREOGRAF_TOOL` | the template tool (`ansible`, `opentofu`, or `shell`) |
| `KOREOGRAF_ACTION` | `plan` or `apply` for OpenTofu |
| `KOREOGRAF_ENTRYPOINT` | the playbook, module, or script path in the project |
| `KOREOGRAF_PROJECT`, `KOREOGRAF_WORK` | the project copy and the job work directory; `/runner/project` and `/runner/work` in a container |
| `KOREOGRAF_COLLECTIONS`, `KOREOGRAF_ROLES`, `KOREOGRAF_TOFU` | the team cache directories |
| `KOREOGRAF_TOFU_STATE` | the kept OpenTofu state directory for an OpenTofu job |
| `KOREOGRAF_INVENTORY`, `KOREOGRAF_EXTRA` | the inventory and extra-vars files in the work directory |
| `KOREOGRAF_FACT_CACHE` | the team and inventory fact cache directory when the template enables it |
| `KOREOGRAF_CHECK`, `KOREOGRAF_DIFF` | `1` for a check run and for diff output |
| `KOREOGRAF_TAGS`, `KOREOGRAF_SKIP_TAGS`, `KOREOGRAF_LIMIT`, `KOREOGRAF_FORKS`, `KOREOGRAF_VERBOSITY` | the launch options for an Ansible job |
| `KOREOGRAF_VAULT_FILE`, `KOREOGRAF_VAULT_ID`, `KOREOGRAF_VAULT_LIST` | the attached Ansible Vault credentials; the list holds one `id|path` line per vault |
| `KOREOGRAF_AUTH_EXTRA` | the extra-vars file of an `ssh` credential |
| `KOREOGRAF_PRIVATE_KEY`, `KOREOGRAF_REMOTE_USER`, `KOREOGRAF_CONNECTION_PASSWORD_FILE`, `KOREOGRAF_BECOME_METHOD`, `KOREOGRAF_BECOME_USER`, `KOREOGRAF_BECOME_PASSWORD_FILE` | the attached `ssh` credential |
| `KOREOGRAF_KEY_PASSPHRASE_FILE` | the passphrase of an `ssh` or `scm` credential |
| `KOREOGRAF_GIT_USERNAME`, `KOREOGRAF_GIT_PASSWORD_FILE`, `KOREOGRAF_GIT_SSH_KEY`, `KOREOGRAF_GIT_KEY_PASSPHRASE_FILE`, `KOREOGRAF_SSH_ASKPASS_FILE` | the selected `scm` credential for the project and Galaxy step |
| `KOREOGRAF_REGISTRY_HOST`, `KOREOGRAF_REGISTRY_USERNAME`, `KOREOGRAF_REGISTRY_PASSWORD` | the attached `registry` credential |
| `ANSIBLE_KOREOGRAF_EVENTS` | the structured event file next to the job log |

A password, private key, or passphrase is a file with mode `0600`, not the secret itself. The wrapper removes the Git files and unsets the Git variables before `ansible-playbook` starts. `koreograf git-ssh` reads `KOREOGRAF_GIT_SSH_KEY` for the same credential. Names under `KOREOGRAF_` are reserved in an `env` credential, so a job cannot replace them.

## Playbooks and inventory sources

`GET /api/projects/{id}/contents` reads an Ansible project and lists playbooks. A file counts in three cases. It ends in `.yml` or `.yaml`, the first content line is a list, and `hosts:` appears somewhere. `requirements.yml`, `galaxy.yml`, and role directories such as `tasks`, `handlers`, and `group_vars` stay out. A git project has to be synced first. The template offers the files that were found.

Another path can still be typed by hand.

### Path projects

`source_type` is `path` or `git`. A path project is a directory on the machine that runs Koreograf. In Docker or Helm that directory is inside the container. A bind mount on the host is not visible until it is mounted into the container.

With Compose, mount the directory read-only and list its parent in `KOREOGRAF_PROJECT_ROOTS`. The stock `docker-compose.yml` does not forward that variable, so both lines have to be added. The [Installation](installation.md#docker-compose) page shows the fragment. Create the project with `source` set to the container path, for example `/srv/projects/my-project`.

The process runs as uid 10001, with or without the Docker socket. A bind-mounted directory, and any `file://` git repository inside it, must be owned by uid 10001 or readable for it. Otherwise git reports `dubious ownership`. Own it with `chown -R 10001:10001 /srv/projects/my-project`. A checkout under the data directory is passed per command as `-c safe.directory=<path>`. There is no global `safe.directory=*`.

A remaining `dubious ownership` error is shown as a translated message that names the owner mismatch and the fix.

The Helm chart has no extra-volume value. Add a volume, a volume mount, and `KOREOGRAF_PROJECT_ROOTS` on the deployment. The examples directory in the image is always an allowed root. The seeded Demo project therefore runs without an extra mount.

An administrator can save a path outside the allowed roots. At run time the canonical directory still has to sit under one of those roots. That saved path therefore does not start until the directory is listed. `/`, `/etc`, `/proc`, `/sys`, `/dev`, `/run`, `/boot`, `/root`, `/var/run`, and the data directory are rejected for everyone. An operator can save a path only when it is already under an allowed root.

A public git project needs no mount. `revision` is optional. An empty revision follows the default branch. A non-empty revision is a branch, tag, or commit. It allows letters, digits, `.`, `/`, `_`, and `-`, at most 200 characters, and it must not start with `-`.

```json
{
  "name": "Koreograf",
  "source_type": "git",
  "source": "https://github.com/koreograf/koreograf.git",
  "revision": "v0.1.0-alpha.4"
}
```

Allowed git addresses are `http(s)`, `ssh`, `git@`, and `file`. A `file://` URL is accepted for an empty host or `localhost` and then follows the same root rules as a path project. The published image ships a minimal `/bin/sh` because git's local transport starts `git-upload-pack` through it. A `file://` sync therefore works there too. The repository must still be mounted under an allowed root and owned by or readable for uid 10001. Otherwise git reports `dubious ownership`; see [Path projects](#path-projects).

The checkout path gets a per-command `-c safe.directory=<path>`, never a global wildcard. A project may select one `scm` credential; a public repository needs none. Sync and **Update the project on launch** then use it. An HTTPS credential uses a temporary askpass helper and a password file with mode `0600`. An SSH key is used through a temporary `GIT_SSH` helper with `IdentitiesOnly=yes` and `StrictHostKeyChecking=accept-new`. A passphrase comes from a temporary askpass helper.

The temporary directory is private and removed after git, including on failure. A token-only credential uses `oauth2` for GitLab and `x-access-token` for GitHub when the username is empty. Do not put credentials in the URL. The API rejects `user:secret@host` and points at the credential field.

Token access uses a **Source control** credential, not the GitHub or GitLab token kind. For GitHub, set `source` to `https://github.com/example/project.git`, the user name to `x-access-token`, and the password field to the access token. For GitLab, set `source` to `https://gitlab.com/example/project.git`, the user name to `oauth2`, and the password field to the access token.

A template updates its git project on every launch. Turn **Update the project on launch** off to run the checkout from the last sync. The checkout then also runs when the remote cannot be reached. A revision pinned on the project stays as it is on disk until the next sync. In the German UI the checkbox is **Projekt vor dem Start aktualisieren**. The project still needs one successful sync.

One git project has one checkout under `data/checkouts/<project-id>`. Sync, a source or revision change that discards that checkout, and the copy into a job work directory take an exclusive lock for that project id. A second job or a sync of the same project waits until the current update or copy finishes, so the copied tree matches one commit. The lock is released when that step succeeds or fails. Jobs of different projects do not wait on each other.

Changing the type, source, or revision on the project page discards the old checkout and syncs again. A failed sync keeps the new settings and shows the error. The page also shows the time, commit, and status of the last sync. The Sync button stays available.

Inventory files are named `hosts` or `inventory`, or they live in `inventory/` and `inventories/`. A relative `inventory=` entry under `[defaults]` in `ansible.cfg` is included. `POST /api/inventories/import` stores the file text. INI and the usual YAML inventory show up in the host list. Ansible receives the same text.

Import and sync also read the `group_vars/` and `host_vars/` directories next to the inventory file in the project checkout. The usual shapes work: `group_vars/all.yml`, `group_vars/all/*.yml`, and a host directory such as `host_vars/web-01/*.yml`. The same shapes apply to `host_vars`. Files ending in `.yml`, `.yaml`, or `.json` are read. Koreograf skips hidden files, backup files ending in `~`, symlinks, directories below a group or host directory, and entries beyond the bound. At most 200 files and 1 MB of text are stored per source, and one file may be 256 KB.

A group or host can have both a file and a directory of the same name, such as `group_vars/web.yml` and `group_vars/web/`. The directory wins and the file is ignored. This matches Ansible. Effective variables use Ansible's order. `all` is lowest, and a child group overrides its parents. Host variables override group variables.

A file in the directory overrides an inline inventory variable with the same name. Several files in one group or host directory merge in filename order, so a later name wins. The host and group pages show this effective view. A vault-encrypted file (`$ANSIBLE_VAULT;`) is never decrypted in the browser. The page shows a masked placeholder for the file.

A job writes a single source to `inventory` and puts `group_vars/` and `host_vars/` beside it. With several sources, it writes `inventory.d/` and puts both directories inside that directory, where `ansible-playbook -i inventory.d` loads them. Every multi-source file moves into the group or host directory with the source position as a filename prefix, such as `group_vars/web/00-web.yml` and `group_vars/web/01-web.yml`. Ansible therefore merges the sources per key, and a later source wins only on a conflicting key. Vaulted files are copied verbatim, so an attached vault credential decrypts them for Ansible. A source without those directories is unchanged.

A file with `plugin:` is not executed. `plugin: netbox.netbox.nb_inventory` (also `plugin: netbox`) has a NetBox source. The controller fetches devices and, when asked, virtual machines. It groups them like the plugin (`sites_berlin`, `device_roles_web`) and stores INI. `group_names_raw: true` drops the key prefix, so the tag `webserver` becomes the group `webserver`. A tag and a role with the same slug merge into one group.

The preview and the sync result list such collisions. `load_config_context: true` adds the `config_context` of each device or virtual machine as host variables and stores a YAML inventory instead of INI. Nested objects stay nested, and playbooks can read them with `{{ ntp.server }}`. Every config-context string is written with the `!unsafe` tag, so Ansible never templates it. Keys that start with `ansible_` are dropped because they would change the connection. The preview and the sync result list them as `dropped_vars`.

Such an inventory does not count as administrator-saved for a local run. The credential holds the address and the token. The source stores neither, so every sync, preview, and connection test reads the address from the selected credential. Changing `url` on the credential applies to every inventory that uses it, without editing those sources. A source saved by an older release may still contain `api_endpoint`. The sync ignores it and uses the credential address.

An older auto-created `<name> Token` credential keeps working and appears as a normal credential that can be renamed. `validate_certs: false` skips certificate checks, writes a warning on each fetch, and shows a badge in the inventory list. Company CAs come from the mounted `/etc/koreograf/ca` directory described in [Installation](installation.md#company-certificate-authorities); Koreograf adds them to the public roots.

A NetBox address passes an address policy when the credential is saved and again on every source, preview, and connection test. Loopback, link-local and cloud-metadata (including `100.64.0.0/10` and `fd00:ec2::254`), unspecified, multicast, broadcast, and IPv4-mapped forms are rejected with `netbox_endpoint_is_blocked`. Hostnames are checked after a bounded DNS lookup. RFC1918 and IPv6 unique-local ranges remain allowed because NetBox commonly runs on an internal network. The resolved addresses are pinned for the request. When the request goes through a proxy and `no_proxy` does not exclude the host, the proxy resolves the name itself.

The address check still runs, but pinning does not apply. An inventory can have several sources, for example a file from the project and NetBox. Ansible receives each source as its own file. `POST /api/inventories/{id}/sync` refreshes every external source. Other inventory plugins are listed and cannot be executed here.

The NetBox form selects a required credential. It offers **New credential** to create one and return with it selected. It shows the selected credential's address as read-only text below the picker. It has no address or token field, and the token is never shown. The remaining fields are the grouping keys as checkboxes and the filters as key/value rows. The common filter keys are `status`, `site`, `tag`, and `role`; another key can be typed.

Advanced holds the certificate check, the plain-name option, the config-context option, and the host limit. `POST /api/inventories/netbox/preview` shows the host count, the groups with their host counts, and the variables of one sample host before a source is saved. It uses the selected credential and the same fetch as sync, writes nothing, and never returns the token. The UI masks variables whose names look secret (`*password*`, `*token*`, `*secret*`). Jobs still receive the real values.

`max_hosts` defaults to 2000 and may be set from 1 to 10000 per source. A fetch that would exceed it stops with an error naming the limit and `max_hosts`. The form and `POST /api/inventories/netbox/preview` accept the same field.

A job uses the inventory from the last sync. Launch does not call NetBox. Sync the inventory before the job when the host list should be current. With no `query_filters`, every device the API returns is imported. `ansible_host` is the host part of `primary_ip4`, then `primary_ip`, then `primary_ip6`. A null field or an address without a host is skipped, and a prefix length is removed.

The remaining text is kept only when it parses as an IP address, and the inventory gets that normalized address. Anything else leaves `ansible_host` unset and logs a warning with the device name. A device with none of those addresses is still listed and has no `ansible_host`. Virtual machines are included unless `virtual_machines` is false. A filter such as `status=active` leaves retired devices out:

```yaml
plugin: netbox.netbox.nb_inventory
api_endpoint: https://netbox.example.com
query_filters:
  - status: active
group_by:
  - sites
  - is_virtual
```

`netbox_id` is the numeric id from the endpoint that returned the host. A device and a virtual machine can share the same number. The sync also stores `netbox_type` as `device` or `virtual_machine`, so the host page links to the right NetBox page. A host from an older sync has no `netbox_url` until the next sync. `group_by` with `is_virtual` adds the groups `is_virtual_true` and `is_virtual_false`. It does not change `netbox_id`.

Two NetBox objects can sanitize to the same host name. The inventory keeps one host. A device wins over a virtual machine. Then the lower `netbox_id` wins. The kept host gets the groups of every duplicate. Its variables win on a conflict. It also gets the other variables of each duplicate. The source result lists each dropped duplicate in `warnings` with the host name and both `netbox_id` values. YAML host entries and group host lists contain each key once.

A group name contains only letters, digits, and underscores. A `-` or `.` in a NetBox slug becomes `_`. Repeated underscores collapse into one, and underscores at either end are removed. The tag `prod-fake` is the group `tags_prod_fake`, and the site `lab.west` is the group `sites_lab_west`; with `group_names_raw` they are `prod_fake` and `lab_west`. The host name keeps `-` and `.`. An inventory synced before this change receives the new group names on the next sync.

### Constructed inventories

A constructed inventory is a new inventory that uses the hosts of other inventories. It has at least one input inventory and at most eight. Every input belongs to the same team. An input cannot be a constructed inventory. Koreograf evaluates the constructed inventory again on each read and at job start. It stores no copy of the result.

The form selects the input inventories in their order and builds the limit, groups, composed variables, and keyed groups. The inputs are ordered chips that can be moved by drag or with Alt and an arrow. The limit builder suggests hosts and groups from the inputs and gives each chip an include, exclude, or intersect role. Group rows choose hosts and groups or take a custom expression. The YAML document stays available on the Advanced tab. It uses only these keys: `plugin`, `strict`, `source_vars`, `limit`, `compose`, `groups`, and `keyed_groups`. `plugin` must be `ansible.builtin.constructed`. A YAML document the form cannot show stays unchanged in the Advanced tab and the form does not overwrite it. Koreograf does not run `ansible-inventory` or the plugin on the controller.

`POST /api/inventories/constructed/preview` shows the number and the list of resulting hosts and groups. It also shows a sample host with masked variables. It warns for an empty group, a limit token that matches nothing, and a variable that the inputs do not contain. The preview uses the same team, input, plugin, `!unsafe`, and masking rules as saving. It writes nothing.

Koreograf merges the inputs in the saved order. A later input wins on a conflicting variable. `source_vars` adds variables to every host. `limit` keeps the hosts that match a host pattern. A pattern uses `*` and `?`. It matches the host name, a group name, or a parent group name. A leading `!` removes a match. A leading `&` requires a match. Separate patterns with a comma or a colon. The limit uses the groups that `groups` and `keyed_groups` add.

`compose` sets a host variable. The value is an expression. `groups` adds a host to a group when its expression is true. `keyed_groups` adds one group for each value of a variable. These keys are optional: `prefix`, `separator` (default `_`), `parent_group`, and `default_value`. `strict` is false by default and must be a boolean. With `strict: true`, an expression that fails stops the evaluation. With `strict: false`, Koreograf skips that value for that host.

Expressions use a small safe subset. They can read only host variables. They cannot read files or run commands.

- Values: quoted strings, numbers, `true`, `false`, `null`, and a list such as `["web", "db"]`.
- Variables: a name such as `ansible_os_family`. A missing variable is empty. The built-ins `inventory_hostname`, `inventory_hostname_short`, and `group_names` are always available.
- Operators: `==`, `!=`, `<`, `<=`, `>`, `>=`, `in`, `not in`, `and`, `or`, `not`, and `~`.
- Tests: `is defined` and `is not defined`.
- Methods: `.startswith()`, `.endswith()`, `.lower()`, `.upper()`, `.strip()`, and `.length()`.
- Filters: `lower`, `upper`, `trim`, `length`, `int`, `float`, `string`, and `default()`.
- Templates: `{{ expression }}` inside a text value.

An expression stops at 512 bytes. The YAML stops at 64 KiB. The result uses the normal inventory host and group limits. A bad expression or an unknown key returns an error. It does not stop the server. Koreograf masks a composed value when its expression reads a secret-looking variable or a value that is already masked. A keyed group never uses such a variable.

The host and group pages show the computed result. A job writes the result to `inventory` and keeps the `group_vars/` and `host_vars/` files of the inputs beside it. It writes the computed host variables to `host_vars/<host>/zz-constructed.yml`, so a `compose` value wins over an input file. A later input wins only on a conflicting key. A constructed inventory has no source to sync. Koreograf hides the Sync button, and the sync route returns an error. Deleting an input that a constructed inventory uses returns 409 `inventory_is_in_use`.

An Ansible template stores the run in `spec`. The fields are `job_type` `run` or `check`, `tags`, `skip_tags`, `limit`, and `diff`. They also include `verbosity` from 0 to 4 and `forks` from 1 to 50. Check starts `ansible-playbook --check`. When `tags` or `skip_tags` is set, the play can reach hosts without a task other than Gathering Facts. The job then stays `successful`, and Ansible exits 0.

The job page shows a warning and the log repeats it. A tag that runs a task does not warn. This includes a playbook that is only facts plus tasks for that tag. A limit that matches no hosts does not use this warning.

An Ansible template can keep a fact cache with **Ansible fact cache** (`fact_cache: true`). It is off by default. When it is off, the wrapper exports no cache variables, so the job runs vanilla `ansible-playbook`. When it is on and the job has an inventory, from the template or a prompt override, the wrapper sets four variables. `ANSIBLE_CACHE_PLUGIN=jsonfile`, `ANSIBLE_CACHE_PLUGIN_CONNECTION` to `data/cache/<team>/facts/<inventory>`, `ANSIBLE_CACHE_PLUGIN_TIMEOUT=86400`, and `ANSIBLE_GATHERING=smart`. The directory is mounted at `/cache/facts/<inventory>` in a container, has mode `0700`, and is removed when the inventory is deleted.

The template's current flag applies to a relaunch. It is not part of the job's stored parameters. Another team or another inventory gets a different directory, so facts never cross that boundary. An entry expires after one day. A fact gathered in a run writes that host's entry again. `smart` gathers a host only when its entry is missing or expired.

Clear cache leaves facts alone; delete the inventory to remove them sooner.

The cache matters when a role reads facts of a host outside `--limit`. Ansible still loads the complete inventory and still receives `--limit` as one unchanged argument. `groups['servers'][0]` names the first server in the full inventory, even when the limit covers only agents. Without cached facts, `hostvars` has no `ansible_facts` for that server in this run. A default such as `hostvars[groups['servers'][0]].ansible_facts.default_ipv4.address` stays undefined. With the cache, Ansible loads the server's facts into `hostvars` from the inventory scope.

The role's argument spec therefore resolves while the play still runs only on the agents. A role that reads facts of a host that has never been gathered, or whose entry has expired, still sees no facts for that host.

`POST /api/jobs/{id}/cancel` sets the job to `canceled` and stops the controller process. A job that is already `successful`, `failed`, or `canceled` answers 409 `job_is_not_running` and stays unchanged. A local job is its own process group. The group receives `SIGTERM`, then `SIGKILL` after two seconds if the job has not exited. That second signal also stops a child that ignored `SIGTERM`, including one that closed the job's output pipes. A container job is stopped with `docker kill` or `podman kill`, and the command's result is checked.

A container that is already gone counts as stopped. An engine that cannot be reached does not. Output that arrives after the cancel is discarded. The status stays `canceled`. A task Ansible already started on a remote host, such as a long `sleep`, is not stopped from here.

Each job stores the parameters of that launch. These are the template, tool, entry path, project, inventory, and each attached credential as name and kind (not the secret). They also include the resolved execution environment including a tool default, the spec, and the merged extra variables. For a Git project the job also stores the commit that it checked out, as a short hash and as the full hash, at launch. A later sync of the project does not change an older job. The job page has an Output tab and a Parameters tab.

The Parameters tab shows the short commit with the full hash as a tooltip. It calls the attached credentials **Credentials**, and it leaves rows such as limit, tags, and failed hosts out when they are empty. The header keeps the start time, who launched the job, the duration, and the exit code once the process has ended. A successful, failed, or canceled job can be started again from the job list and from the same row as the Output and Parameters tabs.

`POST /api/jobs/{id}/relaunch` uses the stored parameters, including the stored inventory, credentials, spec, and merged extra variables. It does not use the current template revision. It refreshes the inventory and credentials against the current database. A deleted inventory or credential, or one that moved to another team, therefore answers 404. The new row stores the original job id as `parameters.source_job_id`, and the Parameters tab links to it. The activity log records `relaunch`.

When local runs are limited to administrators, that check uses the stored parameters rather than only the template as it looks now. A stored shell script, entry path, project, or inventory can differ from the current template. It runs only when an administrator last saved the workflow that stored it. Adding `--limit` for failed hosts does not by itself count as a different command.

`{"only_failed_hosts": true}` is Ansible-only and sets `--limit` to the hosts that failed or were unreachable. A job that stored no such hosts rejects that flag. This includes a successful job and a cancel before any host failed. The job list offers that action only for a failed or canceled Ansible job with stored failed hosts. A play recap replaces earlier `fatal:` lines. When the recap never arrives, the fatal lines are kept.

`GET /api/jobs/{id}/output` downloads the output as text.

## Schedules

The Schedules entry in the menu is a table of every schedule of the selected team. It shows what it runs, how it repeats, the clock time, the next run, and when it ends. Schedules that need an answer are listed first. A switch pauses or resumes one. Edit opens the same form. The workflow page keeps the same table on its **Schedules** tab.

A template opens in its edit overlay from the list or from a schedule target. Every overlay is a dialog with a title, a close button, and actions at the bottom right. An edit with unsaved changes asks before a backdrop click or Escape discards it, and errors stay inside the dialog. The form groups its fields into General, Start, Repeat, End, and Preview. The form asks for a name, a date, a time, and a repeat in words: once, hourly, daily, weekly, or monthly. Weekly picks weekdays.

Monthly uses the day of the month from the start date and skips a month that has no such day. The series ends never, after a count, or on a date. The stored time is a local clock time plus a time zone, so 06:00 stays 06:00 when daylight saving changes.

A new schedule, a preview, and a changed start date reject a date more than one year before today. An edit that keeps the stored start date is allowed. A local time that falls into a daylight-saving gap runs shifted forward by the width of the gap. For example, 02:30 becomes 03:30 when the clocks jump from 02:00 to 03:00. A local time that occurs twice runs once, on the earlier offset.

The form has its own address. `#/schedules?edit=<id>` opens an existing schedule. The workflow page's **Schedules** tab opens the same form with `?tab=schedules&new=1` or `?tab=schedules&edit=<id>`. A reload keeps the form open, and Back closes it.

The template overlay has its own address. `#/templates?new=1` creates a template, and `#/templates?edit=<id>&tab=target` opens an existing one on a tab. A reload keeps the overlay open, and Back closes it.

The process checks about every 15 seconds. Before it starts a due row, it reads that schedule again. It claims the row with one update. The update requires `enabled = 1`, an empty claim, and the `next_run_at` that it read. The claim does not move `next_run_at`. It starts a run only when that update changes the row and the row is still due. Then it advances `next_run_at` after the start. A pause or an edit can land after the due list was loaded. That change does not start a run from the old row. The stored `next_run_at` stays the value that the pause or the edit wrote. A failed step after the claim leaves the occurrence due. A time that passed while Koreograf was stopped is not started. The list names that last missed time and asks whether to run it now. Accept starts one run with the saved template or workflow settings and empty extra variables. Decline starts nothing and clears the question. A failed start leaves the question in place.

A successful answer is not asked again. A later time stays where it is. If the previous run of that schedule is still going when the next time arrives, another run starts. The job trigger is `schedule`.

A saved edit stores the editing user. Later automatic runs start as that user and use that user's permissions at start time. The list shows that name. Pausing, resuming, and answering a missed run leave it unchanged. Answering still starts as the person who clicks. An automatic run also checks that this user may still start jobs in the team.

An administrator may. A missing, disabled, non-member, or viewer account does not. No job starts, that time stays missed, and the list asks for a new editor. Saving the schedule clears that notice. A blank editor is stored as the name `schedule` and is blocked the same way. This includes rows saved before this check.


## Email notifications

Jobs and workflow runs can send an email when they end. Set the SMTP server with `KOREOGRAF_SMTP_HOST`, `KOREOGRAF_SMTP_PORT`, `KOREOGRAF_SMTP_FROM`, `KOREOGRAF_SMTP_USERNAME`, `KOREOGRAF_SMTP_PASSWORD_FILE`, and `KOREOGRAF_SMTP_TLS`. The password file is read once at startup. Koreograf never shows the password in the UI, the API, or the log. TLS defaults to STARTTLS. Implicit TLS is available. A plain connection needs `plain` and logs a warning at startup. Certificates are checked against the native store and `/etc/koreograf/ca`.

A job template and a workflow template have a list of recipient addresses and events: `failed` (the default), `succeeded`, or `both`. The API rejects invalid addresses and control characters. The mail contains the template name, the job or run id, the result, the start time, the duration, and a link to the job or run page. It never contains job output or extra variables. Links use the first `KOREOGRAF_PUBLIC_URL` origin when set. Without it the link uses `http://localhost:<port>` from `KOREOGRAF_BIND`.

Sending runs in a background task. It does not block a request or the job end. A failed send retries three times in total with a short backoff and then stops. Each send writes one row in `mail_deliveries` with the time, recipients, result, and SMTP error. The rows follow `KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS` and the per-team row bound. This matches inbound webhook deliveries.

An administrator can send a test mail under **Settings → Email**. Without `KOREOGRAF_SMTP_HOST`, the recipient fields show a hint and nothing is sent.
