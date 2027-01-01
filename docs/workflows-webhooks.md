# Workflows and webhooks

## Workflows

The editor draws nodes and edges. The list creates a workflow in an overlay for the name and description, and saving opens the editor. The editor page keeps the canvas and inspector in the **Editor** tab. It keeps the run history in the **Runs** tab and the schedules in the **Schedules** tab. The delete action is in the **Danger Zone** tab for operators. `?tab=runs`, `?tab=schedules`, and `?tab=danger` open a tab directly.

The run view has no schedules or Danger Zone tab. `#/workflows?new=1` opens the same overlay after a reload, and Back closes it.

The canvas fits the whole graph when it opens. On a narrow screen the page keeps its width and only the graph pans and zooms. The node panel opens as a bottom sheet and collapses to give the canvas more room. The `+`, `−`, **Fit**, and **100 %** controls, Ctrl+wheel, and the `+`, `−`, `0`, and `F` keys zoom, fit, and reset. Drag empty canvas to pan, and a minimap appears for more than twelve nodes.

An empty canvas offers **Add first step** in the middle. It opens the same full node fields in an overlay. Right-click empty canvas to add a node. The full node fields open in an overlay, and the node lands near the click. With the canvas focused, the context menu key or Shift+F10 opens the same menu. Each node shows success, failure, and always output handles.

The plus on a handle opens the same overlay and inserts the new node already connected with that type. Each card also shows the tool icon, the template name, and a badge for a validation problem. It shows a chip for each active override: limit, tags, inventory, or an OpenTofu apply. Dropping a dragged connection on empty canvas opens the overlay too and connects the new node on success. Right-click a node or use its menu to edit, delete, or connect it. Editing opens the same full node fields in an edit overlay with Save and Cancel.

Enter or a double-click on a focused node opens it too. A left click only selects the node and shows a read-only summary in the side panel. Selecting an edge shows its details there, and Edit edge opens an overlay to change its type or delete it.

A run lists each node's status, start, end, and duration under the canvas. Each node also shows a status icon, its status text, and its duration, and the legend includes skipped. Taken edges stay bright and untaken edges dim. A successful run with a handled failure says so in the run summary. Clicking a node opens that job's output on top of the workflow. The first error starts above the collapsed setup output, and Escape closes the overlay and returns focus to the node.

The run links back to the workflow once. A running run can be canceled there, while a finished run can be relaunched as a whole. The workflow list shows the last run's status and time.

A run keeps the graph it started with. Saving the workflow later does not change a run that is already going, and the run view shows that stored graph. An empty stored graph stays empty. A relaunch starts the current workflow. A run from before this snapshot uses the current workflow graph when that workflow still exists.

A node can override the template's inventory, credential, extra variables, and the Ansible or OpenTofu options. Another credential replaces only the same kind, so a different SSH login keeps the vault passwords. Clearing the credential removes every credential for that node. Untouched fields keep the template value, so one template can patch a test inventory and then the production inventory. The Connections section lists each outgoing edge in its own row. Change its target there or remove it, and add another edge with a type, a target, and **Add edge**.

The primary way to wire an edge is to right-click a node (or open its menu button) and choose **Connect**. Then click the target node or drag from the source to it. A dialog then asks whether the edge starts on success, failure, or always. Koreograf refuses self-links and the same source, target, and `when`. An edge applies on `success`, `failure`, or `always`. Each edge carries an arrow, a type chip, and a stroke style that also works without colour.

Click near the line to select it. The inspector names the source and target, and either name selects that node. It can also change the type or delete the edge. Tab to a node or edge; Enter or Space selects it. Delete or Backspace removes the focused edge or node without a dialog and offers **Undo** in a toast. Ctrl/Cmd+Z undoes graph changes.

Ctrl/Cmd+Shift+Z or Ctrl+Y redoes them, and the Undo and Redo toolbar buttons do the same. `?` lists the shortcuts. In connect mode, Enter or Space on the target finishes the connection and Escape cancels. The browser tab names the workflow, and a run names itself there too.

A node with two or more predecessors shows the convergence control. It starts on `any` as soon as one matching edge is ready. It starts on `all` when every predecessor satisfies its edge condition, where a skipped branch counts as not met. The node carries an `ALL` or `ANY` badge on its input side when the control applies. A failure counts as handled when a `failure` or `always` edge leaves that node. The API rejects cycles.

The editor saves an empty graph but cannot start it.

Cancel sets the job to `canceled` and stops the controller process. The workflow treats that like a failure so a failure edge can continue. That edge can start during the two seconds between `SIGTERM` and `SIGKILL`. A task already started on a remote host is not stopped; see [Jobs](jobs.md).

A workflow can also start from a schedule in the workflow page's **Schedules** tab, which links as `#/workflows/<id>?tab=schedules`. The delete action is in the **Danger Zone** tab for operators. The form, the missed-run question, and the check interval are in [Schedules](jobs.md#schedules).

## Retention

`KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS` bounds the run history. The default is 90 days. `0` turns pruning off. Only finished runs count. A run needs a status of `successful`, `failed`, or `canceled` and a `finished_at` older than the cutoff. `pending` and `running` runs and a run without `finished_at` stay.

A prune runs once shortly after startup and then at most once every 24 hours while the process is up. The first pass runs in the background after the port is open, on the blocking pool. A large history therefore does not delay the first start. It deletes `workflow_jobs` and `workflow_nodes` together in bounded batches and releases the database lock between batches. The job rows and output of the nodes keep following `KOREOGRAF_JOB_LOG_RETENTION_DAYS`; this prune never deletes a job. A second pass therefore removes nothing.

Each pass writes one log line with the run and node counts and names `KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS`. The workflow history lists the remaining runs, and a pruned run answers `404` like any other missing run. A relaunch of a workflow-node job whose run was pruned cannot resolve the run's workflow. With local runs limited to administrators, Koreograf refuses that relaunch. Start the workflow again instead.

Deleting a workflow first cancels every `pending` or `running` run. It also stops every open job linked to its runs, including a relaunch whose original run has finished. It then removes the runs and nodes in the same transaction as the workflow and its schedules. A deleted workflow therefore leaves no history behind, and none of its jobs stay `pending` or `running`. A workflow that a hook still uses cannot be deleted. Runs that never belonged to a workflow are not affected.

Installations that predate this bound kept every finished run. The default of 90 days applies on the first start after the upgrade. Runs older than 90 days and their nodes are removed shortly after the port opens. To keep more, set `KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS` before that first start. `0` keeps everything.

`KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS` bounds the inbound webhook deliveries. The default is 30 days. `0` disables pruning and keeps every delivery. Independently of that cutoff, each team keeps at most the newest 1000 deliveries, so the smaller bound wins. A prune runs once shortly after startup and then at most once every 24 hours. It runs in bounded batches that release the database lock between batches.

It removes old rows, rows beyond the newest 1000 of each team, and rows whose hook no longer exists. It never reads or logs a payload.

Each pass writes one log line with the removed count and names `KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS`; a second pass removes nothing. The hook page still lists the newest deliveries and says that retention removes older ones. A pruned delivery is a normal absence: nothing links to it. Deleting a hook removes its deliveries in the same transaction as the hook, so a deleted webhook leaves no history behind.

## Webhooks

`POST /hooks/{id}/{token}` is public. The token is the authentication. Alertmanager reads `alerts[].labels.alertname` and `status`. Grafana reads the older format with `state` and `ruleName`. Otherwise an `alertname` field is enough. `alerting` becomes `firing`, and `ok` becomes `resolved`.

A match on alert name and status (`firing`, `resolved`, `any`) starts the template or the workflow. At most 10 starts per call. A valid token answers 200 even when no alert matches. A wrong token is 401. An unknown id is 404.

`GET /api/v1/hooks/deliveries` returns the newest deliveries of the header team, newest first and at most 30, whatever their hook. Each row carries the hook name, so the hook page can label deliveries from every webhook in one table. `GET /api/v1/hooks/{id}/deliveries` stays as an alias for older clients and ignores `{id}`. The team in `X-Team-Id` decides what either list contains.

Variables are built in this order: template extra variables, then the hook's variables, then the event (`alertname`, `status`, `instance`, `summary`, `event`). A hook `heal_action` does not override a label of the same name.

Alertmanager:

```yaml
receivers:
  - name: koreograf
    webhook_configs:
      - url: http://koreograf.example.com/hooks/HOOK_ID/TOKEN
        send_resolved: true
```

Grafana, contact point Webhook, same URL. In the UI an operator creates the hook and sees the finished URL. `Trigger now` (German: `Jetzt auslösen`) asks for confirmation and names the target. It then sends an Alertmanager body with the stored alert name. That button runs as the signed-in user. A public call stays anonymous, so it does not start a local job while local runs are limited to administrators.

Event values reach Ansible as unsafe strings.

## Demo

The playbooks, the role, and the scripts are in [examples/demo](../examples/demo).

1. Sign in as `admin`. The password comes from the environment or from `data/initial-admin-password`.
2. Select the team `Plattform`.
3. On the overview, press `Test alert` (German: `Test-Alert`).
4. The workflow `Self-Heal Ablauf` starts. The health check is shell. On success the Ansible role `incident_report` runs on the controller and writes a report into the job directory. On failure, `escalate.sh` runs.
5. The role deletes only file names that the hook lists in `incident_report_cleanup_files`, and only under the job work directory. The demo hook sets `heal_action` to `cleanup-tmp` and the file `stale.tmp`.

A second Ansible run shows the role coming from the cache in the log.
