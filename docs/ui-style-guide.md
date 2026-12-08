# UI style guide

This guide describes the browser UI as it exists today. `web/app.css`, `web/js/`, and the language files are the source of truth. Read this page before you change a page, an overlay, or a string. The guide is not a redesign. A visual change needs its own issue.

## Principles

- The UI stays quiet and readable. Content comes first, decoration second.
- German is the default language. Every visible string is a key in `web/i18n/<feature>/de.json` and `web/i18n/<feature>/en.json`. The server merges them into `/i18n/de.json` and `/i18n/en.json`. Nothing is hard-coded. The two catalogs list the same keys.
- Use the shared helpers (`shell`, `table`, `pill`, `openDialog`, `openEditDialog`) before you write markup of your own.
- New colors and sizes come from the tokens in `web/app.css`. Do not add raw colors or one-off spacing to a page.

## Layout and tokens

The signed-in UI uses the `.shell` grid. It has a 232 px sidebar and a flexible main column. `.main` carries the page padding and the `#main` landmark. The sidebar holds `.side`, `.nav`, `.nav-group`, and `.nav-label`. A page starts with `.top`, which holds the `h1` and page actions. The sidebar foot (`.side-foot`) sits at the bottom. It holds the account link, the build line with the repository link, the theme switch, the language switch, and the sign-out button.

When the signed-in account has no team, `needTeam()` shows one card. The card asks an administrator to add the account to a team. The page title follows the route. The sidebar omits the Operations, Automation, and Resources groups, so no link leads back to the same card. A viewer gets no Team link. An administrator keeps Team and Organizations in the sidebar, plus the Administration group with Users.

All design tokens are custom properties on `:root` in `web/app.css`.

### Colors

| Token | Use |
| --- | --- |
| `--ink` | Body text and dark surfaces |
| `--paper` | Page background |
| `--panel` | Cards, dialogs, and controls |
| `--line` | Separators, cards, and table rules |
| `--field-line` | Input, select, textarea, and chip field borders |
| `--muted` | Secondary text and help text |
| `--accent` | Links, focus rings, primary buttons, selected tabs |
| `--accent-soft` | Chips and selected choices |
| `--on-accent` | Text on a primary button |
| `--good`, `--good-bg` | Success banner and successful status |
| `--bad`, `--bad-bg` | Error banner, destructive button, failed status |
| `--warn`, `--warn-bg` | Warning banner and pending status |
| `--info`, `--info-bg` | Running status and the workflow inspector |
| `--side`, `--side-text` | Sidebar background and text |
| `--side-muted`, `--side-link`, `--side-hover`, `--side-strong` | Sidebar labels, links, hover, and strong text |
| `--side-control`, `--side-line` | Sidebar selects and their borders |
| `--control`, `--control-hover` | Inputs, buttons, menus, and their hover border |
| `--hover`, `--row-hover`, `--chip-hover` | Menu, table row, and chip hover |
| `--skipped-bg`, `--flag-bg` | Skipped status and the flag placeholder |
| `--danger-line`, `--accent-line` | Danger and accent borders |
| `--switch-off`, `--switch-thumb` | Switch track and knob |
| `--canvas`, `--canvas-dot` | Workflow canvas and its grid |
| `--overlay` | Dialog and scrim backdrop |
| `--glow` | Sign-in page corner glow |
| `--mark-bg`, `--mark-line` | Brand mark |
| `--neutral-line` | Neutral workflow edges |
| `--log-bg`, `--log-text`, `--log-key`, `--log-value` | Job log and structured data |
| `--log-stderr`, `--log-stderr-bg` | stderr text and its gutter background |
| `--log-ansi-red` | ANSI colours for the job log, through `--log-ansi-bright-white` |
| `--shadow` | Card, menu, and dialog elevation |

The light palette is the default. The dark palette redefines the same tokens under `:root[data-theme="dark"]`. A page never carries its own colours. The theme switch offers `system`, `light`, and `dark`. It stores the choice in `localStorage` under `koreograf.theme`. The resolved value is the `data-theme` attribute on `<html>`. `system` follows `prefers-color-scheme` and updates when the desktop changes.

### Typography

- `--sans` is the body font. The base size is 15 px with a 1.45 line height.
- `--serif` is for the page title (`h1`), the wordmark, and large statistics.
- `--mono` is for commands, log output, IDs, and paths. Use it through `code`, `.mono`, or `.tool`.

### Shape and spacing

- Text fields and selects use an 8 px radius. `.btn` uses 9 px. The ticket-like `.btn.pill` and status `.pill` use a full radius. `.banner` uses 10 px, `.card` uses 14 px, and `.overlay-card` uses 16 px.
- Prefer spacing steps of 4, 8, 10, 12, 16, and 24 px. `web/app.css` already uses 2, 6, 14, 18, 20, and 28 px in a few places. Do not add a new value when one of the preferred steps fits.
- `.btn` is 7 px by 12 px with 8 px to the next button. `.btn.compact` is 4 px by 8 px for table rows.
- `.field` stacks a label and a control with a 4 px gap. `.form` stacks fields with 10 px. `.form-section` separates groups with a top border and 14 px above the first field.

## Components

### Buttons

Use `.btn` for a normal action. Use `.btn.primary` for the one main action on a page or in a dialog. Use `.btn.danger` for a destructive action. Use `.btn.ghost` for a quiet action. Use `.btn.pill` for a rounded action. `.btn.compact` fits a table row. Disabled buttons use the `disabled` attribute.

```html
<button class="btn" type="button">Cancel</button>
<button class="btn primary" type="submit">Save</button>
<button class="btn danger" type="button">Delete</button>
<button class="btn ghost" type="button" aria-label="Close">×</button>
<button class="btn compact" type="button">Edit</button>
<a class="btn pill" href="#/runtime?edit=ID">Edit</a>
<button class="btn primary" type="button" disabled>Save</button>
```

Use a link with `.btn` when it navigates (`<a class="btn" ...>`). Use a `button` with `type="button"` when it runs code. Use `type="submit"` only inside a form.

A destructive action asks first. Existing dialogs call `confirmDialog({ title, body: t("delete_this_...", { name: item.name }), confirmLabel: t("delete"), danger: true })`. An edit dialog can also put the delete button in `.dialog-danger`. Do not delete a named object on a single click.

### Fields

Every control sits in a `<label class="field">`. The label text is the first `span`. Add the `required` class and the `required` attribute when the field is required. The class adds the red asterisk. Help text is a `.small.muted` paragraph or span. Field errors use `.field-error`. The script adds it with `aria-live="polite"`, sets `aria-invalid` on the control, and points `aria-describedby` at the message. The message names the rule, such as the minimum length or the allowed range. Do not only ask for a valid value.

```html
<label class="field required">
  <span>Name</span>
  <input name="name" required>
</label>
<label class="field">
  <span>Description</span>
  <input name="description">
  <span class="small muted">Shown in the list.</span>
  <span class="field-error"></span>
</label>
```

Use `.field-row` for a few related controls that fit on one line. Use `.field-grid` for a responsive two-column group. Use `.form-section` for a titled group inside a long form. Use `.filter-bar` for a page filter bar that mixes a search field, labelled selects, and a button. It lines the controls up on their bottom edge and drops the search field's bottom margin. A header row with a long value, such as the workflow editor's description, uses `.wf-meta-row`. The value field grows into the free space, ends in an ellipsis when it cannot, and carries the full value in `title`.

```html
<div class="field-grid">
  <label class="field"><span>Project</span><select name="project_id"></select></label>
  <label class="field"><span>Inventory</span><select name="inventory_id"></select></label>
</div>
<div class="form-section">
  <h2>Options</h2>
  <label class="field"><span>Verbosity</span><select class="fit" name="verbosity"></select></label>
</div>
```

Use `.check` for one checkbox, `.check-grid` for a group of checkboxes, and `.check-row` for a checkbox with its label. Use `.chips`, `.chip`, `.chip-remove`, and `.chip-entry` for a list of typed values such as tags. Use `.switch` for an on/off control. Widths are explicit classes: `.fit`, `.tiny`, and `.chips-field`. Do not set widths in a `style` attribute.

### Lists and tables

Every table goes through the `table` helper or reproduces its markup. That is `.table-wrap` outside, `.table` inside, and an empty state. The helper renders the empty state as a muted row when there are no rows.

```html
<div class="table-wrap">
  <table class="table">
    <thead><tr><th>Name</th><th>Status</th><th></th></tr></thead>
    <tbody>
      <tr><td><a href="#/jobs/ID">Job name</a></td><td><span class="pill successful">Successful</span></td><td class="actions"><button class="btn compact" type="button">Edit</button></td></tr>
    </tbody>
  </table>
</div>
```

A list page puts its search in `.search`, optional filters in `.filter-row`, and the table in a card. Table headers are uppercase and muted. Numbers use `.num`, narrow columns use `.tight`, and the last action column uses `.actions`. Paging keeps the current page in the address, as the job list does. The account page's API token list follows the same table shape. It has a create form above the table and a revoke button in the action column.

A file path in a cell uses `td.entry` with a `span.entry-path` inside. The span stays on one line, ends in an ellipsis when the column is narrow, and carries the full path in `title`. The templates list shows the pattern.

A name column uses `td.cell-name`. The cell stays on one line and ends in an ellipsis when the column is narrow. Its link carries the full value in `title`. A host name uses `.host-name`, so it stays on one line and never breaks inside the word. The 640 px card layout restores normal wrapping for both. The overview tables use a fixed column layout above 640 px, so a long name never pushes a status pill out of the card. A template row keeps one primary Launch button. When the template has no prompted field, a `.row-menu` beside it holds Launch with options.

### Status pills

`pill(status)` renders a `.pill` span with the translated label. The status is also the class: `.pending`, `.running`, `.successful`, `.failed`, `.canceled`, `.skipped`, and `.warn`. The label carries the meaning. The color is a second signal.

```html
<span class="pill running">Running</span>
<span class="pill failed">Failed</span>
```

### Banners

Use `.banner` with `.good`, `.bad`, or `.warn`. A save confirmation is `.banner.good` with `role="status"`. A failed request is `.banner.bad` with `role="alert"` at the top of the dialog body or the page. A persistent caveat is `.banner.warn`.

```html
<div class="banner good" role="status">Saved.</div>
<div class="banner bad" role="alert">The name is already in use.</div>
<p class="banner warn">This environment uses a proxy.</p>
```

### KPI tiles and the attention list

The overview starts with `.kpi-row`, one `.kpi` link per number. The tile holds `.kpi-label`, `.kpi-value`, and an optional `.kpi-hint`. The value uses `--sans` and `tabular-nums`. A `.kpi.warn` tile uses the `--warn` pair and a `.kpi.bad` tile the `--bad` pair, so the tone works in both themes. The whole tile is the link. Never put a nested button in it.

`Needs attention` is one `.attention-list` inside a card. Each `.attention-item` carries a status pill, an `.attention-body` with the object link and its relative time, and `.attention-actions` with the action links or buttons. An empty list renders one `.attention-clear` line instead of empty cards.

The glance cards below the main row use `.glance-grid`, so every card keeps its natural height. A card with nothing to show collapses to one `.glance-healthy` line instead of a stat pair, help text, and an empty table. A populated card keeps its counts, help text, and list, so a mixed row shows a short healthy card next to a tall list. A glance card links to its list with a `.glance-link` text link and an arrow. Do not use a `.btn.compact` that looks like a toggle. The host card counts failed, unreachable, and stale hosts, so its title uses the dashboard key `dashboard.problem_hosts`. `jobs.problem_hosts` stays the filter title on the job page.

The overview header carries its one primary action, `Launch template`, in the `shell` actions slot. A Quick launch card lists the team's recent templates in `.quick-launch-list`. Each `.quick-launch-item` keeps the name and its Start button on one row. The header action opens a picker whose `.picker-list` holds one `.picker-option` button per template. Both a picker option and a Start button open the same launch dialog as the templates page. Test alert stays a secondary `.btn`.

### Tabs

Page-level tabs use `.page-tabs` and `.page-tab` above the panels. The selected tab carries an accent underline instead of a pill, so it never looks like a range control. A range or view switch inside a page uses `.segmented` with one `.segment` button per choice and `aria-pressed` on the selected one. Tabs inside an overlay use `.dialog-tabs`, `.dialog-tab`, and `.dialog-panel`. The overlay helper sets `role="tablist"`, `role="tab"`, `role="tabpanel"`, `aria-selected`, and `tabindex`.

```html
<div class="page-tabs" role="tablist">
  <button class="page-tab" type="button" role="tab" aria-selected="true">Overview</button>
  <button class="page-tab" type="button" role="tab" aria-selected="false">Dashboard</button>
</div>
<div class="segmented" role="group" aria-label="Range">
  <button class="segment" type="button" aria-pressed="true">Today</button>
  <button class="segment" type="button" aria-pressed="false">7 days</button>
</div>
```

### Overlay dialog

Use `.overlay` for the backdrop and `.overlay-card` for the panel. `openDialog` builds the rest: `.dialog`, `.dialog-head`, `.dialog-body`, `.dialog-actions`, `.dialog-buttons`, and `.dialog-danger`. `.dialog-footer` is the narrow-screen footer. `.dialog-close` is the `×` button. `.overlay-card.dialog` is 40 rem wide. `.overlay-card.dialog.wide` is 920 px.

```html
<div class="overlay">
  <div class="overlay-card dialog" role="dialog" aria-modal="true" aria-labelledby="dialog-title">
    <div class="dialog-head"><h2 id="dialog-title">Edit template</h2><button class="btn ghost dialog-close" type="button" aria-label="Close">×</button></div>
    <form class="dialog-form">
      <div class="dialog-body"></div>
      <div class="dialog-actions">
        <div class="dialog-danger"><button class="btn danger" type="button">Delete</button></div>
        <div class="dialog-buttons"><button class="btn" type="button">Cancel</button><button class="btn pill primary" type="submit">Save</button></div>
      </div>
    </form>
  </div>
</div>
```

### Assistant panel

When the assistant is enabled, `.assistant-dock` sits fixed in the bottom-right corner with `.assistant-launcher`. The launcher opens `.assistant-panel`, which is mounted outside `#app`. A route change therefore keeps the transcript and a pending confirmation. The panel reuses `.assistant-thread`, `.assistant-message`, `.assistant-confirm`, `.assistant-arguments`, and `.assistant-compose` from the assistant feature. A confirmation card lists the target team and the redacted arguments in `.assistant-arguments`. It offers **Launch without assistant values** when the assistant proposed extra variables. Assistant answers render the safe Markdown subset in `.assistant-markdown` (bold, inline code, lists, and http(s) links). User turns stay escaped text. A reload restores the transcript from `sessionStorage`. `.assistant-context-chip` carries the current page. Its `.chip-remove` drops the context for the next message. The panel is `role="dialog"`, the launcher carries `aria-expanded`, Escape closes it, and focus moves to the composer and back to the launcher. The launcher hides while a focused control in `main` would sit under it, so it never covers that control. At 640 px the panel becomes a fullscreen sheet with `100dvh` and safe-area padding. The assistant has no sidebar entry.

### Logs and code

Use `.log` for job output, `.log-tools` for its search and controls, and `pre.vars` for structured data. `.log.wrap` and `.log-summary` are supported variants. Use `code` or `.mono` for inline identifiers. Keep the log text selectable. Never put a catalog key in it.

The raw log renders ANSI as allowlisted spans: `.ansi-fg-red`, `.ansi-fg-green`, `.ansi-bg-green`, `.ansi-bold`, `.ansi-dim`, `.ansi-italic`, and `.ansi-underline`. Build them with `textContent`, never with raw escape text or markup. stderr keeps `.stderr` and adds a light background and an inset left gutter. A finished process adds one `Exit code: N` system line. The job header shows the same code next to `#job-duration`.

A raw log line for Ansible or OpenTofu also carries a pattern class. `.log-head` marks a `PLAY`, `TASK`, `PLAY RECAP`, handler, `Plan:`, or `Apply complete!` line. `.log-ok` marks an `ok:` line and a non-zero `ok=` recap counter. `.log-changed` marks a `changed:` line and a non-zero `changed=` counter. `.log-quiet` marks `skipping:` and `included:`. `.log-error` marks an OpenTofu `Error:` line. A zero recap counter stays plain. A recap line with a failed or unreachable host keeps the `fail` style. A line the classifier marks as fail, stderr, system, or warn keeps its class, and ANSI colours win over the pattern. The spans keep the plain text, so search and the download still see the same bytes.

A job output with structured Ansible events uses `.output-view` with `.tabs` for the Structured and Raw log switch. The structured view opens with the compact host summary in `.st-recap`. `.st-counts` holds one `.btn.compact.st-count` per status, and `.st-count-value` carries the number. The detailed host list is a `.st-host-panel` `details` element with the shared `.filter-bar`, `.search`, and pager pattern. Its rows use the normal `.table-wrap` and `.table` markup, and `.st-count-pair` shows a non-zero counter. The plays tree sits below in `.st-tree`. Its native collapsible sections use `.st-play`, `.st-task`, and `.st-host`. `.st-badge` carries the status word next to its colour. `.st-pre` holds message, output, and diff text. `.st-more` opens the next page of hosts inside one task. The raw log, its search, and its wrap controls stay the same.

An OpenTofu job uses the same `.output-view` switch. Its structured view starts with `.tf-summary` and `.tf-counts`, with one `.tf-count` for add, change, and destroy. The resource list is normal `.table` markup inside `.tf-resources`, and `.tf-badge` carries the action or apply status. Long resource addresses use `.tf-address` and wrap. Diagnostics are `.tf-diagnostic` rows with a `.tf-badge` for the severity. `.tf-output` holds one name and value. `.tf-section` groups the list, diagnostics, and outputs.

```html
<div class="log-tools"><input class="search" type="search" aria-label="Search the log"></div>
<div class="log wrap"></div>
<pre class="vars">{}</pre>
```

## Page or overlay

A collection and a detail view stay pages. Create and edit forms open in an overlay, so the list keeps its place and the address can be shared. A long or tabbed form uses `openEditDialog`. A short form uses `openDialog`. A read-only detail that belongs to the current page can also be an overlay.

- Normal overlay: 40 rem (`openEditDialog` default, `openDialog` with `.dialog`).
- `openEditDialog` adds the `fields_marked_with_a_star_are_required` hint by default. Pass `hint: ""` only when the form has no required field.
- Wide overlay: 920 px (`wide: true`), for the schedule and template forms.
- Address: `#/credentials?new=1`, `#/credentials?edit=<id>`, and `#/templates?edit=<id>&tab=target`. `?new=` accepts a kind such as `#/team?new=member`. The helpers are `editQuery`, `editAddress`, `rememberEditHash`, and `clearEditHash`. A tab change replaces the address with `replaceState`. Opening and closing push or replace it as the helper does.
- Discard question: while the overlay is dirty, closing with `×`, Cancel, Escape, a backdrop click, a route change, or a team switch asks `discard_unsaved_changes` first. Do not add a second confirmation for the same action.
- Errors: `handle()` clears old banners and puts one `.banner.bad` with `role="alert"` at the top of the dialog body. It then marks the field with `.field-error`, sets `aria-invalid`, points `aria-describedby` at the message, and focuses the control. In a tabbed dialog the tab also gets `.has-error` and `aria-invalid`, and the dialog switches to that tab. A page whose tab panels hold form fields reveals and marks the tab of an invalid field when the form is submitted.
- Focus: `makeModal` remembers the opener, focuses the first form control, keeps Tab inside the dialog, closes on Escape, and returns focus to the opener.

Something stays a page when it needs its own address, a deep link to a record, a long log, or a full workspace. Jobs, runs, workflow canvases, and project, inventory, and environment details are pages.

## Wording

- Write sentence case. A button is a verb: `Save`, `Create`, `Cancel`, `Delete`, `Edit`, `Launch`, `Search`.
- Use the same term for the same thing everywhere: `Credentials`, `Execution environment`, `Template`, `Workflow`, `Inventory`, `Project`, `Schedule`, `Job`, `Run`.
- Use `Create` when the object does not exist yet. Use `Save` when it does.
- API errors are keys. The UI translates them with `t(key, vars)`. Do not put English prose in a key. Do not put a key in a line that the job view shows raw.
- Avoid jargon in visible copy. Explain Docker, inventory, and Ansible terms in help text when they are unavoidable.
- Dates and times are in the user's local zone. `when()` uses the browser locale and a short zone name. Schedules store and show local time.

## Accessibility

- Keep the global `:focus-visible` ring. A custom control must show the same ring, as `.chips` and `.switch` do.
- A forward route change moves focus to the page `h1` for screen readers and passes `focusVisible: false`. A heading-scoped `data-focus-silent` fallback covers browsers that ignore the option, so the heading keeps no visible ring. Do not suppress the ring for `[tabindex="-1"]` or `#main`, because the skip link still needs it.
- Every input has a label, either the wrapping `.field` label or `aria-label` for a search box.
- Dialogs use `role="dialog"`, `aria-modal="true"`, and `aria-labelledby`. Tabs support arrow keys, Home, and End. Escape closes a dialog and returns focus.
- Color is never the only signal. A status pill has text, a required field has `*`, and an error has text plus `aria-invalid`.
- Check contrast before you add a color pair. Use the existing token pairs instead of a new hex value. A pair must reach WCAG AA in both palettes.
- The theme switch is a labelled select. `system` is the default and follows `prefers-color-scheme`. An explicit `light` or `dark` choice wins over the system and survives a reload.

## Responsive behavior

- At 900 px, or on a coarse pointer without hover, the sidebar becomes an off-canvas panel with `.nav-toggle` and `.scrim`. `.main` padding drops to 16 px. The schedule layout stacks, and `.dialog-footer` becomes visible.
- Below 900 px, or on a coarse pointer without hover, the workflow editor is view-only on phones. It shows the `workflow_desktop_only` note, disables the name and description fields, and hides Save, Launch, the history row, the danger tab, and the node menus. The canvas still pans and zooms, and selecting a node or edge opens the existing read-only inspector. Rotating or resizing the phone keeps this mode. Editing a workflow is a desktop task.
- In landscape the workflow inspector sits beside the canvas instead of the bottom sheet, so Fit and Zoom stay clear. Portrait keeps the bottom-sheet inspector.
- At 640 px every list table, including `.schedule-table` and `.inventory-hosts-table`, becomes stacked card rows with a `data-label` from the header. Filter rows stack, and `.kv` puts its label above the value. The inventory host list keeps a compact `#host-sort` select because the sortable table header is hidden.
- At 600 px `.overlay` loses its padding and `.overlay-card` becomes full screen. The dialog body still scrolls, and the shared edit chrome keeps its tabs and action row. The job log starts wrapped, and the wrap checkbox can still turn it off. Dashboard days are buttons. Tapping one opens the jobs list for that day, and a failed segment adds `status=failed`. Focusing a day writes its split below the combined started-and-finished chart. A one-day range uses hourly buckets. On a coarse pointer a 14-day chart scrolls sideways inside its card and opens on the newest day.
- Tables scroll inside `.table-wrap`. Add a minimum width only to a table that needs it. On phones the schedule and host tables drop that minimum and use the card layout instead.
- On a coarse pointer, some controls are at least 44 px. These include buttons, compact buttons, nav links, switches, chip remove buttons, dialog tabs, dialog selects, and chip-entry fields. They also include language options, vault options, checkbox rows, and inspector or canvas controls. A checkbox may keep a smaller visible box while its row is the 44 px target. Every dashboard day is at least 44 px wide.
- Check every UI change at 1280 px and 390 px, in German and English.

## Pull request checklist

- [ ] The change uses the shared components and helpers instead of new markup.
- [ ] No component style is scoped to an id. Form controls use `.overlay-card.dialog` and `.field`, not a dialog id.
- [ ] New strings are keys in the per-feature catalogs under `web/i18n/`, and the catalogs still match.
- [ ] The page was checked at 1280 px and 390 px, in German and English.
- [ ] The page was checked in the light and the dark theme.
- [ ] The overlay or page follows the address, discard, error, and focus rules above.
- [ ] The pull request carries screenshots for a visible change.
- [ ] The guide and this checklist were read before the change.
