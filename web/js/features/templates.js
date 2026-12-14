import { api } from "../core/api.js";
import { confirmDialog, openDialog } from "../core/dialog.js";
import { addLink, emptyState, esc, h, selectOptions, table } from "../core/dom.js";
import { t } from "../core/i18n.js";
import { registerRedirect, registerRoute } from "../core/router.js";
import { rememberAssistantContextName } from "./assistant.js";
import { can, go, handle, markSaved, needTeam, route, shell } from "../core/app.js";
import { teamId } from "../core/state.js";
import { bindChips, flushChips } from "../core/chips.js";
import { notificationFields, notificationPayload } from "../core/notifications.js";
import { CREDENTIAL_KINDS, credentialKindLabel } from "../core/credentials.js";
import { clearEditHash, editQuery, openEditDialog, rememberEditHash } from "../core/edit.js";
import { environmentToolLabel, scopeLabel, verbosityLabel } from "../core/format.js";
import { descriptionField, jsonObject, showFieldError } from "../core/forms.js";
import {
  ansibleFields,
  bindLegacyCredentials,
  bindVaultPicker,
  credentialFields,
  extraVarsField,
  inventoryField,
  readCredentialIds,
  refreshCredentialHint,
  selectedCredentialIds,
  tofuFields,
  TOOL_CREDENTIAL_KINDS,
  toolCredentialKinds,
} from "../core/template-fields.js";
import { bindScheduleActions, openScheduleForm, scheduleTable } from "./schedules.js";

const NO_ENVIRONMENT = "__no_environment__";

export const PROMPT_FIELDS = [
  "inventory",
  "credentials",
  "extra_vars",
  "limit",
  "tags",
  "skip_tags",
  "job_type",
  "verbosity",
  "action",
];

const TOOL_PROMPT_FIELDS = {
  ansible: ["inventory", "credentials", "extra_vars", "limit", "tags", "skip_tags", "job_type", "verbosity"],
  opentofu: ["credentials", "extra_vars", "action"],
  shell: ["credentials", "extra_vars"],
};

const PROMPT_FIELD_LABELS = {
  inventory: "inventory",
  credentials: "credentials",
  extra_vars: "extra_variables",
  limit: "limit",
  tags: "tags",
  skip_tags: "skip_tags",
  job_type: "type",
  verbosity: "verbosity",
  action: "action",
};

const SECRET_VAR_MARKERS = ["password", "passwd", "secret", "token", "api_key", "apikey", "private_key", "passphrase", "authorization"];

function secretVarName(key) {
  const name = key.toLowerCase();
  if (name.endsWith("_id") || name.endsWith("_ids") || name.endsWith("_name")) return false;
  if (name === "pass" || name.endsWith("_pass") || (name.startsWith("ansible_") && name.includes("pass"))) return true;
  return SECRET_VAR_MARKERS.some((marker) => name.includes(marker));
}

export function secretExtraVarKeys(value) {
  const found = new Set();
  const walk = (node) => {
    if (Array.isArray(node)) {
      node.forEach(walk);
      return;
    }
    if (!node || typeof node !== "object") return;
    Object.entries(node).forEach(([key, item]) => {
      if (secretVarName(key)) found.add(key);
      walk(item);
    });
  };
  walk(value);
  return [...found].sort((left, right) => left.localeCompare(right));
}

export function promptFieldsForTool(tool) {
  return [...(TOOL_PROMPT_FIELDS[tool] || [])];
}

export function normalizePromptFields(tool, fields) {
  const allowed = new Set(promptFieldsForTool(tool));
  const chosen = new Set(fields || []);
  return PROMPT_FIELDS.filter((field) => allowed.has(field) && chosen.has(field));
}

export function selectedPromptFields(form) {
  return [...form.querySelectorAll('input[name="prompt_field"]:checked')].map((input) => input.value);
}

export function promptFieldsPayload(tool, fields) {
  const selected = normalizePromptFields(tool, fields);
  const every = promptFieldsForTool(tool);
  const all = every.length > 0 && selected.length === every.length;
  return {
    prompt_on_launch: all,
    prompt_fields: all ? [] : selected,
  };
}

export function promptFieldsControl(tool, selected, options = {}) {
  const chosen = new Set(selected || []);
  const disabled = options.disabled || options.readOnly ? " disabled" : "";
  return `<div class="check-grid" id="prompt-fields">${promptFieldsForTool(tool).map((field) =>
    `<label class="check-row"><input type="checkbox" name="prompt_field" value="${esc(field)}"${chosen.has(field) ? " checked" : ""}${disabled}><span>${h(PROMPT_FIELD_LABELS[field])}</span></label>`
  ).join("")}</div>`;
}

export function templateSpec(form) {
  if (form.tool.value === "ansible") {
    const spec = { job_type: form.job_type.value === "check" ? "check" : "run" };
    const tags = form.tags.value.trim();
    const skip = form.skip_tags.value.trim();
    const limit = form.limit.value.trim();
    const forks = form.forks.value.trim();
    if (tags) spec.tags = tags;
    if (skip) spec.skip_tags = skip;
    if (limit) spec.limit = limit;
    if (form.diff.checked) spec.diff = true;
    const verbosity = Number(form.verbosity.value);
    if (verbosity) spec.verbosity = verbosity;
    if (forks) {
      const parsed = Number(forks);
      if (!Number.isInteger(parsed)) throw new Error("forks_is_a_whole_number");
      spec.forks = parsed;
    }
    return spec;
  }
  if (form.tool.value === "opentofu") {
    return { action: form.action.value === "apply" ? "apply" : "plan" };
  }
  const script = form.script.value;
  return script.trim() ? { script } : {};
}

export function filterTemplates(items, tool, query, group = "all") {
  const needle = String(query || "").trim().toLowerCase();
  return items.filter((item) => {
    const groupId = item.group_id || "";
    if (tool !== "all" && item.tool !== tool) return false;
    if (group === "ungrouped" && groupId) return false;
    if (group !== "all" && group !== "ungrouped" && groupId !== group) return false;
    if (!needle) return true;
    const spec = item.spec || {};
    return [item.name, item.description, item.tool, item.entrypoint, spec.tags, spec.skip_tags, spec.limit]
      .join(" ")
      .toLowerCase()
      .includes(needle);
  });
}

export function groupTemplates(items, groups) {
  const ordered = [...(groups || [])].sort((left, right) =>
    (left.position - right.position) || String(left.name).localeCompare(String(right.name))
  );
  const sections = ordered.map((group) => ({
    id: group.id,
    name: group.name,
    ungrouped: false,
    templates: items.filter((item) => item.group_id === group.id),
  }));
  const ungrouped = items.filter((item) => !item.group_id);
  if (ungrouped.length) {
    sections.push({ id: "__ungrouped__", name: "", ungrouped: true, templates: ungrouped });
  }
  return sections;
}

export function groupFilterVisible(groups) {
  return Boolean(groups && groups.length);
}

export function templateSections(items, groups, group = "all", filtered = false) {
  if (!groupFilterVisible(groups)) return [];
  const chosen = group === "all" ? groups : groups.filter((row) => row.id === group);
  const sections = groupTemplates(items, chosen);
  return filtered ? sections.filter((section) => section.templates.length > 0) : sections;
}

export function sectionCollapsed(section, collapsed, group = "all") {
  return group === "all" && collapsed.has(section.id);
}

const COLLAPSED_PREFIX = "koreograf.template-groups.collapsed.";

export function collapsedGroups(team) {
  try {
    const stored = JSON.parse(localStorage.getItem(`${COLLAPSED_PREFIX}${team}`) || "[]");
    return new Set(Array.isArray(stored) ? stored : []);
  } catch {
    return new Set();
  }
}

export function rememberCollapsed(team, collapsed) {
  localStorage.setItem(`${COLLAPSED_PREFIX}${team}`, JSON.stringify([...collapsed]));
}

export function templateEntrypointError(tool, entrypoint) {
  const entry = String(entrypoint || "").trim();
  if (tool === "ansible" && !entry) return "ansible_needs_a_playbook_as_the_entry";
  if (tool === "opentofu" && !entry) return "opentofu_needs_a_module_directory";
  return "";
}

export function templateOptionLine(item) {
  const spec = item.spec || {};
  if (item.tool === "ansible") {
    const bits = [spec.job_type === "check" ? t("check") : t("run_2")];
    if (spec.verbosity) bits.push(t(verbosityLabel(spec.verbosity)));
    if (spec.tags) bits.push(`${t("tags")} ${spec.tags}`);
    if (spec.skip_tags) bits.push(`${t("skip")} ${spec.skip_tags}`);
    if (spec.limit) bits.push(`${t("limit")} ${spec.limit}`);
    if (spec.diff) bits.push(t("diff"));
    return bits.join(" · ");
  }
  if (item.tool === "opentofu") return spec.action === "apply" ? "apply" : "plan";
  return item.entrypoint || t("script");
}

export async function openLaunchPrompt(item, launchWithOptions = false, preset = {}, target = {}) {
  const previous = document.querySelector("#launch-prompt");
  if (previous) previous.remove();
  const promptFields = normalizePromptFields(item.tool, item.prompt_fields || []);
  const promptAll = launchWithOptions || (!promptFields.length && Boolean(item.prompt_on_launch));
  const wanted = new Set(promptAll
    ? promptFieldsForTool(item.tool)
    : promptFields);
  const shows = (field) => wanted.has(field);
  const spec = {
    ...(item.spec || {}),
    ...(preset.limit !== undefined && shows("limit") ? { limit: preset.limit } : {}),
  };
  const ansible = item.tool === "ansible";
  const tofu = item.tool === "opentofu";
  const [inventories, credentials] = await Promise.all([
    ansible ? api("GET", "/api/v1/inventories") : Promise.resolve([]),
    shows("credentials") ? api("GET", "/api/v1/credentials") : Promise.resolve([]),
  ]);
  const inventoryId = preset.inventoryId || item.inventory_id;
  const inventoryName = (inventories.find((row) => row.id === inventoryId) || {}).name;
  const selectedIds = selectedCredentialIds(item);
  const offeredKinds = toolCredentialKinds(item.tool);
  const presentKinds = new Set(credentials.map((row) => row.kind));
  const credentialKinds = CREDENTIAL_KINDS
    .map(([kind]) => kind)
    .filter((kind) => kind !== "vault" && offeredKinds.has(kind) && presentKinds.has(kind));
  const commonCredentialKinds = credentialKinds.slice(0, 2);
  const extraCredentialKinds = credentialKinds.slice(2);
  const hiddenCredentialKinds = [...presentKinds].filter((kind) => kind !== "vault" && !offeredKinds.has(kind));
  const credentialCount = shows("credentials")
    ? commonCredentialKinds.length + (offeredKinds.has("vault") && presentKinds.has("vault") ? 1 : 0)
    : 0;
  const primaryCredentials = shows("credentials")
    ? credentialFields(credentials, selectedIds, item.tool, { kinds: [...commonCredentialKinds, ...hiddenCredentialKinds] })
    : "";
  const extraCredentials = shows("credentials") && extraCredentialKinds.length
    ? credentialFields(credentials, selectedIds, item.tool, { kinds: extraCredentialKinds, vault: false, messages: false, legacy: false })
    : "";
  const groups = [];
  const addGroup = (html, count) => {
    if (html) groups.push({ html, count });
  };
  if (ansible && shows("inventory")) addGroup(inventoryField(inventories, inventoryId), 1);
  if (shows("credentials")) addGroup(primaryCredentials, credentialCount);
  if (tofu && shows("action")) addGroup(tofuFields(spec), 1);
  if (ansible && shows("limit")) addGroup(ansibleFields(spec, { extras: false, only: ["limit"] }), 1);
  const tagFields = ["tags", "skip_tags"].filter(shows);
  if (ansible && tagFields.length) addGroup(ansibleFields(spec, { extras: false, only: tagFields }), tagFields.length);
  const runFields = ["job_type", "verbosity"].filter(shows);
  if (ansible && runFields.length) addGroup(ansibleFields(spec, { extras: false, only: runFields }), runFields.length);
  if (shows("extra_vars")) addGroup(extraVarsField(item.extra_vars), 1);
  if (extraCredentials) addGroup(extraCredentials, extraCredentialKinds.length);
  const totalControls = groups.reduce((sum, group) => sum + group.count, 0);
  let visible = groups;
  let advanced = [];
  if (totalControls > 4) {
    let used = 0;
    visible = [];
    for (const group of groups) {
      if (!advanced.length && used + group.count <= 4) {
        visible.push(group);
        used += group.count;
      } else {
        advanced.push(group);
      }
    }
  }
  const inventoryLine = ansible && !shows("inventory")
    ? `<p class="small muted" id="launch-inventory">${h("launch_inventory", { name: inventoryName || t("launch_no_inventory") })}</p>`
    : "";
  const dialogBody = `
      <p class="small muted">${h(target.help || (launchWithOptions ? "launch_with_options_help" : "the_launch_dialog_starts_from_the_template"))}</p>
      ${inventoryLine}
      ${visible.map((group) => group.html).join("")}
      ${advanced.length ? `<details class="advanced-fieldset" id="launch-advanced"><summary>${h("advanced")}</summary><div class="form">${advanced.map((group) => group.html).join("")}</div></details>` : ""}`;
  let submitting = false;
  const dialog = openDialog({
    id: "launch-prompt",
    formId: "launch-prompt-form",
    title: t(target.title === "relaunch_with_changes" ? "relaunch_named" : "launch_named", { name: item.name }),
    body: dialogBody,
    submit: t(target.submit || "launch"),
    onSubmit: async ({ form, close }) => {
      if (submitting || !flushChips(form)) return;
      submitting = true;
      const templateAction = (item.spec || {}).action === "apply" ? "apply" : "plan";
      const action = tofu ? (shows("action") ? (form.action.value === "apply" ? "apply" : "plan") : templateAction) : "";
      if (action === "apply") {
        const confirmed = await new Promise((resolve) => {
          let settled = false;
          const finish = (value) => {
            if (settled) return;
            settled = true;
            resolve(value);
          };
          openDialog({
            id: "tofu-apply-confirm",
            title: t("opentofu_apply_confirmation_title"),
            body: `<p>${h("opentofu_apply_confirmation_body", { name: item.name })}</p>`,
            submit: t("apply"),
            onSubmit: ({ close: closeConfirm }) => {
              finish(true);
              closeConfirm();
            },
            onClose: () => finish(false),
          });
        });
        if (!confirmed) {
          submitting = false;
          return;
        }
      }
      const submitButton = form.querySelector('button[type="submit"]');
      if (submitButton) {
        submitButton.disabled = true;
        submitButton.setAttribute("aria-busy", "true");
      }
      try {
        const body = { extra_vars: {} };
        if (shows("extra_vars")) body.extra_vars = jsonObject(form.extra_vars.value, "extra_variables");
        if (shows("credentials")) body.credential_ids = readCredentialIds(form, item.tool);
        if (launchWithOptions) body.launch_with_options = true;
        if (ansible) {
          if (shows("inventory")) body.inventory_id = form.inventory_id.value;
          const specBody = {};
          if (shows("job_type")) specBody.job_type = form.job_type.value === "check" ? "check" : "run";
          if (shows("tags")) specBody.tags = form.tags.value.trim();
          if (shows("skip_tags")) specBody.skip_tags = form.skip_tags.value.trim();
          if (shows("limit")) specBody.limit = form.limit.value.trim();
          if (shows("verbosity")) {
            const level = Number(form.verbosity.value);
            specBody.verbosity = Number.isInteger(level) ? level : 0;
          }
          if (Object.keys(specBody).length) body.spec = specBody;
        }
        if (tofu && shows("action")) body.spec = { action };
        const url = target.url || `/api/v1/templates/${encodeURIComponent(item.id)}/launch`;
        const job = await api("POST", url, body);
        close();
        go(`#/jobs/${job.id}`);
      } catch (error) {
        submitting = false;
        if (submitButton) {
          submitButton.disabled = false;
          submitButton.removeAttribute("aria-busy");
        }
        throw error;
      }
    },
  });
  const form = dialog.form;
  bindChips(form);
  bindVaultPicker(form, credentials, selectedCredentialIds(item));
  bindLegacyCredentials(form, credentials, selectedCredentialIds(item), item.tool);
}

async function pageTemplates() {
  if (!needTeam()) return;
  const [items, groups] = await Promise.all([
    api("GET", "/api/v1/templates"),
    api("GET", "/api/v1/template-groups"),
  ]);
  shell(t("templates"), `
    <section class="card">
      <div class="spread">
        <input class="search" id="template-search" placeholder="${h("search_templates")}" autocomplete="off">
        <div class="row">
          <div class="choice-row" id="template-filters">
            <button class="btn pill primary" type="button" data-tool="all">${h("all")}</button>
            <button class="btn pill" type="button" data-tool="ansible">Ansible</button>
            <button class="btn pill" type="button" data-tool="opentofu">OpenTofu</button>
            <button class="btn pill" type="button" data-tool="shell">Shell</button>
          </div>
          ${groupFilterVisible(groups) ? `<label class="field template-group-filter"><span>${h("group_filter")}</span>
            <select class="fit" id="template-group-filter">
              <option value="all">${h("all_template_groups")}</option>
              ${groups.map((group) => `<option value="${esc(group.id)}">${esc(group.name)}</option>`).join("")}
              <option value="ungrouped">${h("ungrouped")}</option>
            </select>
          </label>` : ""}
        </div>
      </div>
      <div id="template-table"></div>
    </section>`,
    can("operator")
      ? `<button class="btn" type="button" id="manage-template-groups">${h("template_groups")}</button>${addLink("#/templates?new=1", "template_2")}`
      : "");
  let tool = "all";
  let query = "";
  let group = "all";
  const collapsed = collapsedGroups(teamId);
  const rowsFor = (shown) => shown.map((item) => {
    const entry = item.entrypoint || "—";
    const launchOptions = (item.tool === "ansible" || item.tool === "opentofu") && !item.prompt_on_launch && !(item.prompt_fields || []).length;
    return `
      <tr>
        <td><a href="#/templates?edit=${esc(item.id)}">${esc(item.name)}</a><div class="small muted">${esc(item.description)}</div></td>
        <td class="tool narrow-hide">${esc(item.tool)}</td>
        <td class="mono entry narrow-hide"><span class="entry-path" title="${esc(entry)}">${esc(entry)}</span></td>
        <td class="small narrow-hide">${esc(templateOptionLine(item))}</td>
        <td>${can("operator") ? `<div class="row template-actions"><button class="btn primary" type="button" data-launch="${esc(item.id)}">${h("launch")}</button>${launchOptions ? `<details class="row-menu"><summary class="btn ghost" role="button" aria-haspopup="menu" aria-expanded="false" aria-label="${h("launch_options")}" title="${h("launch_options")}">⋯</summary><div class="row-menu-items"><button class="btn ghost" type="button" data-launch-options="${esc(item.id)}">${h("launch_with_options")}</button></div></details>` : ""}</div>` : ""}</td>
      </tr>`;
  });
  const headers = [t("name"), t("tool"), t("entry"), t("run_2"), ""];
  const sectionHtml = (section, forcedOpen = false) => {
    const isCollapsed = sectionCollapsed(section, collapsed, group) && !forcedOpen;
    const label = section.ungrouped ? t("ungrouped") : section.name;
    const count = section.templates.length;
    const body = count
      ? table(headers, rowsFor(section.templates))
      : `<p class="small muted template-group-empty">${h("nothing_here")}</p>`;
    return `<section class="template-group" data-template-group="${esc(section.id)}">
      <div class="template-group-head">
        <button class="btn ghost template-group-toggle" type="button" data-group-toggle="${esc(section.id)}" aria-expanded="${isCollapsed ? "false" : "true"}" aria-controls="template-group-${esc(section.id)}">
          <span class="template-group-chevron" aria-hidden="true">▾</span>
          <span class="template-group-name">${esc(label)}</span>
          <span class="small muted template-group-count">${count}</span>
        </button>
      </div>
      <div class="template-group-body" id="template-group-${esc(section.id)}"${isCollapsed ? " hidden" : ""}>
        ${body}
      </div>
    </section>`;
  };
  const bindLaunch = (shown) => {
    document.querySelectorAll(".row-menu").forEach((menu) => {
      const summary = menu.querySelector("summary");
      if (!summary) return;
      menu.addEventListener("toggle", () => {
        summary.setAttribute("aria-expanded", String(menu.open));
      });
    });
    document.querySelectorAll("[data-launch]").forEach((button) => {
      button.addEventListener("click", async () => {
        const item = shown.find((row) => row.id === button.dataset.launch);
        if (!item) return;
        try {
          await openLaunchPrompt(item);
        } catch (error) {
          handle(error);
        }
      });
    });
    document.querySelectorAll("[data-launch-options]").forEach((button) => {
      button.addEventListener("click", async () => {
        const item = shown.find((row) => row.id === button.dataset.launchOptions);
        if (!item) return;
        const menu = button.closest("details");
        if (menu) menu.open = false;
        try {
          await openLaunchPrompt(item, true);
        } catch (error) {
          handle(error);
        }
      });
    });
  };
  const draw = () => {
    const shown = filterTemplates(items, tool, query, group);
    const host = document.querySelector("#template-table");
    if (!items.length) {
      host.innerHTML = emptyState("empty_templates", can("operator") ? "#/templates?new=1" : "", "new_template");
      return;
    }
    if (!shown.length) {
      host.innerHTML = `<p class="small muted">${h("nothing_here")}</p>`;
      return;
    }
    if (!groupFilterVisible(groups)) {
      host.innerHTML = table(headers, rowsFor(shown));
      bindLaunch(shown);
      return;
    }
    const filtered = tool !== "all" || Boolean(query.trim());
    const sections = templateSections(shown, groups, group, filtered);
    if (!sections.length) {
      host.innerHTML = `<p class="small muted">${h("nothing_here")}</p>`;
      return;
    }
    const forcedOpen = group !== "all";
    host.innerHTML = sections.map((section) => sectionHtml(section, forcedOpen)).join("");
    if (!forcedOpen) {
      host.querySelectorAll("[data-group-toggle]").forEach((button) => {
        button.addEventListener("click", () => {
          const id = button.dataset.groupToggle;
          const body = document.getElementById(`template-group-${id}`);
          const open = button.getAttribute("aria-expanded") === "true";
          button.setAttribute("aria-expanded", open ? "false" : "true");
          if (body) body.hidden = open;
          if (open) collapsed.add(id);
          else collapsed.delete(id);
          rememberCollapsed(teamId, collapsed);
        });
      });
    }
    bindLaunch(shown);
  };
  document.querySelector("#template-search").addEventListener("input", (event) => {
    query = event.target.value;
    draw();
  });
  document.querySelectorAll("#template-filters button").forEach((button) => {
    button.addEventListener("click", () => {
      tool = button.dataset.tool;
      document.querySelectorAll("#template-filters button").forEach((item) => {
        item.classList.toggle("primary", item === button);
      });
      draw();
    });
  });
  const groupFilter = document.querySelector("#template-group-filter");
  if (groupFilter) {
    groupFilter.addEventListener("change", (event) => {
      group = event.target.value;
      draw();
    });
  }
  const manage = document.querySelector("#manage-template-groups");
  if (manage) {
    manage.addEventListener("click", () => openTemplateGroupsDialog(groups, items));
  }
  draw();
  const request = editQuery();
  if (request.create !== null) {
    if (can("operator")) await openTemplateDialog(null, request.tab);
    return;
  }
  if (!request.edit) return;
  const item = items.find((row) => row.id === request.edit);
  if (!item) {
    clearEditHash();
    return;
  }
  rememberAssistantContextName("template", String(item.id), item.name);
  await openTemplateDialog(item, request.tab);
}

export function templateGroupPayload(rows) {
  const groups = rows.map((row) => {
    const name = row.name.trim();
    if (!name) throw new Error("name_is_missing_or_too_long");
    return row.id ? { id: row.id, name } : { name };
  });
  return { groups };
}

export function templateGroupDeleteMessage(name, count) {
  const key = count === 1 ? "delete_this_template_group_one" : "delete_this_template_group_many";
  return t(key, { name, count });
}

export function blankTemplateGroupIndex(rows) {
  return rows.findIndex((row) => !row.name.trim());
}

export function duplicateTemplateGroupIndex(rows) {
  const seen = new Set();
  for (let index = 0; index < rows.length; index += 1) {
    const name = rows[index].name.trim();
    if (!name) continue;
    if (seen.has(name)) return index;
    seen.add(name);
  }
  return -1;
}

export async function submitTemplateGroups(rows, send, reload) {
  try {
    await send("PUT", "/api/v1/template-groups", templateGroupPayload(rows));
  } catch (error) {
    await reload().catch(() => null);
    throw error;
  }
}

async function openTemplateGroupsDialog(groups, items = []) {
  let rows = groups.map((group) => ({ id: group.id, name: group.name }));
  const counts = new Map();
  for (const item of items) {
    if (item.group_id) counts.set(item.group_id, (counts.get(item.group_id) || 0) + 1);
  }
  const dialog = openDialog({
    id: "template-groups-dialog",
    title: t("template_groups"),
    body: `
      <p class="small muted">${h("groups_hint")}</p>
      <div id="template-group-rows"></div>
      <p class="small muted" id="template-group-status" role="status" aria-live="polite"></p>
      <div class="form-section">
        <h2>${h("new_group")}</h2>
        <div class="group-add">
          <input name="new_group_name" aria-label="${h("group_name")}" placeholder="${h("group_name")}">
          <button class="btn" type="button" id="add-template-group">${h("add_group")}</button>
        </div>
      </div>`,
    submit: t("save_groups"),
    onSubmit: async ({ close }) => {
      const blank = blankTemplateGroupIndex(rows);
      if (blank >= 0) {
        const input = host.querySelector(`[data-group-row="${blank}"] input[name="group_name"]`);
        showFieldError(input, t("name_is_missing_or_too_long"));
        if (input) input.focus();
        return;
      }
      const duplicate = duplicateTemplateGroupIndex(rows);
      if (duplicate >= 0) {
        const input = host.querySelector(`[data-group-row="${duplicate}"] input[name="group_name"]`);
        showFieldError(input, t("that_name_is_already_used_in_this_team"));
        if (input) input.focus();
        return;
      }
      await submitTemplateGroups(rows, api, async () => {
        const fresh = await api("GET", "/api/v1/template-groups");
        rows = fresh.map((group) => ({ id: group.id, name: group.name }));
        drawRows();
      });
      close();
      await route();
    },
  });
  const host = dialog.form.querySelector("#template-group-rows");
  const status = dialog.form.querySelector("#template-group-status");
  const focusMovedRow = (index, action) => {
    const row = host.querySelector(`[data-group-row="${index}"]`);
    if (!row) return;
    const same = row.querySelector(`[data-group-${action}]`);
    const opposite = row.querySelector(`[data-group-${action === "up" ? "down" : "up"}]`);
    const control = (same && !same.disabled && same)
      || (opposite && !opposite.disabled && opposite)
      || row.querySelector('input[name="group_name"]');
    if (control) control.focus();
  };
  const announceMove = (name, position) => {
    status.textContent = t("group_moved", { name, position });
  };
  const drawRows = (focus = null) => {
    host.innerHTML = rows.length
      ? rows.map((row, index) => `
        <div class="group-row" data-group-row="${index}">
          <label class="field"><input name="group_name" aria-label="${h("group_name_position", { position: index + 1 })}" value="${esc(row.name)}" required></label>
          <button class="btn compact" type="button" data-group-up="${index}" aria-label="${h("move_group_up")}"${index === 0 ? " disabled" : ""}>↑</button>
          <button class="btn compact" type="button" data-group-down="${index}" aria-label="${h("move_group_down")}"${index === rows.length - 1 ? " disabled" : ""}>↓</button>
          <button class="btn compact danger" type="button" data-group-delete="${index}" aria-label="${h("delete_group_name", { name: row.name })}">×</button>
        </div>`).join("")
      : `<p class="small muted">${h("no_template_groups")}</p>`;
    host.querySelectorAll("[data-group-up]").forEach((button) => {
      button.addEventListener("click", () => {
        const index = Number(button.dataset.groupUp);
        if (index < 1) return;
        const target = index - 1;
        [rows[target], rows[index]] = [rows[index], rows[target]];
        announceMove(rows[target].name, target + 1);
        drawRows({ index: target, action: "up" });
      });
    });
    host.querySelectorAll("[data-group-down]").forEach((button) => {
      button.addEventListener("click", () => {
        const index = Number(button.dataset.groupDown);
        if (index >= rows.length - 1) return;
        const target = index + 1;
        [rows[target], rows[index]] = [rows[index], rows[target]];
        announceMove(rows[target].name, target + 1);
        drawRows({ index: target, action: "down" });
      });
    });
    host.querySelectorAll("[data-group-delete]").forEach((button) => {
      button.addEventListener("click", async () => {
        const index = Number(button.dataset.groupDelete);
        const row = rows[index];
        const count = row.id ? counts.get(row.id) || 0 : 0;
        if (!(await confirmDialog({ title: t("delete"), body: templateGroupDeleteMessage(row.name, count), confirmLabel: t("delete"), danger: true }))) return;
        rows.splice(index, 1);
        drawRows();
      });
    });
    host.querySelectorAll('input[name="group_name"]').forEach((input) => {
      input.addEventListener("input", () => {
        const index = Number(input.closest("[data-group-row]").dataset.groupRow);
        rows[index].name = input.value;
      });
    });
    if (focus) focusMovedRow(focus.index, focus.action);
  };
  drawRows();
  const add = dialog.form.querySelector("#add-template-group");
  const newName = dialog.form.querySelector('input[name="new_group_name"]');
  const addRow = () => {
    const name = newName.value.trim();
    if (!name) {
      newName.focus();
      return;
    }
    rows.push({ id: null, name });
    newName.value = "";
    drawRows();
  };
  add.addEventListener("click", addRow);
  newName.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      addRow();
    }
  });
}

export function environmentRuntimeWarning(mode, runtime, environmentId) {
  if (!environmentId || runtime) return "";
  const selected = mode || "auto";
  if (selected === "auto") return "this_execution_environment_is_ignored_until_docker_or";
  if (selected === "docker") return "an_execution_environment_is_set_but_neither_docker";
  return "";
}

export function playbookChoice(books, entrypoint) {
  if (books.includes(entrypoint)) return entrypoint;
  if (!entrypoint && books.length) return books[0];
  return "";
}

export function environmentsFor(environments, tool) {
  const matching = environments.filter((row) => row.tool === tool);
  const legacy = environments.filter((row) => !row.tool || row.tool === "any");
  return [...matching, ...legacy];
}

export async function openTemplateDialog(existing, initialTab = "") {
  if (!needTeam()) return;
  const [projects, inventories, credentials, environments, runner, groups, mail] = await Promise.all([
    api("GET", "/api/v1/projects"),
    api("GET", "/api/v1/inventories"),
    api("GET", "/api/v1/credentials"),
    api("GET", "/api/v1/environments"),
    api("GET", "/api/v1/runner"),
    api("GET", "/api/v1/template-groups"),
    api("GET", "/api/v1/mail/status").catch(() => ({ configured: false })),
  ]);
  const mailConfigured = Boolean(mail && mail.configured);
  const editing = Boolean(existing);
  const readOnly = !can("operator");
  const spec = (existing && existing.spec) || {};
  const item = existing || {
    name: "", description: "", tool: "ansible", project_id: "", inventory_id: "",
    credential_id: "", credential_ids: [], environment_id: "", entrypoint: "", extra_vars: {}, spec: {},
    prompt_fields: [], group_id: null, fact_cache: false, notify_recipients: [], notify_events: "failed",
  };
  const environmentsForTool = (tool) => environmentsFor(environments, tool);
  const environmentDefault = (tool) => runner[`default_environment_${tool}`] || "";
  const noEnvironmentAvailable = (tool) => !runner.container_image
    && (runner.runner_mode || "auto") !== "docker"
    && Boolean(runner.local_tools && runner.local_tools[tool]);
  const environmentOptions = (tool, selected) => {
    const defaultId = environmentDefault(tool);
    const defaultName = environments.find((row) => row.id === defaultId)?.name;
    const label = defaultName ? t("default_environment_named", { name: defaultName }) : t("default_environment_none");
    const noEnvironment = noEnvironmentAvailable(tool);
    const chosen = noEnvironment ? selected : selected === NO_ENVIRONMENT ? "" : selected;
    const noEnvironmentOption = noEnvironment
      ? `<option value="${NO_ENVIRONMENT}"${chosen === NO_ENVIRONMENT ? " selected" : ""}>${h("no_environment_run_on_the_controller")}</option>`
      : "";
    const control = `<option value="">${esc(label)}</option>${noEnvironmentOption}`;
    const rows = environmentsForTool(tool).map((row) =>
      `<option value="${esc(row.id)}"${row.id === chosen ? " selected" : ""}>${esc(`${row.name} (${scopeLabel(row)}, ${environmentToolLabel(row.tool)})`)}</option>`
    ).join("");
    return control + rows;
  };
  const storedPromptFields = normalizePromptFields(item.tool, item.prompt_fields || []);
  const promptFieldSelected = storedPromptFields.length || !item.prompt_on_launch
    ? storedPromptFields
    : promptFieldsForTool(item.tool);
  const groupChoices = [`<option value="">${h("ungrouped")}</option>`]
    .concat(groups.map((group) => `<option value="${esc(group.id)}"${item.group_id === group.id ? " selected" : ""}>${esc(group.name)}</option>`))
    .join("");
  const general = `
    <div class="field-row">
      <label class="field"><span>${h("tool")}</span>
        <select class="fit" name="tool">
          <option value="ansible"${item.tool === "ansible" ? " selected" : ""}>Ansible</option>
          <option value="opentofu"${item.tool === "opentofu" ? " selected" : ""}>OpenTofu</option>
          <option value="shell"${item.tool === "shell" ? " selected" : ""}>Shell</option>
        </select>
      </label>
    </div>
    <label class="field required"><span>${h("name")}</span><input name="name" required value="${esc(item.name)}"></label>
    ${descriptionField(item.description)}
    <div class="form-section">
      <h2>${h("template_groups")}</h2>
      <p class="small muted">${h("template_groups_hint")}</p>
      <label class="field"><span>${h("template_group")}</span><select class="group-select" name="group_id"${readOnly ? " disabled" : ""}>${groupChoices}</select></label>
    </div>
    <div class="form-section">
      <h2>${h("prompt_fields")}</h2>
      <label class="field check"><span>${h("prompt_on_launch")}</span><input name="prompt_on_launch" type="checkbox"${item.prompt_on_launch ? " checked" : ""}${readOnly ? " disabled" : ""}></label>
      <p class="small muted">${h("the_launch_dialog_starts_from_the_template")}</p>
      <p class="small muted">${h("prompt_fields_hint")}</p>
      ${promptFieldsControl(item.tool, promptFieldSelected, { readOnly })}
    </div>
    ${notificationFields(item, mailConfigured, { readOnly })}`;
  const target = `
    <div class="field-grid">
      <label class="field"><span>${h("project")}</span><select name="project_id">${selectOptions(projects, item.project_id, true, (row) => row.name)}</select></label>
      <div id="update-on-launch" hidden>
        <label class="field check"><span>${h("update_the_project_on_launch")}</span><input name="update_on_launch" type="checkbox"${item.update_on_launch === false ? "" : " checked"}></label>
        <p class="small muted">${h("off_uses_the_checkout_from_the_last_sync")}</p>
      </div>
      ${inventoryField(inventories, item.inventory_id, { labelId: "inventory-field", hidden: item.tool !== "ansible" })}
      <label class="field"><span>${h("execution_environment")}</span><select name="environment_id">${environmentOptions(item.tool, item.no_environment ? NO_ENVIRONMENT : item.environment_id)}</select></label>
    </div>
    <p class="banner warn" id="environment-runtime-warning" hidden></p>
    ${credentialFields(credentials, selectedCredentialIds(item), item.tool, { readOnly })}
    <label class="field" id="playbook-field" hidden><span>${h("playbook_from_the_project")}</span><select name="playbook"><option value="">${h("other_path")}</option></select></label>
    <p class="small muted" id="entrypoint-note"></p>
    <label class="field" id="entrypoint-field"><span id="entrypoint-label">${h("entry_path")}</span><input name="entrypoint" value="${esc(item.entrypoint)}" placeholder="${h("for_example_site_yml")}"><span class="field-error" id="entrypoint-error" aria-live="polite"></span></label>
    <p class="small muted">${h("without_an_execution_environment_the_template_runs_on")}</p>`;
  const options = `
    <div class="form-section" id="ansible-options"${item.tool === "ansible" ? "" : " hidden"}>
      <h2>Ansible</h2>
      ${ansibleFields(spec)}
      <label class="field check"><span>${h("ansible_fact_cache")}</span><input name="fact_cache" type="checkbox"${item.fact_cache ? " checked" : ""}${readOnly ? " disabled" : ""}></label>
      <p class="small muted">${h("ansible_fact_cache_hint")}</p>
      <p class="small muted">${h("check_starts_ansible_playbook_with_check_tags_skipped")}</p>
    </div>
    <div class="form-section" id="tofu-options"${item.tool === "opentofu" ? "" : " hidden"}>
      <h2>OpenTofu</h2>
      ${tofuFields(spec)}
    </div>
    <div class="form-section" id="shell-options"${item.tool === "shell" ? "" : " hidden"}>
      <h2>Shell</h2>
      <label class="field"><span>${h("script_when_no_entry_path_is_set")}</span><textarea name="script">${esc(spec.script || "")}</textarea></label>
    </div>`;
  const variables = extraVarsField(item.extra_vars);
  const templateSchedules = `
    <p class="small muted">${h("template_schedules_hint")}</p>
    <p class="small muted" id="template-schedules-status" role="status">${h("loading")}</p>
    <div class="table-wrap schedule-table" id="template-schedules"></div>
    ${can("operator") ? `<div class="row"><button class="btn pill primary" type="button" id="template-schedule-add">${h("schedule_add")}</button></div>` : ""}`;
  let vaultPicker = null;
  const dialog = openEditDialog({
    id: "template-dialog",
    title: readOnly ? t("read_only_template", { name: item.name }) : editing ? t("edit_template") : t("new_template"),
    hint: readOnly ? "read_only_template_hint" : undefined,
    tabs: [
      { id: "general", label: t("general"), body: general },
      { id: "target", label: t("target"), body: target },
      { id: "options", label: t("options"), body: options },
      { id: "variables", label: t("variables"), body: variables },
      ...(editing ? [{ id: "schedules", label: t("schedules"), body: templateSchedules }] : []),
    ],
    initialTab,
    wide: true,
    form: true,
    submit: readOnly ? undefined : editing ? t("save") : t("create"),
    danger: !readOnly && editing ? `<button class="btn danger" id="delete-template" type="button">${h("delete")}</button>` : "",
    onSubmit: readOnly ? undefined : async ({ form, close }) => {
      if (!flushChips(form)) return;
      const missing = templateEntrypointError(form.tool.value, chosenEntrypoint());
      if (missing) {
        showEntrypointError(missing);
        form.entrypoint.reportValidity();
        return;
      }
      clearEntrypointError();
      try {
        const selectedProject = projects.find((item) => item.id === form.project_id.value);
        const credentialIds = readCredentialIds(form, form.tool.value);
        const extraVars = jsonObject(form.extra_vars.value, "extra_variables");
        const secretKeys = secretExtraVarKeys(extraVars);
        const prompts = promptFieldsPayload(form.tool.value, selectedPromptFields(form));
        if (secretKeys.length) {
          const confirmed = await confirmDialog({
            title: t("extra_variables"),
            body: t("secret_extra_vars_warning", { keys: secretKeys.join(", ") }),
            confirmLabel: t("save"),
          });
          if (!confirmed) return;
        }
        const body = {
          name: form.name.value,
          description: form.description.value,
          tool: form.tool.value,
          project_id: form.project_id.value || null,
          inventory_id: form.inventory_id.value || null,
          credential_ids: credentialIds,
          environment_id: form.environment_id.value && form.environment_id.value !== NO_ENVIRONMENT ? form.environment_id.value : null,
          no_environment: form.environment_id.value === NO_ENVIRONMENT,
          update_on_launch: selectedProject && selectedProject.source_type === "git" ? form.update_on_launch.checked : true,
          entrypoint: chosenEntrypoint(),
          extra_vars: extraVars,
          spec: templateSpec(form),
          prompt_on_launch: prompts.prompt_on_launch,
          prompt_fields: prompts.prompt_fields,
          group_id: form.group_id.value || null,
          fact_cache: form.tool.value === "ansible" && form.fact_cache.checked,
          ...notificationPayload(form),
        };
        if (editing) await api("PUT", `/api/v1/templates/${encodeURIComponent(item.id)}`, body);
        else await api("POST", "/api/v1/templates", body);
        markSaved();
        close();
        await route();
      } catch (error) {
        if (error && entrypointErrors.has(error.message)) {
          showEntrypointError(error.message, error.vars);
        }
        throw error;
      }
    },
    onTab: (tab) => rememberEditHash(editing ? { edit: item.id, tab } : { create: "1", tab }, false),
  });
  const form = dialog.form;
  const promptFieldInputs = () => [...form.querySelectorAll('input[name="prompt_field"]')];
  const syncPromptFieldState = () => {
    const inputs = promptFieldInputs();
    const checked = inputs.filter((input) => input.checked).length;
    form.prompt_on_launch.checked = inputs.length > 0 && checked === inputs.length;
    form.prompt_on_launch.indeterminate = checked > 0 && checked < inputs.length;
    form.prompt_on_launch.disabled = readOnly || inputs.length === 0;
  };
  const bindPromptFieldInputs = () => {
    promptFieldInputs().forEach((input) => input.addEventListener("change", syncPromptFieldState));
  };
  const drawPromptFields = () => {
    const host = form.querySelector("#prompt-fields");
    if (!host) return;
    const selectAll = form.prompt_on_launch.checked;
    const current = new Set(selectedPromptFields(form));
    host.outerHTML = promptFieldsControl(
      form.tool.value,
      selectAll ? promptFieldsForTool(form.tool.value) : [...current],
      { readOnly },
    );
    bindPromptFieldInputs();
    syncPromptFieldState();
  };
  form.prompt_on_launch.addEventListener("change", () => {
    const checked = form.prompt_on_launch.checked;
    promptFieldInputs().forEach((input) => {
      input.checked = checked;
    });
    syncPromptFieldState();
  });
  bindPromptFieldInputs();
  syncPromptFieldState();
  const initialCredentialIds = new Set(selectedCredentialIds(item));
  const toolKinds = new Set(Object.values(TOOL_CREDENTIAL_KINDS).flat());
  const legacyCredentialIds = new Set([...initialCredentialIds].filter((id) => {
    const row = credentials.find((credential) => credential.id === id);
    return row && !toolKinds.has(row.kind);
  }));
  const drawLegacyCredentials = () => {
    const fieldset = form.querySelector("#template-legacy-credentials");
    const box = form.querySelector("#legacy-pills");
    if (!fieldset || !box) return;
    if (form.tool.value !== item.tool) {
      box.innerHTML = "";
      fieldset.hidden = true;
      return;
    }
    const offered = toolCredentialKinds(form.tool.value);
    const ids = new Set(legacyCredentialIds);
    form.querySelectorAll("[data-credential-field]").forEach((field) => {
      if (offered.has(field.dataset.credentialField)) return;
      const select = field.querySelector("select[data-credential-kind]");
      if (select && initialCredentialIds.has(select.value)) ids.add(select.value);
    });
    if (!offered.has("vault") && vaultPicker) {
      vaultPicker.ids().forEach((id) => ids.add(id));
    }
    const rows = [...ids].map((id) => credentials.find((row) => row.id === id)).filter(Boolean);
    box.innerHTML = rows.map((row) => `<span class="chip" data-legacy-credential-id="${esc(row.id)}" data-legacy-kind="${esc(row.kind)}"><span class="chip-text">${esc(`${credentialKindLabel(row.kind)} · ${row.name}`)}</span><button class="chip-remove" type="button"${readOnly ? " disabled" : ""} aria-label="${h("remove_credential_name", { name: row.name })}">×</button></span>`).join("");
    fieldset.hidden = rows.length === 0;
    box.querySelectorAll(".chip-remove").forEach((button) => {
      button.addEventListener("click", () => {
        if (readOnly) return;
        const chip = button.closest(".chip");
        if (!chip) return;
        const id = chip.dataset.legacyCredentialId;
        const select = form.querySelector(`select[data-credential-kind="${chip.dataset.legacyKind}"]`);
        legacyCredentialIds.delete(id);
        if (select && select.value === id) select.value = "";
        if (vaultPicker) vaultPicker.remove(id);
        drawLegacyCredentials();
      });
    });
  };
  const showCredentialKinds = () => {
    const offered = toolCredentialKinds(form.tool.value);
    form.querySelectorAll("[data-credential-field]").forEach((field) => {
      field.hidden = !offered.has(field.dataset.credentialField);
    });
    const vaultField = form.querySelector("#template-vault-field");
    if (vaultField) vaultField.hidden = !offered.has("vault");
    refreshCredentialHint(form, form.tool.value);
    drawLegacyCredentials();
  };
  if (readOnly) {
    form.querySelectorAll("input, select, textarea").forEach((control) => {
      control.disabled = true;
    });
    form.querySelectorAll("button").forEach((button) => {
      if (button.dataset.dialogTab !== undefined || button.hasAttribute("data-dialog-cancel") || button.classList.contains("dialog-close")) return;
      button.disabled = true;
    });
  }
  const chosenEnvironment = () => {
    const value = form.environment_id.value;
    if (value === NO_ENVIRONMENT) return "";
    return value || environmentDefault(form.tool.value);
  };
  const showEnvironmentWarning = () => {
    const warning = dialog.overlay.querySelector("#environment-runtime-warning");
    if (!warning) return;
    const key = environmentRuntimeWarning(
      runner.runner_mode,
      runner.runtime,
      chosenEnvironment(),
    );
    warning.hidden = !key;
    if (key) warning.textContent = t(key);
  };
  form.environment_id.addEventListener("change", showEnvironmentWarning);
  showEnvironmentWarning();
  bindChips(form);
  vaultPicker = bindVaultPicker(form, credentials, selectedCredentialIds(item), readOnly);
  const entrypointErrors = new Set([
    "ansible_needs_a_playbook_as_the_entry",
    "opentofu_needs_a_module_directory",
    "shell_needs_a_path_or_spec_script",
    "the_entry_path_must_be_relative_and_must",
  ]);
  const chosenEntrypoint = () => {
    return form.entrypoint.value.trim();
  };
  const showEntrypointError = (key, vars) => {
    const node = dialog.overlay.querySelector("#entrypoint-error");
    const message = t(key, vars);
    if (node) node.textContent = message;
    if (key === "shell_needs_a_path_or_spec_script") {
      form.entrypoint.setCustomValidity("");
      return;
    }
    form.entrypoint.setCustomValidity(message);
  };
  const clearEntrypointError = () => {
    const node = dialog.overlay.querySelector("#entrypoint-error");
    if (node) node.textContent = "";
    form.entrypoint.setCustomValidity("");
  };
  const loadPlaybooks = async () => {
    const field = dialog.overlay.querySelector("#playbook-field");
    const note = dialog.overlay.querySelector("#entrypoint-note");
    const select = form.playbook;
    const ansible = form.tool.value === "ansible" && form.project_id.value;
    field.hidden = !ansible;
    note.textContent = "";
    if (!ansible) return;
    const current = form.entrypoint.value.trim();
    try {
      const contents = await api("GET", `/api/v1/projects/${encodeURIComponent(form.project_id.value)}/contents`);
      const books = contents.playbooks || [];
      const known = books.map((path) => `<option value="${esc(path)}">${esc(path)}</option>`).join("");
      select.innerHTML = `${known}<option value="">${h("other_path")}</option>`;
      if (!current && books.length) {
        form.entrypoint.value = books[0];
        clearEntrypointError();
      }
      select.value = playbookChoice(books, current);
      if (!books.length) {
        note.textContent = t("no_playbooks_found_sync_the_git_project_first");
      }
    } catch (error) {
      select.innerHTML = `<option value="">${h("other_path")}</option>`;
      note.textContent = t(error.message || "playbooks_cannot_be_read", error.vars);
    }
  };
  const showToolSections = () => {
    const tool = form.tool.value;
    const available = environmentsForTool(tool);
    const selected = form.environment_id.value;
    form.environment_id.innerHTML = environmentOptions(tool, selected);
    const incompatible = selected && selected !== NO_ENVIRONMENT && !available.some((row) => row.id === selected);
    if (incompatible) {
      form.environment_id.value = "";
      const warning = dialog.overlay.querySelector("#environment-runtime-warning");
      if (warning) {
        warning.hidden = false;
        warning.textContent = t("the_execution_environment_is_for_another_tool");
      }
    }
    dialog.overlay.querySelector("#ansible-options").hidden = tool !== "ansible";
    dialog.overlay.querySelector("#tofu-options").hidden = tool !== "opentofu";
    dialog.overlay.querySelector("#shell-options").hidden = tool !== "shell";
    dialog.overlay.querySelector("#inventory-field").hidden = tool !== "ansible";
    showCredentialKinds();
    const label = dialog.overlay.querySelector("#entrypoint-label");
    if (tool === "ansible") {
      label.textContent = t("playbook_path");
      form.entrypoint.placeholder = t("for_example_site_yml");
    } else if (tool === "opentofu") {
      label.textContent = t("module_directory");
      form.entrypoint.placeholder = t("for_example_current_directory");
    } else {
      label.textContent = t("script_path");
      form.entrypoint.placeholder = t("for_example_scripts_run_sh");
    }
    form.entrypoint.setAttribute("aria-required", tool === "shell" ? "false" : "true");
    dialog.overlay.querySelector("#entrypoint-field").classList.toggle("required", tool !== "shell");
    drawPromptFields();
    if (!incompatible) showEnvironmentWarning();
  };
  form.tool.addEventListener("change", () => {
    clearEntrypointError();
    showToolSections();
    loadPlaybooks();
  });
  showToolSections();
  const showProjectUpdate = () => {
    const row = projects.find((item) => item.id === form.project_id.value);
    const box = dialog.overlay.querySelector("#update-on-launch");
    if (box) box.hidden = !(row && row.source_type === "git");
  };
  form.project_id.addEventListener("change", () => {
    showProjectUpdate();
    loadPlaybooks();
  });
  showProjectUpdate();
  form.playbook.addEventListener("change", () => {
    if (form.playbook.value) {
      form.entrypoint.value = form.playbook.value;
      clearEntrypointError();
    }
  });
  form.entrypoint.addEventListener("input", () => {
    clearEntrypointError();
    const value = form.entrypoint.value.trim();
    if (form.tool.value === "ansible" && form.project_id.value) {
      form.playbook.value = [...form.playbook.options].some((option) => option.value === value) ? value : "";
    }
  });
  form.script.addEventListener("input", () => {
    if (form.tool.value === "shell") clearEntrypointError();
  });
  loadPlaybooks();
  if (editing) {
    const scheduleHost = dialog.overlay.querySelector("#template-schedules");
    const scheduleStatus = dialog.overlay.querySelector("#template-schedules-status");
    let scheduleRows = [];
    let scheduleLoaded = false;
    const drawSchedules = () => {
      scheduleHost.innerHTML = scheduleTable(scheduleRows, false, h("schedule_empty_template"));
      bindScheduleActions(scheduleHost, scheduleRows, "template", item.id, loadSchedules, { hash: false });
    };
    const loadSchedules = async () => {
      scheduleLoaded = true;
      try {
        scheduleRows = await api("GET", `/api/v1/templates/${encodeURIComponent(item.id)}/schedules`);
        scheduleStatus.hidden = true;
        drawSchedules();
      } catch (error) {
        scheduleStatus.hidden = false;
        scheduleStatus.textContent = t(error.message || "error.generic", error.vars);
      }
    };
    const schedulesTab = dialog.overlay.querySelector('[data-dialog-tab="schedules"]');
    if (schedulesTab) {
      schedulesTab.addEventListener("click", () => {
        if (!scheduleLoaded) loadSchedules();
      });
    }
    if (initialTab === "schedules") loadSchedules();
    const addSchedule = dialog.overlay.querySelector("#template-schedule-add");
    if (addSchedule) {
      addSchedule.addEventListener("click", () => {
        openScheduleForm("template", item.id, null, loadSchedules, { hash: false });
      });
    }
  }
  const remove = dialog.overlay.querySelector("#delete-template");
  if (remove) {
    remove.addEventListener("click", () => deleteTemplate(item, dialog));
  }
}

async function deleteTemplate(item, dialog) {
  if (!(await confirmDialog({ title: t("delete"), body: t("delete_this_template", { name: item.name }), confirmLabel: t("delete"), danger: true }))) return;
  try {
    await api("DELETE", `/api/v1/templates/${encodeURIComponent(item.id)}`);
    markSaved();
    dialog.close();
    await route();
  } catch (error) {
    handle(error);
  }
}

registerRedirect("#/templates/new", "#/templates?new=1");
registerRedirect("#/templates/:id", ({ id }) => `#/templates?edit=${encodeURIComponent(id)}`);
registerRoute("#/templates", pageTemplates);
