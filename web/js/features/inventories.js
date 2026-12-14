import * as appState from "../core/state.js";
import { api } from "../core/api.js";
import { confirmDialog, openDialog } from "../core/dialog.js";
import { can, go, handle, markSaved, needTeam, route, shell } from "../core/app.js";
import { addLink, emptyState, esc, h, selectOptions, table } from "../core/dom.js";
import { clearEditHash, editQuery, openEditDialog } from "../core/edit.js";
import { lastSyncCell, lastSyncText, pill, when } from "../core/format.js";
import { t } from "../core/i18n.js";
import { registerRedirect, registerRoute } from "../core/router.js";
import { openCredentialCreator } from "./credentials.js";
import { openLaunchPrompt } from "./templates.js";

let sourceNotice = null;
let variablesSerial = 0;

export function latestRequest(send) {
  let current = 0;
  let controller = null;
  const abort = () => {
    current += 1;
    if (controller) controller.abort();
    controller = null;
  };
  const run = async (payload) => {
    abort();
    const task = current;
    controller = new AbortController();
    const signal = controller.signal;
    try {
      const result = await send(payload, signal);
      if (task !== current) return { stale: true };
      return { stale: false, result };
    } catch (error) {
      if (task !== current || error?.name === "AbortError") return { stale: true };
      throw error;
    } finally {
      if (task === current) controller = null;
    }
  };
  return { run, abort };
}

function sourceKindLabel(kind) {
  return { ini: t("manual"), project: t("project"), netbox: t("netbox"), mixed: t("several"), constructed: t("constructed") }[kind] || kind || t("manual");
}

function sourceTitle(source) {
  const name = (source.name || "").trim();
  const fallback = { ini: "manual", project: "project", netbox: "netbox" }[source.kind];
  if (!name || name === fallback) return sourceKindLabel(source.kind);
  return name;
}

function sourceSummary(item, credentials = []) {
  const data = item.source || {};
  if (item.kind === "netbox") {
    const credential = credentials.find((row) => row.id === item.credential_id);
    return (credential && credential.name) || data.api_endpoint || t("netbox");
  }
  if (item.kind === "project") return data.path || t("project");
  return t("text");
}

export function canSyncInventory(item) {
  if (item.source_kind === "constructed") return false;
  return can("operator") && (item.sources || []).some((source) => source.kind === "project" || source.kind === "netbox");
}

export function inventorySyncText(item) {
  return `${t("last_sync")}: ${lastSyncText(item)}`;
}

export function netboxNoticeText(collisions, warnings) {
  return [
    (collisions || []).length ? t("netbox_collisions", { groups: collisions.join(", ") }) : "",
    (warnings || []).length ? t("netbox_warnings", { hosts: warnings.join(", ") }) : "",
  ].filter(Boolean).join(" ");
}

export function inventoryMatches(item, credentials, needle) {
  if (!needle) return true;
  const kinds = (item.sources || []).map((source) => `${source.name} ${sourceKindLabel(source.kind)} ${sourceSummary(source, credentials)}`).join(" ");
  return `${item.name} ${kinds}`.toLowerCase().includes(needle);
}

function certificateCheckOff(source) {
  const data = (source && source.source) || {};
  return source && source.kind === "netbox" && data.validate_certs === false;
}

function certificateBadge(on) {
  return on ? ` <span class="pill warn">${h("certificate_check_off")}</span>` : "";
}

const NETBOX_GROUPINGS = [
  ["sites", "sites"],
  ["region", "regions"],
  ["site_group", "site_groups"],
  ["location", "locations"],
  ["device_roles", "roles"],
  ["platforms", "platforms"],
  ["manufacturers", "manufacturers"],
  ["device_types", "device_types"],
  ["tenants", "tenants"],
  ["tags", "tags"],
  ["cluster", "cluster"],
  ["status", "status"],
  ["is_virtual", "virtual_and_physical"],
];

const NETBOX_FILTER_KEYS = ["status", "site", "tag", "role"];

function netboxFilters(data) {
  if (Array.isArray(data.query)) {
    return data.query
      .map((item) => Array.isArray(item) ? { key: String(item[0] || ""), value: String(item[1] || "") } : null)
      .filter((item) => item && item.key);
  }
  if (Array.isArray(data.query_filters)) {
    return data.query_filters
      .map((line) => String(line).split("="))
      .filter((parts) => parts.length > 1 && parts[0].trim())
      .map((parts) => ({ key: parts[0].trim(), value: parts.slice(1).join("=").trim() }));
  }
  return [];
}

function netboxFilterRow(filter = {}, index = 0) {
  const key = String(filter.key || "status");
  const value = String(filter.value || "");
  const custom = !NETBOX_FILTER_KEYS.includes(key);
  const n = index + 1;
  const options = NETBOX_FILTER_KEYS.map((name) => `<option value="${esc(name)}"${name === key ? " selected" : ""}>${h(name)}</option>`).join("");
  const extra = custom ? `<option value="${esc(key)}" selected>${esc(key)}</option>` : "";
  return `<div class="filter-row" data-filter-row>
    <select data-filter-key aria-label="${h("filter_field_key", { n })}">${options}${extra}<option value="__custom">${h("custom_key")}</option></select>
    <input data-filter-key-custom${custom ? "" : " hidden"} value="${custom ? esc(key) : ""}" placeholder="${h("key")}" aria-label="${h("filter_field_custom_key", { n })}" autocomplete="off">
    <input data-filter-value value="${esc(value)}" placeholder="${h("value")}" aria-label="${h("filter_field_value", { n })}" autocomplete="off">
    <button class="btn ghost" type="button" data-remove-filter aria-label="${h("remove_filter_field", { n })}">${h("remove")}</button>
  </div>`;
}

function numberFilterRows(rows) {
  rows.querySelectorAll("[data-filter-row]").forEach((row, index) => {
    const n = index + 1;
    row.querySelector("[data-filter-key]")?.setAttribute("aria-label", h("filter_field_key", { n }));
    row.querySelector("[data-filter-key-custom]")?.setAttribute("aria-label", h("filter_field_custom_key", { n }));
    row.querySelector("[data-filter-value]")?.setAttribute("aria-label", h("filter_field_value", { n }));
    row.querySelector("[data-remove-filter]")?.setAttribute("aria-label", h("remove_filter_field", { n }));
  });
}

function filterRowKey(row) {
  const select = row.querySelector("[data-filter-key]");
  if (!select) return "";
  if (select.value !== "__custom") return select.value.trim();
  const custom = row.querySelector("[data-filter-key-custom]");
  return custom ? custom.value.trim() : "";
}

export function markEmptyFilters(card) {
  let valid = true;
  card.querySelectorAll("[data-filter-row]").forEach((row) => {
    const value = row.querySelector("[data-filter-value]");
    if (!value) return;
    if (filterRowKey(row) && !value.value.trim()) {
      value.setAttribute("aria-invalid", "true");
      valid = false;
    } else {
      value.removeAttribute("aria-invalid");
    }
  });
  return valid;
}

function netboxGroupingFields(selected) {
  return `<div class="check-grid">${NETBOX_GROUPINGS.map(([key, label]) => `
    <label class="check-row"><input type="checkbox" name="group_by" value="${esc(key)}"${selected.includes(key) ? " checked" : ""}><span>${h(label)}</span></label>`).join("")}</div>`;
}

export function mountSourceDraft(container, projects, kind, preset, options = {}) {
  const data = preset || {};
  const credentials = options.credentials || [];
  const editing = Boolean(options.editing);
  const card = document.createElement("section");
  card.className = "card";
  card.dataset.kind = kind;
  if (editing) card.dataset.editing = editing;
  card.style.marginTop = "10px";
  const projectOptions = projects.map((item) => `<option value="${esc(item.id)}">${esc(item.name)}</option>`).join("");
  const title = kind === "ini" ? t("manual") : kind === "project" ? t("project") : t("netbox");
  let fields = "";
  if (kind === "ini") {
    fields = `<label class="field required"><span>${h("ini_or_yaml")}</span><textarea name="body" required>${esc(data.body || "[all]\nlocalhost ansible_connection=local")}</textarea></label>`;
  } else if (kind === "project") {
    const initialPath = data.path ? `<option value="${esc(data.path)}" selected>${esc(data.path)}</option>` : "";
    fields = `<label class="field required"><span>${h("project")}</span><select name="project_id" required><option value="">—</option>${projectOptions}</select></label>
      <label class="field required"><span>${h("inventory_file")}</span><select name="path" required><option value="">—</option>${initialPath}</select></label>
      <p class="small muted" data-plugin-note></p>`;
  } else {
    const selectedGroups = Array.isArray(data.group_by)
      ? data.group_by.map(String)
      : String(data.group_by || "").split(",").map((item) => item.trim()).filter(Boolean);
    const filters = netboxFilters(data);
    const filterRows = (filters.length ? filters : [{ key: "status", value: "" }])
      .map(netboxFilterRow)
      .join("");
    const maxHosts = Number(data.max_hosts) > 0 ? Number(data.max_hosts) : 2000;
    const netboxCredentials = credentials.filter((item) => item.kind === "netbox");
    const selectedCredential = String(data.credential_id || "");
    const credentialPick = `<label class="field required"><span>${h("netbox_credential")}</span>
      <div class="row">
        <select class="fit" name="credential_id" required>${selectOptions(netboxCredentials, selectedCredential, true, (row) => row.name)}</select>
        ${can("owner") ? `<button class="btn pill" type="button" data-new-netbox-credential>${h("credential")}</button>` : ""}
      </div>
    </label>
    <p class="small muted"><span>${h("api_address")}: </span><span class="mono" data-netbox-address></span></p>`;
    fields = `${credentialPick}
      <div class="field"><span>${h("grouping")}</span>${netboxGroupingFields(selectedGroups)}</div>
      <p class="small muted">${h("netbox_collision_note")}</p>
      <div class="field"><span>${h("filters")}</span>
        <div class="filter-rows" data-filter-rows>${filterRows}</div>
        <button class="btn pill" type="button" data-add-filter>${h("add_filter")}</button>
      </div>
      <details class="advanced-fieldset">
        <summary>${h("advanced")}</summary>
        <div class="form">
          <label class="field check"><span>${h("group_names_raw")}</span><input name="group_names_raw" type="checkbox"${data.group_names_raw ? " checked" : ""}></label>
          <label class="field check"><span>${h("load_config_context")}</span><input name="load_config_context" type="checkbox"${data.load_config_context ? " checked" : ""}></label>
          <label class="field"><span>${h("max_hosts")}</span><input name="max_hosts" type="number" min="1" max="10000" value="${esc(maxHosts)}"><span class="small muted">${h("netbox_max_hosts_hint", { max: 10000 })}</span></label>
          <label class="field check"><span>${h("verify_certificate")}</span><input name="validate_certs" type="checkbox"${data.validate_certs === false ? "" : " checked"}></label>
          <label class="field check"><span>${h("virtual_machines")}</span><input name="virtual_machines" type="checkbox"${data.virtual_machines === false ? "" : " checked"}></label>
        </div>
      </details>
      <div class="row"><button class="btn" type="button" data-netbox-test>${h("test_connection")}</button><button class="btn" type="button" data-netbox-preview>${h("preview")}</button><span class="small muted" data-netbox-test-status aria-live="polite"></span></div>
      <div class="preview-result" data-netbox-preview-result hidden></div>`;
  }
  card.innerHTML = `<div class="spread"><h2>${esc(title)}</h2><button class="btn ghost" type="button" data-remove-draft>${h(editing ? "cancel" : "remove")}</button></div>
    <div class="form"><p class="small muted">${h("fields_marked_with_a_star_are_required")}</p>${fields}
      <label class="field"><span>${h("source_name")}</span><input name="source_name" value="${esc(data.name || "")}" placeholder="${esc(title)}"></label>
      ${editing ? `<div class="row"><button class="btn pill primary" type="button" data-save-draft>${h("save_source")}</button></div>` : ""}
      <p class="small muted" data-source-error aria-live="polite"></p>
    </div>`;
  container.appendChild(card);
  card.addEventListener("input", () => { card.dataset.dirty = "1"; });
  card.addEventListener("change", () => { card.dataset.dirty = "1"; });
  if (kind === "netbox") {
    let addressToken = 0;
    const refreshCredential = async () => {
      const select = card.querySelector("[name=credential_id]");
      const address = card.querySelector("[data-netbox-address]");
      const token = ++addressToken;
      const selected = select.value;
      address.textContent = "";
      if (!selected) {
        address.textContent = t("netbox_credential_is_required");
        return;
      }
      try {
        const item = await api("GET", `/api/v1/credentials/${encodeURIComponent(selected)}`);
        if (token !== addressToken) return;
        address.textContent = item.fields && item.fields.url
          ? item.fields.url
          : t("netbox_credential_has_no_address");
      } catch (error) {
        if (token !== addressToken) return;
        address.textContent = t(error.message || "error.generic", error.vars);
      }
    };
    card.querySelector("[name=credential_id]").addEventListener("change", refreshCredential);
    const create = card.querySelector("[data-new-netbox-credential]");
    if (create) {
      create.addEventListener("click", () => {
        openCredentialCreator("netbox", (created) => {
          const select = card.querySelector("[name=credential_id]");
          credentials.push(created);
          select.insertAdjacentHTML("beforeend", `<option value="${esc(created.id)}">${esc(created.name)}</option>`);
          select.value = created.id;
          refreshCredential();
        });
      });
    }
    refreshCredential();
    const rows = card.querySelector("[data-filter-rows]");
    card.querySelector("[data-add-filter]").addEventListener("click", () => {
      const index = rows.querySelectorAll("[data-filter-row]").length;
      rows.insertAdjacentHTML("beforeend", netboxFilterRow({ key: "status", value: "" }, index));
      numberFilterRows(rows);
      card.dataset.dirty = "1";
    });
    rows.addEventListener("input", (event) => {
      if (event.target.matches("[data-filter-value], [data-filter-key-custom]")) markEmptyFilters(card);
    });
    rows.addEventListener("change", (event) => {
      if (!event.target.matches("[data-filter-key]")) return;
      const row = event.target.closest("[data-filter-row]");
      const custom = row.querySelector("[data-filter-key-custom]");
      custom.hidden = event.target.value !== "__custom";
      if (!custom.hidden) custom.focus();
      markEmptyFilters(card);
    });
    rows.addEventListener("click", (event) => {
      const button = event.target.closest("[data-remove-filter]");
      if (!button) return;
      button.closest("[data-filter-row]").remove();
      numberFilterRows(rows);
      markEmptyFilters(card);
      card.dataset.dirty = "1";
    });
  }
  card.querySelector("[data-remove-draft]").addEventListener("click", () => card.remove());
  if (kind === "netbox") {
    const test = card.querySelector("[data-netbox-test]");
    const status = card.querySelector("[data-netbox-test-status]");
    test.addEventListener("click", async () => {
      const draft = readSourceDraft(card);
      test.disabled = true;
      status.textContent = t("testing");
      try {
        const result = await api("POST", "/api/v1/inventories/netbox/test", {
          credential_id: draft.credential_id,
          validate_certs: draft.validate_certs,
        });
        status.textContent = result.version
          ? t("netbox.test_ok", { version: result.version })
          : t("netbox.test_ok_no_version");
      } catch (error) {
        status.textContent = t(error.message || "error.generic", error.vars);
      } finally {
        test.disabled = false;
      }
    });
    const preview = card.querySelector("[data-netbox-preview]");
    const resultBox = card.querySelector("[data-netbox-preview-result]");
    preview.addEventListener("click", async () => {
      if (!markEmptyFilters(card)) {
        status.textContent = t("filter_value_is_required");
        return;
      }
      const draft = readSourceDraft(card);
      preview.disabled = true;
      status.textContent = t("previewing");
      resultBox.hidden = true;
      try {
        const result = await api("POST", "/api/v1/inventories/netbox/preview", {
          credential_id: draft.credential_id,
          validate_certs: draft.validate_certs,
          group_by: draft.group_by,
          group_names_raw: draft.group_names_raw,
          load_config_context: draft.load_config_context,
          max_hosts: draft.max_hosts,
          query_filters: draft.query_filters,
          virtual_machines: draft.virtual_machines,
        });
        status.textContent = "";
        const groups = (result.groups || []).map((group) => `<li>${esc(group.name)} <span class="small muted">${h("count_hosts", { count: group.host_count })}</span></li>`).join("");
        const sample = result.sample_host
          ? `<h3>${h("sample_host")}</h3><p class="mono">${esc(result.sample_host.name)}</p>${variablesViewer(Object.entries(result.sample_host.vars || {}).map(([name, value]) => ({ name, value, origin: "host" })))}`
          : `<p class="small muted">${h("preview_no_hosts")}</p>`;
        const collisions = (result.collisions || []).length
          ? `<p class="small warn">${h("netbox_collisions", { groups: result.collisions.join(", ") })}</p>`
          : "";
        const warnings = (result.warnings || []).length
          ? `<p class="small warn">${h("netbox_warnings", { hosts: result.warnings.join(", ") })}</p>`
          : "";
        resultBox.innerHTML = `<p><strong>${h("count_hosts", { count: result.host_count })}</strong></p>${collisions}${warnings}
          <h3>${h("groups")}</h3><ul>${groups || `<li>${h("none")}</li>`}</ul>${sample}`;
        bindVariablesViews(resultBox);
        resultBox.hidden = false;
      } catch (error) {
        status.textContent = t(error.message || "error.generic", error.vars);
      } finally {
        preview.disabled = false;
      }
    });
  }
  if (kind === "project") {
    const select = card.querySelector("[name=project_id]");
    const files = card.querySelector("[name=path]");
    const note = card.querySelector("[data-plugin-note]");
    const loadFiles = async (preferred) => {
      files.innerHTML = `<option value="">—</option>`;
      note.textContent = "";
      if (!select.value) return;
      try {
        const contents = await api("GET", `/api/v1/projects/${encodeURIComponent(select.value)}/contents`);
        const inventories = contents.inventories || [];
        const staticFiles = inventories.filter((file) => file.format !== "plugin");
        files.innerHTML = `<option value="">—</option>${staticFiles.map((file) => `<option value="${esc(file.path)}">${esc(file.path)}</option>`).join("")}`;
        if (preferred && [...files.options].some((option) => option.value === preferred)) files.value = preferred;
        const plugins = inventories.filter((file) => file.format === "plugin");
        if (plugins.length) {
          note.textContent = t("files_is_not_executed_here_add_netbox_as", {
            files: plugins.map((file) => `${file.path} (${file.plugin || "Plugin"})`).join(", "),
          });
        } else if (!staticFiles.length) {
          note.textContent = t("no_inventory_files_sync_the_git_project_first");
        }
      } catch (error) {
        note.textContent = t(error.message || "the_project_cannot_be_read", error.vars);
      }
    };
    select.addEventListener("change", () => loadFiles(""));
    if (data.project_id) {
      select.value = data.project_id;
      loadFiles(data.path || "");
    }
  }
  return card;
}

export function readSourceDraft(card) {
  const kind = card.dataset.kind;
  const name = card.querySelector("[name=source_name]").value.trim();
  if (kind === "ini") return { kind, name, body: card.querySelector("[name=body]").value };
  if (kind === "project") {
    return {
      kind,
      name,
      project_id: card.querySelector("[name=project_id]").value,
      path: card.querySelector("[name=path]").value,
    };
  }
  const query_filters = [...card.querySelectorAll("[data-filter-row]")].map((row) => {
    const select = row.querySelector("[data-filter-key]");
    const key = select.value === "__custom"
      ? row.querySelector("[data-filter-key-custom]").value.trim()
      : select.value;
    const value = row.querySelector("[data-filter-value]").value.trim();
    return key && value ? `${key}=${value}` : "";
  }).filter(Boolean);
  return {
    kind,
    name,
    credential_id: card.querySelector("[name=credential_id]").value,
    group_by: [...card.querySelectorAll("[name=group_by]:checked")].map((input) => input.value),
    group_names_raw: card.querySelector("[name=group_names_raw]").checked,
    load_config_context: card.querySelector("[name=load_config_context]").checked,
    max_hosts: Number(card.querySelector("[name=max_hosts]").value) || 2000,
    query_filters,
    validate_certs: card.querySelector("[name=validate_certs]").checked,
    virtual_machines: card.querySelector("[name=virtual_machines]").checked,
  };
}

function readSourceUpdate(card) {
  const draft = readSourceDraft(card);
  delete draft.kind;
  return draft;
}

const CONSTRUCTED_PLUGIN = "ansible.builtin.constructed";
const CONSTRUCTED_YAML = `plugin: ${CONSTRUCTED_PLUGIN}
strict: false
source_vars: {}
limit: ""
compose: {}
groups: {}
keyed_groups: []
`;
const CONSTRUCTED_LIMIT_KINDS = ["include", "exclude", "intersect"];
const CONSTRUCTED_LIMIT_LABELS = {
  include: "constructed_include",
  exclude: "constructed_exclude",
  intersect: "constructed_intersect",
};
const CONSTRUCTED_PREVIEW_LIMIT = 200;

let constructedSerial = 0;

function constructedInputs(inventories, currentId) {
  return inventories.filter((item) => item.source_kind !== "constructed" && item.id !== currentId);
}

function constructedEmptyState() {
  return { limit: [], groups: [], compose: [], keyedGroups: [] };
}

function constructedPlainObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function constructedScalar(value) {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return null;
}

function yamlStripComment(line) {
  let quote = "";
  for (let index = 0; index < line.length; index += 1) {
    const ch = line[index];
    if (quote) {
      if (quote === '"' && ch === "\\") {
        index += 1;
        continue;
      }
      if (ch === quote) quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === "#" && (index === 0 || /\s/.test(line[index - 1]))) return line.slice(0, index);
  }
  return line;
}

function yamlSplitKey(text) {
  let quote = "";
  for (let index = 0; index < text.length; index += 1) {
    const ch = text[index];
    if (quote) {
      if (quote === '"' && ch === "\\") {
        index += 1;
        continue;
      }
      if (ch === quote) quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === ":" && (index + 1 === text.length || /\s/.test(text[index + 1]))) {
      return [text.slice(0, index), text.slice(index + 1)];
    }
  }
  return null;
}

function yamlScalarValue(text) {
  const value = text.trim();
  if (!value) return "";
  if (value === "{}") return {};
  if (value === "[]") return [];
  if (value === "null" || value === "~") return null;
  if (value === "true") return true;
  if (value === "false") return false;
  if (value.startsWith('"')) {
    if (!value.endsWith('"')) throw new Error("yaml");
    return JSON.parse(value);
  }
  if (value.startsWith("'")) {
    if (value.length < 2 || !value.endsWith("'")) throw new Error("yaml");
    return value.slice(1, -1).replace(/''/g, "'");
  }
  if (/^[|>&*!?[\]{]/.test(value)) throw new Error("yaml");
  return value;
}

function yamlParseNode(rows, index, indent) {
  const row = rows[index];
  if (row.text === "-" || row.text.startsWith("- ")) return yamlParseSequence(rows, index, indent);
  return yamlParseMapping(rows, index, indent);
}

function yamlParseMapping(rows, index, indent) {
  const value = {};
  while (index < rows.length) {
    const row = rows[index];
    if (row.indent < indent) break;
    if (row.indent > indent) throw new Error("yaml");
    if (row.text === "-" || row.text.startsWith("- ")) break;
    const pair = yamlSplitKey(row.text);
    if (!pair) throw new Error("yaml");
    const key = String(yamlScalarValue(pair[0]));
    if (Object.prototype.hasOwnProperty.call(value, key)) throw new Error("yaml");
    index += 1;
    const rest = pair[1].trim();
    if (rest) {
      value[key] = yamlScalarValue(rest);
    } else if (index < rows.length && rows[index].indent > indent) {
      const child = yamlParseNode(rows, index, rows[index].indent);
      value[key] = child.value;
      index = child.next;
    } else {
      value[key] = null;
    }
  }
  return { value, next: index };
}

function yamlParseSequence(rows, index, indent) {
  const value = [];
  while (index < rows.length) {
    const row = rows[index];
    if (row.indent < indent) break;
    if (row.indent > indent) throw new Error("yaml");
    if (row.text !== "-" && !row.text.startsWith("- ")) break;
    const rest = row.text === "-" ? "" : row.text.slice(2).trim();
    index += 1;
    if (!rest) {
      if (index < rows.length && rows[index].indent > indent) {
        const child = yamlParseNode(rows, index, rows[index].indent);
        value.push(child.value);
        index = child.next;
      } else {
        value.push(null);
      }
      continue;
    }
    const pair = yamlSplitKey(rest);
    if (!pair) {
      value.push(yamlScalarValue(rest));
      if (index < rows.length && rows[index].indent > indent) throw new Error("yaml");
      continue;
    }
    const item = {};
    const key = String(yamlScalarValue(pair[0]));
    const itemRest = pair[1].trim();
    if (itemRest) {
      item[key] = yamlScalarValue(itemRest);
    } else if (index < rows.length && rows[index].indent > indent) {
      const child = yamlParseNode(rows, index, rows[index].indent);
      item[key] = child.value;
      index = child.next;
    } else {
      item[key] = null;
    }
    if (index < rows.length && rows[index].indent > indent) {
      const more = yamlParseMapping(rows, index, rows[index].indent);
      for (const [name, entry] of Object.entries(more.value)) {
        if (Object.prototype.hasOwnProperty.call(item, name)) throw new Error("yaml");
        item[name] = entry;
      }
      index = more.next;
    }
    value.push(item);
  }
  return { value, next: index };
}

function yamlParseDocument(raw) {
  const rows = [];
  for (const original of String(raw ?? "").split(/\r?\n/)) {
    if (original.includes("\t")) throw new Error("yaml");
    const text = yamlStripComment(original);
    if (!text.trim()) continue;
    const trimmed = text.trim();
    if (trimmed === "---" || trimmed === "...") throw new Error("yaml");
    rows.push({ indent: text.length - text.trimStart().length, text: trimmed });
  }
  if (!rows.length) throw new Error("yaml");
  const parsed = yamlParseNode(rows, 0, rows[0].indent);
  if (parsed.next !== rows.length) throw new Error("yaml");
  return parsed.value;
}

function constructedLimitTokens(text) {
  return String(text ?? "")
    .split(/[,:]/)
    .map((item) => item.trim())
    .filter(Boolean)
    .map((item) => {
      if (item.startsWith("!")) return { kind: "exclude", value: item.slice(1).trim() };
      if (item.startsWith("&")) return { kind: "intersect", value: item.slice(1).trim() };
      return { kind: "include", value: item };
    })
    .filter((item) => item.value);
}

function constructedSplitExpression(text, separator) {
  const parts = [];
  let current = "";
  let quote = "";
  for (let index = 0; index < text.length; index += 1) {
    const ch = text[index];
    if (quote) {
      current += ch;
      if (quote === '"' && ch === "\\") {
        current += text[index + 1] || "";
        index += 1;
        continue;
      }
      if (ch === quote) quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      current += ch;
      continue;
    }
    if (text.startsWith(separator, index)) {
      parts.push(current);
      current = "";
      index += separator.length - 1;
      continue;
    }
    current += ch;
  }
  parts.push(current);
  return parts;
}

function constructedGroupMembers(expression) {
  const text = String(expression ?? "").trim();
  if (!text) return { members: [], custom: "" };
  const members = [];
  for (const part of constructedSplitExpression(text, " or ")) {
    const hostMatch = /^inventory_hostname in (\[.*\])$/.exec(part);
    if (hostMatch) {
      let names;
      try {
        names = JSON.parse(hostMatch[1]);
      } catch {
        return { members: [], custom: text };
      }
      if (!Array.isArray(names) || names.some((name) => typeof name !== "string")) {
        return { members: [], custom: text };
      }
      for (const name of names) members.push({ type: "host", value: name });
      continue;
    }
    const groupMatch = /^("(?:\\.|[^"\\])*"|'(?:''|[^'])*') in group_names$/.exec(part);
    if (groupMatch) {
      let name;
      try {
        name = groupMatch[1].startsWith('"')
          ? JSON.parse(groupMatch[1])
          : groupMatch[1].slice(1, -1).replace(/''/g, "'");
      } catch {
        return { members: [], custom: text };
      }
      members.push({ type: "group", value: name });
      continue;
    }
    return { members: [], custom: text };
  }
  return { members, custom: "" };
}

export function constructedGroupExpression(members = []) {
  const hosts = [];
  const groups = [];
  for (const member of members) {
    const value = String(member.value ?? "").trim();
    if (!value) continue;
    if (member.type === "group") groups.push(value);
    else hosts.push(value);
  }
  const parts = [];
  if (hosts.length) parts.push(`inventory_hostname in ${JSON.stringify(hosts)}`);
  for (const group of groups) parts.push(`${JSON.stringify(group)} in group_names`);
  return parts.join(" or ");
}

function constructedYamlScalar(text) {
  const value = String(text ?? "");
  if (value === "") return '""';
  if (/^[A-Za-z0-9_][A-Za-z0-9_.\/-]*$/.test(value)
    && !/^(true|false|yes|no|on|off|null|none)$/i.test(value)
    && !/^[+-]?(\d+(\.\d+)?|\.\d+)$/.test(value)) return value;
  return JSON.stringify(value);
}

function constructedYamlMap(name, entries) {
  if (!entries.length) return [`${name}: {}`];
  return [`${name}:`, ...entries.map(([key, value]) => `  ${constructedYamlScalar(key)}: ${constructedYamlScalar(value)}`)];
}

export function constructedFormToYaml(state = {}) {
  const limit = (state.limit || [])
    .map((item) => {
      const value = String(item.value ?? "").trim();
      if (!value) return "";
      if (item.kind === "exclude") return `!${value}`;
      if (item.kind === "intersect") return `&${value}`;
      return value;
    })
    .filter(Boolean)
    .join(":");
  const compose = (state.compose || [])
    .map((item) => {
      const name = String(item.name ?? "").trim();
      const expression = String(item.expression ?? "").trim() || String(item.variable ?? "").trim();
      return [name, expression];
    })
    .filter(([name, expression]) => name && expression);
  const groups = (state.groups || [])
    .map((item) => {
      const name = String(item.name ?? "").trim();
      const expression = String(item.custom ?? "").trim() || constructedGroupExpression(item.members || []);
      return [name, expression];
    })
    .filter(([name, expression]) => name && expression);
  const keyed = (state.keyedGroups || []).filter((item) => String(item.key ?? "").trim());
  const lines = [
    `plugin: ${CONSTRUCTED_PLUGIN}`,
    "strict: false",
    "source_vars: {}",
    `limit: ${constructedYamlScalar(limit)}`,
    ...constructedYamlMap("compose", compose),
    ...constructedYamlMap("groups", groups),
  ];
  if (!keyed.length) {
    lines.push("keyed_groups: []");
  } else {
    lines.push("keyed_groups:");
    for (const item of keyed) {
      lines.push(`  - key: ${constructedYamlScalar(item.key)}`);
      const prefix = String(item.prefix ?? "").trim();
      const separator = String(item.separator ?? "_");
      if (prefix) lines.push(`    prefix: ${constructedYamlScalar(prefix)}`);
      if (separator && separator !== "_") lines.push(`    separator: ${constructedYamlScalar(separator)}`);
    }
  }
  return `${lines.join("\n")}\n`;
}

export function constructedStateFromYaml(raw) {
  const text = String(raw ?? "");
  const failure = (reason) => ({
    representable: false,
    reason,
    raw: text,
    state: constructedEmptyState(),
  });
  let document;
  try {
    document = yamlParseDocument(text);
  } catch {
    return failure("yaml");
  }
  if (!constructedPlainObject(document)) return failure("mapping");
  const allowed = new Set(["plugin", "strict", "source_vars", "limit", "compose", "groups", "keyed_groups"]);
  for (const key of Object.keys(document)) {
    if (!allowed.has(key)) return failure("key");
  }
  if (document.plugin !== CONSTRUCTED_PLUGIN) return failure("plugin");
  if (document.strict !== undefined && document.strict !== false) return failure("unsupported");
  if (document.source_vars !== undefined) {
    if (!constructedPlainObject(document.source_vars) || Object.keys(document.source_vars).length) {
      return failure("unsupported");
    }
  }
  const limit = document.limit === undefined || document.limit === null ? "" : constructedScalar(document.limit);
  if (limit === null) return failure("unsupported");
  const compose = [];
  if (document.compose !== undefined) {
    if (!constructedPlainObject(document.compose)) return failure("unsupported");
    for (const [name, expression] of Object.entries(document.compose)) {
      const value = constructedScalar(expression);
      if (value === null || !name.trim() || !value.trim()) return failure("unsupported");
      compose.push({ name, variable: /^[A-Za-z_][A-Za-z0-9_]*$/.test(value) ? value : "", expression: value });
    }
  }
  const groups = [];
  if (document.groups !== undefined) {
    if (!constructedPlainObject(document.groups)) return failure("unsupported");
    for (const [name, expression] of Object.entries(document.groups)) {
      const value = constructedScalar(expression);
      if (value === null || !name.trim() || !value.trim()) return failure("unsupported");
      const parsed = constructedGroupMembers(value);
      groups.push({ name, members: parsed.members, custom: parsed.custom });
    }
  }
  const keyedGroups = [];
  if (document.keyed_groups !== undefined) {
    if (!Array.isArray(document.keyed_groups)) return failure("unsupported");
    for (const item of document.keyed_groups) {
      if (!constructedPlainObject(item)) return failure("unsupported");
      for (const key of Object.keys(item)) {
        if (!["key", "prefix", "separator"].includes(key)) return failure("unsupported");
      }
      const key = constructedScalar(item.key);
      if (!key || !key.trim()) return failure("unsupported");
      const prefix = constructedScalar(item.prefix);
      const separator = constructedScalar(item.separator);
      if (prefix === null || separator === null) return failure("unsupported");
      keyedGroups.push({ key, prefix: prefix || "", separator: separator || "_" });
    }
  }
  return {
    representable: true,
    reason: "",
    raw: text,
    state: {
      limit: constructedLimitTokens(limit),
      groups,
      compose,
      keyedGroups,
    },
  };
}

function parseConstructedMember(text, suggestions) {
  const value = String(text ?? "").trim();
  if (!value) return null;
  const match = /^(host|group):(.*)$/.exec(value);
  if (match) {
    const name = match[2].trim();
    return name ? { type: match[1], value: name } : null;
  }
  return { type: suggestions.groups.includes(value) ? "group" : "host", value };
}

function constructedLimitKindLabel(kind) {
  return t(CONSTRUCTED_LIMIT_LABELS[kind] || CONSTRUCTED_LIMIT_LABELS.include);
}

export function mountConstructedDraft(container, inventories, preset = {}) {
  constructedSerial += 1;
  const serial = constructedSerial;
  const card = document.createElement("section");
  card.className = "card";
  card.dataset.kind = "constructed";
  card.style.marginTop = "10px";
  const parsed = constructedStateFromYaml(preset.body || CONSTRUCTED_YAML);
  const state = parsed.representable ? parsed.state : constructedEmptyState();
  const available = constructedInputs(inventories, preset.id);
  const ui = {
    inputs: (preset.input_ids || []).filter((id) => available.some((item) => item.id === id)),
    suggestions: { hosts: [], groups: [], variables: [] },
    yamlOnly: !parsed.representable,
    tab: parsed.representable ? "form" : "advanced",
    preview: null,
    previewError: "",
    previewLoading: false,
    previewTimer: 0,
    yamlTimer: 0,
  };
  const previewRequest = latestRequest((payload, signal) =>
    api("POST", "/api/v1/inventories/constructed/preview", payload, { signal }));
  const inputOptions = available
    .map((item) => `<option value="${esc(item.name)}"></option>`)
    .join("");
  const limitKindOptions = CONSTRUCTED_LIMIT_KINDS
    .map((kind) => `<option value="${kind}">${h(CONSTRUCTED_LIMIT_LABELS[kind])}</option>`)
    .join("");
  card.innerHTML = `<div class="spread"><h2>${h("constructed")}</h2><button class="btn ghost" type="button" data-remove-draft>${h(preset.id ? "cancel" : "remove")}</button></div>
    <div class="form">
      <p class="small muted">${h("constructed_help")}</p>
      <div class="form-section">
        <h3>${h("input_inventories")}</h3>
        <label class="field required"><span>${h("constructed_input_search")}</span>
          <div class="field-row">
            <input class="search" data-constructed-input-search list="constructed-inputs-${serial}" placeholder="${h("constructed_input_search")}" aria-label="${h("constructed_input_search")}" autocomplete="off">
            <button class="btn" type="button" data-constructed-input-add>${h("add")}</button>
          </div>
        </label>
        <datalist id="constructed-inputs-${serial}">${inputOptions}</datalist>
        <ul class="constructed-chips" data-constructed-inputs role="list" aria-label="${h("constructed_input_order")}"></ul>
        <p class="small muted">${h("constructed_inputs_help")}</p>
        <p class="small muted" data-constructed-input-note aria-live="polite"></p>
        <select name="input_ids" multiple hidden data-constructed-input-ids></select>
      </div>
      <div class="tabs" role="tablist" aria-label="${h("sections")}">
        <button class="btn pill primary" type="button" role="tab" data-constructed-tab="form" aria-selected="true" tabindex="0">${h("constructed_form")}</button>
        <button class="btn pill" type="button" role="tab" data-constructed-tab="advanced" aria-selected="false" tabindex="-1">${h("advanced")}</button>
      </div>
      <div class="dialog-panels">
        <div class="dialog-panel" role="tabpanel" data-constructed-panel="form">
          <div class="form-section">
            <h3>${h("constructed_limit")}</h3>
            <p class="small muted">${h("constructed_limit_help")}</p>
            <div class="field-row">
              <label class="field"><span>${h("constructed_limit_mode")}</span><select class="fit" data-constructed-limit-kind>${limitKindOptions}</select></label>
              <label class="field"><span>${h("constructed_limit_search")}</span><input class="search" data-constructed-limit-search list="constructed-names-${serial}" aria-label="${h("constructed_limit_search")}" autocomplete="off"></label>
              <button class="btn" type="button" data-constructed-limit-add>${h("add")}</button>
            </div>
            <ul class="constructed-chips" data-constructed-limit-chips role="list" aria-label="${h("constructed_limit")}"></ul>
            <label class="field"><span>${h("constructed_limit_manual")}</span><input class="mono" data-constructed-limit-manual autocomplete="off"></label>
          </div>
          <div class="form-section">
            <div class="spread"><h3>${h("groups")}</h3><button class="btn" type="button" data-constructed-group-add>${h("constructed_add_group")}</button></div>
            <p class="small muted">${h("constructed_groups_help")}</p>
            <div data-constructed-groups></div>
          </div>
          <div class="form-section">
            <div class="spread"><h3>${h("constructed_compose")}</h3><button class="btn" type="button" data-constructed-compose-add>${h("constructed_add_compose")}</button></div>
            <p class="small muted">${h("constructed_compose_help")}</p>
            <div data-constructed-compose></div>
          </div>
          <div class="form-section">
            <div class="spread"><h3>${h("constructed_keyed_groups")}</h3><button class="btn" type="button" data-constructed-keyed-add>${h("constructed_add_keyed_group")}</button></div>
            <p class="small muted">${h("constructed_keyed_groups_help")}</p>
            <div data-constructed-keyed></div>
          </div>
        </div>
        <div class="dialog-panel" role="tabpanel" data-constructed-panel="advanced" hidden>
          <p class="small muted">${h("constructed_yaml_tab_help")}</p>
          <div class="banner warn" data-constructed-yaml-warning hidden></div>
          <label class="field required"><span>${h("constructed_yaml")}</span><textarea name="body" class="mono" rows="14" required>${esc(parsed.raw)}</textarea></label>
        </div>
      </div>
      <datalist id="constructed-names-${serial}"></datalist>
      <datalist id="constructed-members-${serial}"></datalist>
      <datalist id="constructed-variables-${serial}"></datalist>
      <div class="form-section">
        <div class="spread"><h3>${h("preview")}</h3><button class="btn" type="button" data-constructed-preview-refresh>${h("preview")}</button></div>
        <div data-constructed-preview aria-live="polite"></div>
      </div>
      <p class="small muted" data-constructed-error aria-live="polite"></p>
    </div>`;
  container.appendChild(card);

  const inputList = card.querySelector("[data-constructed-inputs]");
  const inputNote = card.querySelector("[data-constructed-input-note]");
  const limitChips = card.querySelector("[data-constructed-limit-chips]");
  const limitManual = card.querySelector("[data-constructed-limit-manual]");
  const groupsHost = card.querySelector("[data-constructed-groups]");
  const composeHost = card.querySelector("[data-constructed-compose]");
  const keyedHost = card.querySelector("[data-constructed-keyed]");
  const yamlArea = card.querySelector("[name=body]");
  const yamlWarning = card.querySelector("[data-constructed-yaml-warning]");
  const previewHost = card.querySelector("[data-constructed-preview]");
  const formTab = card.querySelector('[data-constructed-tab="form"]');
  const advancedTab = card.querySelector('[data-constructed-tab="advanced"]');
  const namesList = card.querySelector(`#constructed-names-${serial}`);
  const membersList = card.querySelector(`#constructed-members-${serial}`);
  const variablesList = card.querySelector(`#constructed-variables-${serial}`);

  const inputName = (id) => {
    const item = inventories.find((row) => row.id === id);
    return item ? item.name : id;
  };

  const updateHiddenInputs = () => {
    card.querySelector("[data-constructed-input-ids]").innerHTML = ui.inputs
      .map((id) => `<option value="${esc(id)}" selected></option>`)
      .join("");
  };

  const renderInputs = (focusId) => {
    inputList.innerHTML = ui.inputs.length
      ? ui.inputs.map((id, index) => `<li class="chip" draggable="true" tabindex="0" data-constructed-input="${esc(id)}" aria-label="${h("constructed_input_position", { n: index + 1, name: inputName(id) })}">
          <span class="constructed-order">${index + 1}</span><span class="chip-text">${esc(inputName(id))}</span>
          <button class="chip-remove" type="button" data-constructed-input-remove aria-label="${h("constructed_remove_input", { n: index + 1 })}">×</button>
        </li>`).join("")
      : `<li class="small muted">${h("constructed_no_inputs")}</li>`;
    updateHiddenInputs();
    if (focusId) {
      const target = [...inputList.querySelectorAll("[data-constructed-input]")].find((node) => node.dataset.constructedInput === focusId);
      if (target) target.focus();
    }
  };

  const paintLimitChips = () => {
    limitChips.innerHTML = state.limit.length
      ? state.limit.map((item, index) => `<li class="chip">
          <span class="chip-text">${esc(constructedLimitKindLabel(item.kind))}: ${esc(item.value)}</span>
          <button class="chip-remove" type="button" data-constructed-limit-remove="${index}" aria-label="${h("constructed_remove_limit", { n: index + 1 })}">×</button>
        </li>`).join("")
      : `<li class="small muted">${h("none")}</li>`;
  };

  const limitPattern = () => state.limit.map((item) => {
    if (item.kind === "exclude") return `!${item.value}`;
    if (item.kind === "intersect") return `&${item.value}`;
    return item.value;
  }).join(":");

  const paintLimit = () => {
    limitManual.value = limitPattern();
    paintLimitChips();
  };

  const groupMemberChips = (group, index) => (group.members || []).map((member, memberIndex) => `<li class="chip">
    <span class="chip-text">${esc(member.type === "group" ? t("group") : t("host"))}: ${esc(member.value)}</span>
    <button class="chip-remove" type="button" data-group-member-remove="${memberIndex}" aria-label="${h("constructed_remove_member", { n: memberIndex + 1 })}">×</button>
  </li>`).join("");

  const renderGroups = (focus) => {
    groupsHost.innerHTML = state.groups.length
      ? state.groups.map((group, index) => `<div class="constructed-row" data-group-index="${index}">
          <div class="spread"><strong>${h("constructed_group", { n: index + 1 })}</strong><button class="btn ghost" type="button" data-constructed-group-remove aria-label="${h("constructed_remove_group", { n: index + 1 })}">${h("remove")}</button></div>
          <div class="field-grid">
            <label class="field"><span>${h("constructed_group_name")}</span><input data-group-name value="${esc(group.name)}" autocomplete="off"></label>
            <label class="field"><span>${h("constructed_group_custom")}</span><input data-group-custom value="${esc(group.custom)}" autocomplete="off"></label>
          </div>
          <div class="field">
            <span>${h("constructed_group_members")}</span>
            <div class="field-row">
              <input class="search" data-group-member-search list="constructed-members-${serial}" aria-label="${h("constructed_group_member_search", { n: index + 1 })}" autocomplete="off">
              <button class="btn" type="button" data-group-member-add>${h("constructed_add_member")}</button>
            </div>
            <ul class="constructed-chips" data-group-members role="list" aria-label="${h("constructed_group_members")}">${groupMemberChips(group, index)}</ul>
          </div>
          <p class="small muted"><span>${h("constructed_group_condition")}:</span> <code data-group-condition>${esc(String(group.custom || "").trim() || constructedGroupExpression(group.members || []))}</code></p>
        </div>`).join("")
      : `<p class="small muted">${h("constructed_no_groups")}</p>`;
    if (focus === "name") {
      groupsHost.querySelector("[data-group-name]")?.focus();
    } else if (focus === "search") {
      const rows = groupsHost.querySelectorAll("[data-group-index]");
      rows[rows.length - 1]?.querySelector("[data-group-member-search]")?.focus();
    }
  };

  const renderCompose = () => {
    composeHost.innerHTML = state.compose.length
      ? state.compose.map((item, index) => `<div class="constructed-row" data-compose-index="${index}">
          <div class="spread"><strong>${h("constructed_compose_item", { n: index + 1 })}</strong><button class="btn ghost" type="button" data-constructed-compose-remove aria-label="${h("constructed_remove_compose", { n: index + 1 })}">${h("remove")}</button></div>
          <div class="field-grid">
            <label class="field"><span>${h("constructed_compose_name")}</span><input data-compose-name value="${esc(item.name)}" autocomplete="off"></label>
            <label class="field"><span>${h("constructed_compose_source")}</span><input data-compose-variable list="constructed-variables-${serial}" value="${esc(item.variable)}" autocomplete="off"></label>
          </div>
          <label class="field"><span>${h("constructed_compose_expression")}</span><input data-compose-expression value="${esc(item.expression)}" autocomplete="off"></label>
        </div>`).join("")
      : `<p class="small muted">${h("constructed_no_compose")}</p>`;
  };

  const renderKeyed = () => {
    keyedHost.innerHTML = state.keyedGroups.length
      ? state.keyedGroups.map((item, index) => `<div class="constructed-row" data-keyed-index="${index}">
          <div class="spread"><strong>${h("constructed_keyed_item", { n: index + 1 })}</strong><button class="btn ghost" type="button" data-constructed-keyed-remove aria-label="${h("constructed_remove_keyed_group", { n: index + 1 })}">${h("remove")}</button></div>
          <div class="field-grid">
            <label class="field"><span>${h("constructed_key")}</span><input data-keyed-key list="constructed-variables-${serial}" value="${esc(item.key)}" autocomplete="off"></label>
            <label class="field"><span>${h("constructed_prefix")}</span><input data-keyed-prefix value="${esc(item.prefix)}" autocomplete="off"></label>
            <label class="field"><span>${h("constructed_separator")}</span><input data-keyed-separator value="${esc(item.separator)}" autocomplete="off"></label>
          </div>
        </div>`).join("")
      : `<p class="small muted">${h("constructed_no_keyed_groups")}</p>`;
  };

  const updateDatalists = () => {
    const names = [...new Set([...ui.suggestions.hosts, ...ui.suggestions.groups])];
    namesList.innerHTML = names.map((name) => `<option value="${esc(name)}"></option>`).join("");
    membersList.innerHTML = [
      ...ui.suggestions.hosts.map((name) => `host:${name}`),
      ...ui.suggestions.groups.map((name) => `group:${name}`),
    ].map((name) => `<option value="${esc(name)}"></option>`).join("");
    variablesList.innerHTML = ui.suggestions.variables.map((name) => `<option value="${esc(name)}"></option>`).join("");
  };

  const rememberYaml = () => {
    if (ui.yamlOnly) return;
    yamlArea.value = constructedFormToYaml(state);
  };

  const schedulePreview = () => {
    if (ui.previewTimer) clearTimeout(ui.previewTimer);
    if (!ui.inputs.length) {
      previewRequest.abort();
      ui.preview = null;
      ui.previewError = "";
      ui.previewLoading = false;
      renderPreview();
      return;
    }
    ui.previewTimer = setTimeout(() => {
      ui.previewTimer = 0;
      refreshPreview();
    }, 350);
  };

  const markDirty = () => {
    card.dataset.dirty = "1";
    card.dispatchEvent(new Event("input", { bubbles: true }));
  };

  const formChanged = () => {
    markDirty();
    rememberYaml();
    schedulePreview();
  };

  const updateGroupCondition = (index) => {
    const row = groupsHost.querySelector(`[data-group-index="${index}"]`);
    if (!row) return;
    const group = state.groups[index];
    if (!group) return;
    row.querySelector("[data-group-condition]").textContent = String(group.custom || "").trim() || constructedGroupExpression(group.members || []);
  };

  const renderPreview = () => {
    if (ui.previewLoading) {
      previewHost.setAttribute("aria-busy", "true");
      previewHost.innerHTML = `<p class="banner" role="status">${h("constructed_preview_loading")}</p>`;
      return;
    }
    previewHost.removeAttribute("aria-busy");
    if (ui.previewError) {
      previewHost.innerHTML = `<p class="banner bad" role="alert">${esc(ui.previewError)}</p>`;
      return;
    }
    const result = ui.preview;
    if (!result) {
      previewHost.innerHTML = `<p class="small muted">${h(ui.inputs.length ? "constructed_preview_waiting" : "constructed_preview_empty")}</p>`;
      return;
    }
    const hostItems = (result.hosts || []).map((name) => `<li>${esc(name)}</li>`).join("");
    const groupItems = (result.groups || []).map((group) => `<li>${esc(group.name)} <span class="small muted">${h("count_hosts", { count: group.host_count })}</span></li>`).join("");
    const warnings = (result.warnings || []).length
      ? `<ul>${result.warnings.map((warning) => `<li>${esc(t(warning.key, { name: warning.name }))}</li>`).join("")}</ul>`
      : `<p class="small muted">${h("constructed_preview_no_warnings")}</p>`;
    const sample = result.sample_host
      ? `<h4>${h("sample_host")}: <span class="mono">${esc(result.sample_host.name)}</span></h4><pre class="vars">${effectiveVariablesYaml(result.sample_host.vars || [])}</pre>`
      : "";
    const truncated = result.hosts_truncated || result.groups_truncated
      ? `<p class="small muted">${h("constructed_preview_truncated", { count: CONSTRUCTED_PREVIEW_LIMIT })}</p>`
      : "";
    previewHost.innerHTML = `<p><strong>${h("count_hosts", { count: result.host_count })}</strong> · <strong>${h("constructed_preview_group_count", { count: result.group_count })}</strong></p>
      <div class="constructed-preview-grid">
        <div><h4>${h("constructed_preview_hosts")}</h4><ul class="constructed-preview-list">${hostItems || `<li>${h("none")}</li>`}</ul></div>
        <div><h4>${h("constructed_preview_groups")}</h4><ul class="constructed-preview-list">${groupItems || `<li>${h("none")}</li>`}</ul></div>
      </div>
      <h4>${h("constructed_preview_warnings")}</h4>${warnings}
      ${sample}${truncated}`;
  };

  const refreshPreview = async () => {
    if (!ui.inputs.length) {
      previewRequest.abort();
      ui.preview = null;
      ui.previewError = "";
      ui.previewLoading = false;
      renderPreview();
      return;
    }
    ui.previewLoading = true;
    ui.previewError = "";
    renderPreview();
    const payload = {
      id: preset.id || "",
      input_ids: [...ui.inputs],
      body: yamlArea.value,
    };
    try {
      const { stale, result } = await previewRequest.run(payload);
      if (stale) return;
      ui.preview = result;
      ui.previewError = "";
      ui.suggestions = {
        hosts: result.hosts || [],
        groups: (result.groups || []).map((item) => item.name),
        variables: result.variables || [],
      };
      updateDatalists();
    } catch (error) {
      ui.preview = null;
      ui.previewError = t(error.message || "error.generic", error.vars);
    }
    ui.previewLoading = false;
    renderPreview();
  };

  const setTab = (tab, focus) => {
    if (tab === "form" && ui.yamlOnly) return;
    ui.tab = tab;
    [formTab, advancedTab].forEach((button) => {
      const active = button.dataset.constructedTab === tab;
      button.classList.toggle("primary", active);
      button.setAttribute("aria-selected", String(active));
      button.tabIndex = active ? 0 : -1;
    });
    card.querySelectorAll("[data-constructed-panel]").forEach((panel) => {
      panel.hidden = panel.dataset.constructedPanel !== tab;
    });
    if (focus) card.querySelector(`[data-constructed-tab="${tab}"]`)?.focus();
  };

  const setYamlWarning = (message) => {
    yamlWarning.textContent = message;
    yamlWarning.hidden = !message;
  };

  const refreshYamlAvailability = () => {
    formTab.disabled = ui.yamlOnly;
    formTab.setAttribute("aria-disabled", String(ui.yamlOnly));
    setYamlWarning(ui.yamlOnly ? t("constructed_yaml_unrepresentable") : "");
    if (ui.yamlOnly && ui.tab === "form") setTab("advanced", false);
  };

  const parseYamlIntoForm = () => {
    const next = constructedStateFromYaml(yamlArea.value);
    if (!next.representable) {
      ui.yamlOnly = true;
      refreshYamlAvailability();
      return;
    }
    ui.yamlOnly = false;
    state.limit = next.state.limit;
    state.groups = next.state.groups;
    state.compose = next.state.compose;
    state.keyedGroups = next.state.keyedGroups;
    paintLimit();
    renderGroups();
    renderCompose();
    renderKeyed();
    refreshYamlAvailability();
    schedulePreview();
  };

  const moveInput = (from, to) => {
    if (to < 0 || to >= ui.inputs.length || from === to) return;
    const [item] = ui.inputs.splice(from, 1);
    ui.inputs.splice(to, 0, item);
    renderInputs(item);
    inputNote.textContent = t("constructed_order_changed", { name: inputName(item), n: to + 1 });
    markDirty();
    schedulePreview();
  };

  const addInput = () => {
    const search = card.querySelector("[data-constructed-input-search]");
    const needle = search.value.trim().toLowerCase();
    if (!needle) return;
    const item = available.find((row) => row.id === search.value)
      || available.find((row) => row.name.toLowerCase() === needle)
      || available.find((row) => row.name.toLowerCase().includes(needle));
    if (!item) {
      inputNote.textContent = t("constructed_input_not_found");
      return;
    }
    if (ui.inputs.includes(item.id)) {
      inputNote.textContent = t("constructed_input_is_repeated", { name: item.name });
      return;
    }
    if (ui.inputs.length >= 8) {
      inputNote.textContent = t("constructed_has_too_many_inputs", { max: 8 });
      return;
    }
    ui.inputs.push(item.id);
    search.value = "";
    inputNote.textContent = "";
    renderInputs(item.id);
    markDirty();
    schedulePreview();
  };

  const addLimit = () => {
    const search = card.querySelector("[data-constructed-limit-search]");
    const value = search.value.trim();
    if (!value) return;
    state.limit.push({ kind: card.querySelector("[data-constructed-limit-kind]").value, value });
    search.value = "";
    paintLimit();
    formChanged();
  };

  const addMember = (index) => {
    const group = state.groups[index];
    if (!group) return;
    const row = groupsHost.querySelector(`[data-group-index="${index}"]`);
    const search = row?.querySelector("[data-group-member-search]");
    const member = parseConstructedMember(search?.value, ui.suggestions);
    if (!member) return;
    group.members.push(member);
    renderGroups("search");
    formChanged();
  };

  const bindTabs = () => {
    const buttons = [formTab, advancedTab];
    buttons.forEach((button, index) => {
      button.addEventListener("click", () => setTab(button.dataset.constructedTab, false));
      button.addEventListener("keydown", (event) => {
        let next = null;
        if (event.key === "ArrowRight") next = (index + 1) % buttons.length;
        else if (event.key === "ArrowLeft") next = (index - 1 + buttons.length) % buttons.length;
        else if (event.key === "Home") next = 0;
        else if (event.key === "End") next = buttons.length - 1;
        if (next === null) return;
        event.preventDefault();
        setTab(buttons[next].dataset.constructedTab, true);
      });
    });
  };

  card.addEventListener("input", (event) => {
    card.dataset.dirty = "1";
    const target = event.target;
    if (target.matches("[data-constructed-limit-manual]")) {
      state.limit = constructedLimitTokens(target.value);
      paintLimitChips();
      rememberYaml();
      schedulePreview();
      return;
    }
    const groupRow = target.closest("[data-group-index]");
    if (groupRow) {
      const index = Number(groupRow.dataset.groupIndex);
      const group = state.groups[index];
      if (!group) return;
      if (target.matches("[data-group-name]")) group.name = target.value;
      else if (target.matches("[data-group-custom]")) group.custom = target.value;
      else return;
      updateGroupCondition(index);
      rememberYaml();
      schedulePreview();
      return;
    }
    const composeRow = target.closest("[data-compose-index]");
    if (composeRow) {
      const item = state.compose[Number(composeRow.dataset.composeIndex)];
      if (!item) return;
      if (target.matches("[data-compose-name]")) item.name = target.value;
      else if (target.matches("[data-compose-expression]")) item.expression = target.value;
      else if (target.matches("[data-compose-variable]")) {
        item.variable = target.value;
        const expression = composeRow.querySelector("[data-compose-expression]");
        if (expression && !expression.value.trim()) {
          expression.value = target.value;
          item.expression = target.value;
        }
      } else return;
      rememberYaml();
      schedulePreview();
      return;
    }
    const keyedRow = target.closest("[data-keyed-index]");
    if (keyedRow) {
      const item = state.keyedGroups[Number(keyedRow.dataset.keyedIndex)];
      if (!item) return;
      if (target.matches("[data-keyed-key]")) item.key = target.value;
      else if (target.matches("[data-keyed-prefix]")) item.prefix = target.value;
      else if (target.matches("[data-keyed-separator]")) item.separator = target.value;
      else return;
      rememberYaml();
      schedulePreview();
    }
  });

  card.addEventListener("change", () => {
    card.dataset.dirty = "1";
  });

  card.addEventListener("click", (event) => {
    const target = event.target;
    if (target.closest("[data-remove-draft]")) {
      card.remove();
      return;
    }
    if (target.closest("[data-constructed-input-add]")) {
      addInput();
      return;
    }
    const removeInput = target.closest("[data-constructed-input-remove]");
    if (removeInput) {
      const chip = removeInput.closest("[data-constructed-input]");
      const index = ui.inputs.indexOf(chip?.dataset.constructedInput);
      if (index >= 0) ui.inputs.splice(index, 1);
      renderInputs();
      markDirty();
      schedulePreview();
      return;
    }
    if (target.closest("[data-constructed-limit-add]")) {
      addLimit();
      return;
    }
    const removeLimit = target.closest("[data-constructed-limit-remove]");
    if (removeLimit) {
      state.limit.splice(Number(removeLimit.dataset.constructedLimitRemove), 1);
      paintLimit();
      formChanged();
      return;
    }
    if (target.closest("[data-constructed-group-add]")) {
      state.groups.push({ name: "", members: [], custom: "" });
      renderGroups("name");
      formChanged();
      return;
    }
    const removeGroup = target.closest("[data-constructed-group-remove]");
    if (removeGroup) {
      const index = Number(removeGroup.closest("[data-group-index]")?.dataset.groupIndex);
      if (index >= 0) state.groups.splice(index, 1);
      renderGroups();
      formChanged();
      return;
    }
    const addMemberButton = target.closest("[data-group-member-add]");
    if (addMemberButton) {
      const index = Number(addMemberButton.closest("[data-group-index]")?.dataset.groupIndex);
      addMember(index);
      return;
    }
    const removeMember = target.closest("[data-group-member-remove]");
    if (removeMember) {
      const row = removeMember.closest("[data-group-index]");
      const index = Number(row?.dataset.groupIndex);
      state.groups[index]?.members.splice(Number(removeMember.dataset.groupMemberRemove), 1);
      renderGroups();
      formChanged();
      return;
    }
    if (target.closest("[data-constructed-compose-add]")) {
      state.compose.push({ name: "", variable: "", expression: "" });
      renderCompose();
      formChanged();
      return;
    }
    const removeCompose = target.closest("[data-constructed-compose-remove]");
    if (removeCompose) {
      const index = Number(removeCompose.closest("[data-compose-index]")?.dataset.composeIndex);
      if (index >= 0) state.compose.splice(index, 1);
      renderCompose();
      formChanged();
      return;
    }
    if (target.closest("[data-constructed-keyed-add]")) {
      state.keyedGroups.push({ key: "", prefix: "", separator: "_" });
      renderKeyed();
      formChanged();
      return;
    }
    const removeKeyed = target.closest("[data-constructed-keyed-remove]");
    if (removeKeyed) {
      const index = Number(removeKeyed.closest("[data-keyed-index]")?.dataset.keyedIndex);
      if (index >= 0) state.keyedGroups.splice(index, 1);
      renderKeyed();
      formChanged();
      return;
    }
    if (target.closest("[data-constructed-preview-refresh]")) {
      refreshPreview();
    }
  });

  card.addEventListener("keydown", (event) => {
    const chip = event.target.closest("[data-constructed-input]");
    if (chip && event.altKey && event.key.startsWith("Arrow")) {
      event.preventDefault();
      const index = ui.inputs.indexOf(chip.dataset.constructedInput);
      const next = event.key === "ArrowLeft" || event.key === "ArrowUp" ? index - 1 : index + 1;
      moveInput(index, next);
      return;
    }
    if (event.key === "Enter") {
      if (event.target.matches("[data-constructed-input-search]")) {
        event.preventDefault();
        addInput();
        return;
      }
      if (event.target.matches("[data-constructed-limit-search]")) {
        event.preventDefault();
        addLimit();
        return;
      }
      const row = event.target.closest("[data-group-index]");
      if (row && event.target.matches("[data-group-member-search]")) {
        event.preventDefault();
        addMember(Number(row.dataset.groupIndex));
      }
    }
  });

  card.addEventListener("dragstart", (event) => {
    const chip = event.target.closest("[data-constructed-input]");
    if (!chip) return;
    event.dataTransfer?.setData("text/plain", chip.dataset.constructedInput);
    chip.classList.add("dragging");
  });

  card.addEventListener("dragend", (event) => {
    event.target.closest("[data-constructed-input]")?.classList.remove("dragging");
  });

  card.addEventListener("dragover", (event) => {
    if (event.target.closest("[data-constructed-input]")) event.preventDefault();
  });

  card.addEventListener("drop", (event) => {
    const target = event.target.closest("[data-constructed-input]");
    if (!target) return;
    event.preventDefault();
    const source = ui.inputs.indexOf(event.dataTransfer?.getData("text/plain"));
    const destination = ui.inputs.indexOf(target.dataset.constructedInput);
    if (source >= 0 && destination >= 0) moveInput(source, destination);
  });

  yamlArea.addEventListener("input", () => {
    card.dataset.dirty = "1";
    if (ui.yamlTimer) clearTimeout(ui.yamlTimer);
    ui.yamlTimer = setTimeout(() => {
      ui.yamlTimer = 0;
      parseYamlIntoForm();
    }, 250);
  });

  bindTabs();
  paintLimit();
  renderInputs();
  renderGroups();
  renderCompose();
  renderKeyed();
  refreshYamlAvailability();
  setTab(ui.tab, false);
  updateDatalists();
  renderPreview();
  if (ui.inputs.length) {
    schedulePreview();
  }
  return card;
}

export function readConstructedDraft(card) {
  return {
    kind: "constructed",
    input_ids: [...card.querySelectorAll("[name=input_ids] option:checked")].map((option) => option.value).filter(Boolean),
    body: card.querySelector("[name=body]").value,
  };
}

function validConstructedDraft(card, draft) {
  const error = card.querySelector("[data-constructed-error]");
  if (!draft.input_ids.length) {
    error.textContent = t("constructed_choose_inputs");
    return false;
  }
  if (!draft.body.trim()) {
    error.textContent = t("constructed_yaml_is_required");
    return false;
  }
  error.textContent = "";
  return true;
}

function bindSourcePicks(projects, credentials, inventories = []) {
  document.querySelectorAll("[data-add-kind]").forEach((button) => {
    button.addEventListener("click", () => {
      if (button.dataset.addKind === "constructed") {
        mountConstructedDraft(document.querySelector("#source-drafts"), inventories);
        return;
      }
      mountSourceDraft(document.querySelector("#source-drafts"), projects, button.dataset.addKind, undefined, { credentials });
    });
  });
}

async function pageInventories() {
  if (!needTeam()) return;
  let [items, credentials] = await Promise.all([
    api("GET", "/api/v1/inventories"),
    api("GET", "/api/v1/credentials"),
  ]);
  shell(t("inventories"), `
    <section class="card">
      <input class="search" id="inventory-search" placeholder="${h("search_inventories")}" autocomplete="off">
      <div id="inventory-table"></div>
    </section>`,
    can("operator") ? addLink("#/inventories?new=1", "inventory_2") : "");
  const draw = () => {
    const needle = document.querySelector("#inventory-search").value.trim().toLowerCase();
    const shown = items.filter((item) => inventoryMatches(item, credentials, needle));
    const rows = shown.map((item) => {
      const kinds = (item.sources || []).map((source) => sourceKindLabel(source.kind));
      const label = kinds.length ? [...new Set(kinds)].join(", ") : sourceKindLabel(item.source_kind);
      const count = item.source_count != null ? item.source_count : kinds.length;
      const insecure = (item.sources || []).some(certificateCheckOff) || certificateCheckOff({ kind: item.source_kind, source: item.source });
      const sync = canSyncInventory(item)
        ? `<button class="btn" type="button" data-sync-inventory="${esc(item.id)}">${h("refresh")}</button>`
        : "";
      const actions = can("operator")
        ? `<div class="row"><a class="btn" href="#/inventories?edit=${esc(item.id)}">${h("edit")}</a>${sync}</div>`
        : sync;
      return `<tr><td><a href="#/inventories/${esc(item.id)}">${esc(item.name)}</a></td><td class="narrow-hide">${esc(count)}</td><td class="narrow-hide">${esc(label)}${certificateBadge(insecure)}</td><td>${esc(item.host_count)}</td><td class="small">${lastSyncCell(item)}</td><td>${actions}</td></tr>`;
    });
    const host = document.querySelector("#inventory-table");
    if (!shown.length) {
      host.innerHTML = items.length
        ? `<p class="small muted">${h("nothing_here")}</p>`
        : emptyState("empty_inventories", can("operator") ? "#/inventories?new=1" : "", "new_inventory");
      return;
    }
    host.innerHTML = table([t("name"), t("sources"), t("type"), t("hosts"), t("last_sync"), ""], rows);
    document.querySelectorAll("[data-sync-inventory]").forEach((button) => {
      button.addEventListener("click", async () => {
        if (button.disabled) return;
        button.disabled = true;
        button.setAttribute("aria-busy", "true");
        button.textContent = t("refreshing");
        try {
          await api("POST", `/api/v1/inventories/${encodeURIComponent(button.dataset.syncInventory)}/sync`);
          [items, credentials] = await Promise.all([
            api("GET", "/api/v1/inventories"),
            api("GET", "/api/v1/credentials"),
          ]);
          draw();
        } catch (error) {
          button.disabled = false;
          button.removeAttribute("aria-busy");
          button.textContent = t("refresh");
          handle(error);
        }
      });
    });
  };
  document.querySelector("#inventory-search").addEventListener("input", draw);
  draw();
  const request = editQuery();
  if (request.create !== null) {
    if (can("operator")) await openInventoryDialog(null, items);
    return;
  }
  if (!request.edit) return;
  const item = items.find((row) => row.id === request.edit);
  if (!item) {
    clearEditHash();
    return;
  }
  if (can("operator")) await openInventoryDialog(item, items);
}

async function openInventoryDialog(item, inventories = []) {
  const editing = Boolean(item);
  const constructed = editing && item.source_kind === "constructed";
  const detail = constructed ? await api("GET", `/api/v1/inventories/${encodeURIComponent(item.id)}`) : item;
  const [projects, credentials] = editing
    ? [[], []]
    : await Promise.all([api("GET", "/api/v1/projects"), api("GET", "/api/v1/credentials")]);
  const sources = `
    <div>
      <h2>${h("sources")}</h2>
      <p class="small muted">${h("an_inventory_can_have_several_sources_they_are")}</p>
      <div class="choice-row">
        <button class="btn pill" type="button" data-add-kind="ini">${h("manual_2")}</button>
        <button class="btn pill" type="button" data-add-kind="project">${h("project_2")}</button>
        <button class="btn pill" type="button" data-add-kind="netbox">${h("netbox_2")}</button>
        <button class="btn pill" type="button" data-add-kind="constructed">${h("constructed_2")}</button>
      </div>
      <p class="small muted">${h("inventory_can_be_saved_without_source")}</p>
      <div id="source-drafts"></div>
    </div>`;
  const body = constructed
    ? `<label class="field required"><span>${h("name")}</span><input name="name" required value="${esc(item.name)}"></label><div id="source-drafts"></div>`
    : `<label class="field required"><span>${h("name")}</span><input name="name" required value="${editing ? esc(item.name) : ""}"></label>${editing ? "" : sources}`;
  const dialog = openEditDialog({
    id: "inventory-dialog",
    title: editing ? item.name : t("new_inventory"),
    body,
    submit: editing ? t("save") : t("create"),
    onSubmit: async ({ form, close }) => {
      if (editing) {
        if (constructed) {
          const card = dialog.overlay.querySelector("#source-drafts [data-kind=constructed]");
          const draft = readConstructedDraft(card);
          if (!validConstructedDraft(card, draft)) return;
          await api("PUT", `/api/v1/inventories/${encodeURIComponent(item.id)}`, {
            name: form.name.value,
            body: draft.body,
            input_ids: draft.input_ids,
          });
        } else {
          await api("PUT", `/api/v1/inventories/${encodeURIComponent(item.id)}`, { name: form.name.value });
        }
        markSaved();
        close();
        await route();
        return;
      }
      const cards = [...dialog.overlay.querySelectorAll("#source-drafts [data-kind]")];
      const constructedCards = cards.filter((card) => card.dataset.kind === "constructed");
      if (constructedCards.length) {
        if (cards.length > 1) {
          constructedCards[0].querySelector("[data-constructed-error]").textContent = t("constructed_is_its_own_inventory");
          return;
        }
        const draft = readConstructedDraft(constructedCards[0]);
        if (!validConstructedDraft(constructedCards[0], draft)) return;
        const created = await api("POST", "/api/v1/inventories", {
          name: form.name.value,
          kind: "constructed",
          input_ids: draft.input_ids,
          body: draft.body,
        });
        markSaved();
        close();
        go(`#/inventories/${created.id}`);
        return;
      }
      const invalid = cards.find((card) => !markEmptyFilters(card));
      if (invalid) {
        invalid.querySelector("[data-source-error]").textContent = t("filter_value_is_required");
        const control = invalid.querySelector("[aria-invalid=\"true\"]");
        if (control) control.focus();
        return;
      }
      const drafts = cards.map(readSourceDraft);
      const created = await api("POST", "/api/v1/inventories", { name: form.name.value, sources: drafts });
      markSaved();
      close();
      go(`#/inventories/${created.id}`);
    },
  });
  if (constructed) {
    mountConstructedDraft(dialog.overlay.querySelector("#source-drafts"), inventories, detail);
  } else if (!editing) {
    bindSourcePicks(projects, credentials, inventories);
  }
}

export function inventoryHostState() {
  const params = new URLSearchParams((location.hash || "").split("?")[1] || "");
  const size = Number(params.get("size"));
  return {
    page: Math.max(1, Number(params.get("page")) || 1),
    search: params.get("q") || "",
    group: params.get("group") || "",
    size: [25, 50, 100].includes(size) ? size : 50,
    sort: params.get("sort") || "name",
    tab: params.get("tab") === "groups" ? "groups" : "hosts",
  };
}

export function inventoryHostHash(id, state) {
  const params = new URLSearchParams();
  if (state.page > 1) params.set("page", String(state.page));
  if (state.search) params.set("q", state.search);
  if (state.group) params.set("group", state.group);
  if (state.size !== 50) params.set("size", String(state.size));
  if (state.sort && state.sort !== "name") params.set("sort", state.sort);
  if (state.groupSearch) params.set("gq", state.groupSearch);
  if (state.groupPage > 1) params.set("gpage", String(state.groupPage));
  if (state.groupSize && state.groupSize !== 50) params.set("gsize", String(state.groupSize));
  if (state.tab === "groups") params.set("tab", "groups");
  const query = params.toString();
  return `#/inventories/${encodeURIComponent(id)}${query ? `?${query}` : ""}`;
}

export function inventoryHostUrl(id, state) {
  const params = new URLSearchParams({
    page: String(state.page),
    page_size: String(state.size),
  });
  if (state.search) params.set("search", state.search);
  if (state.group) params.set("group", state.group);
  if (state.sort) params.set("sort", state.sort);
  return `/api/v1/inventories/${encodeURIComponent(id)}/hosts?${params}`;
}

export function inventoryGroupState() {
  const params = new URLSearchParams((location.hash || "").split("?")[1] || "");
  const size = Number(params.get("gsize"));
  return {
    groupPage: Math.max(1, Number(params.get("gpage")) || 1),
    groupSearch: params.get("gq") || "",
    groupSize: [25, 50, 100].includes(size) ? size : 50,
  };
}

export function inventoryGroupUrl(id, state) {
  const params = new URLSearchParams({
    page: String(state.groupPage),
    page_size: String(state.groupSize),
  });
  if (state.groupSearch) params.set("search", state.groupSearch);
  return `/api/v1/inventories/${encodeURIComponent(id)}/groups?${params}`;
}

export function inventoryGroupDetailState() {
  const params = new URLSearchParams((location.hash || "").split("?")[1] || "");
  return {
    page: Math.max(1, Number(params.get("page")) || 1),
    childPage: Math.max(1, Number(params.get("child_page")) || 1),
    childSearch: params.get("child_q") || "",
  };
}

export function inventoryGroupDetailHash(id, name, state) {
  const params = new URLSearchParams();
  if (state.page > 1) params.set("page", String(state.page));
  if (state.childPage > 1) params.set("child_page", String(state.childPage));
  if (state.childSearch) params.set("child_q", state.childSearch);
  const query = params.toString();
  return `#/inventories/${encodeURIComponent(id)}/groups/${encodeURIComponent(name)}${query ? `?${query}` : ""}`;
}

export function inventoryGroupDetailUrl(id, name, state) {
  const params = new URLSearchParams({
    page: String(state.page),
    page_size: "50",
    children_page: String(state.childPage),
    children_page_size: "50",
  });
  if (state.childSearch) params.set("children_search", state.childSearch);
  return `/api/v1/inventories/${encodeURIComponent(id)}/groups/${encodeURIComponent(name)}?${params}`;
}

export function hostHistoryTable(entries) {
  if (!entries.length) return `<p class="small muted">${h("no_run_history")}</p>`;
  const rows = entries.map((entry) => {
    const time = `<time datetime="${esc(entry.time)}" title="${esc(when(entry.time))}">${esc(when(entry.time))}</time>`;
    const job = `<a href="#/jobs/${encodeURIComponent(entry.job_id)}">${esc(entry.job_name)}</a>`;
    return `<tr><td data-label="${esc(t("time"))}">${time}</td><td class="mono" data-label="${esc(t("playbook"))}">${esc(entry.playbook)}</td><td data-label="${esc(t("role"))}">${esc(entry.role)}</td><td data-label="${esc(t("run_result"))}">${pill(entry.result)}</td><td data-label="${esc(t("job"))}">${job}</td></tr>`;
  }).join("");
  return `<div class="table-wrap"><table class="table"><thead><tr><th>${h("time")}</th><th>${h("playbook")}</th><th>${h("role")}</th><th>${h("run_result")}</th><th>${h("job")}</th></tr></thead><tbody>${rows}</tbody></table></div>`;
}

const IMPLICIT_HOST_GROUPS = new Set(["all", "ungrouped"]);

export function visibleHostGroups(groups) {
  return (groups || []).filter((group) => group && !IMPLICIT_HOST_GROUPS.has(group));
}

function hostGroupPrefix(name) {
  const underscore = name.indexOf("_");
  return underscore > 0 ? name.slice(0, underscore + 1) : "";
}

export function hostGroupChip(group, id) {
  const label = esc(group);
  if (!id) return `<span class="host-group-chip" data-host-group-chip>${label}</span>`;
  return `<a class="host-group-chip" data-host-group-chip href="#/inventories/${encodeURIComponent(id)}/groups/${encodeURIComponent(group)}" title="${label}">${label}</a>`;
}

function groupChipCell(names, id, moreAttrs) {
  if (!names.length) return `<span class="small muted">${h("no_child_groups")}</span>`;
  const chips = names.slice(0, 2).map((group) => hostGroupChip(group, id)).join("");
  if (names.length <= 2) return `<div class="host-group-chips">${chips}</div>`;
  const encoded = encodeURIComponent(JSON.stringify(names));
  const more = names.length - 2;
  return `<div class="host-group-chips">${chips}<button class="host-group-chip host-group-more" type="button" ${moreAttrs} data-host-groups="${esc(encoded)}" aria-haspopup="dialog">+${more}</button></div>`;
}

export function hostGroupCell(groups, id, hostName = "") {
  const names = visibleHostGroups(groups);
  const more = Math.max(0, names.length - 2);
  const label = t("show_all_host_groups", { more, count: names.length });
  return groupChipCell(names, id, `data-host-group-more data-host-id="${esc(id || "")}" data-host-name="${esc(hostName)}" aria-label="${esc(label)}"`);
}

export function groupChildCell(children, id, name = "") {
  const names = (children || []).filter(Boolean);
  const more = Math.max(0, names.length - 2);
  const label = t("show_all_group_children", { more, count: names.length });
  return groupChipCell(names, id, `data-group-child-more data-group-id="${esc(id)}" data-group-name="${esc(name)}" aria-label="${esc(label)}"`);
}

export function hostGroupSections(groups, id) {
  const names = visibleHostGroups(groups);
  if (!names.length) return `<p class="small muted">${h("no_child_groups")}</p>`;
  const sections = new Map();
  for (const name of names) {
    const prefix = hostGroupPrefix(name);
    if (!sections.has(prefix)) sections.set(prefix, []);
    sections.get(prefix).push(name);
  }
  const ordered = [...sections.entries()].sort(([left], [right]) => left.localeCompare(right));
  return `<div class="host-group-sections">${ordered.map(([prefix, items]) => `<section class="host-group-section" data-host-group-section>
    <h3>${prefix ? esc(prefix) : h("other_groups")}</h3>
    <div class="host-group-chips">${items.map((group) => hostGroupChip(group, id)).join("")}</div>
  </section>`).join("")}</div>`;
}

export function hostGroupDetail(groups, id) {
  const names = visibleHostGroups(groups);
  const filter = names.length >= 8
    ? `<label class="field host-group-filter"><span>${h("filter_groups")}</span><input class="search" id="host-group-filter" type="search" autocomplete="off"></label>`
    : "";
  return `<div class="host-group-detail" data-host-group-detail>${filter}${hostGroupSections(names, id)}<p class="small muted" id="host-group-empty" hidden>${h("no_groups_match")}</p></div>`;
}

function bindHostGroupFilter() {
  const filter = document.querySelector("#host-group-filter");
  const detail = document.querySelector("[data-host-group-detail]");
  if (!filter || !detail) return;
  const empty = detail.querySelector("#host-group-empty");
  filter.addEventListener("input", () => {
    const needle = filter.value.trim().toLowerCase();
    let shown = 0;
    detail.querySelectorAll("[data-host-group-chip]").forEach((chip) => {
      const match = !needle || chip.textContent.toLowerCase().includes(needle);
      chip.hidden = !match;
      if (match) shown += 1;
    });
    detail.querySelectorAll("[data-host-group-section]").forEach((section) => {
      section.hidden = !section.querySelector("[data-host-group-chip]:not([hidden])");
    });
    empty.hidden = shown > 0;
  });
}

function openGroupList(button) {
  const child = button.hasAttribute("data-group-child-more");
  const id = (child ? button.dataset.groupId : button.dataset.hostId) || "";
  const name = (child ? button.dataset.groupName : button.dataset.hostName) || "";
  let groups = [];
  try {
    groups = JSON.parse(decodeURIComponent(button.dataset.hostGroups || ""));
  } catch {
    groups = [];
  }
  const itemAttr = child ? "data-group-child-item" : "data-host-group-item";
  const dialogId = child ? "group-children-dialog" : "host-groups-dialog";
  const listId = child ? "group-children-list" : "host-group-list";
  const searchId = child ? "group-children-search" : "host-groups-search";
  const emptyId = child ? "group-children-empty" : "host-groups-empty";
  const title = child ? t("group_children_title", { name }) : t("host_groups_title", { name });
  const searchLabel = child ? "search_child_groups" : "search_groups";
  const emptyLabel = child ? "no_child_groups_match" : "no_groups_match";
  const items = groups.map((group) => `<li ${itemAttr}><a href="#/inventories/${encodeURIComponent(id)}/groups/${encodeURIComponent(group)}">${esc(group)}</a></li>`).join("");
  const dialog = openDialog({
    id: dialogId,
    title,
    actions: false,
    body: `<label class="field"><span>${h(searchLabel)}</span><input class="search" id="${searchId}" type="search" autocomplete="off"></label>
      <ul class="host-group-list" id="${listId}">${items}</ul>
      <p class="small muted" id="${emptyId}" hidden>${h(emptyLabel)}</p>`,
  });
  const search = dialog.form.querySelector(`#${searchId}`);
  const empty = dialog.form.querySelector(`#${emptyId}`);
  dialog.form.addEventListener("input", () => {
    dialog.clean();
    const needle = search.value.trim().toLowerCase();
    let shown = 0;
    dialog.form.querySelectorAll(`[${itemAttr}]`).forEach((item) => {
      const match = !needle || item.textContent.toLowerCase().includes(needle);
      item.hidden = !match;
      if (match) shown += 1;
    });
    empty.hidden = shown > 0;
  });
}

document.addEventListener("click", (event) => {
  const button = event.target instanceof Element ? event.target.closest("[data-host-group-more], [data-group-child-more]") : null;
  if (button) openGroupList(button);
});

export function inventoryHostTable(hosts, state, id) {
  const head = (label, field) => {
    const active = state.sort === field || state.sort === `-${field}`;
    const descending = active && state.sort.startsWith("-");
    const next = active && !descending ? `-${field}` : field;
    const aria = active ? (descending ? "descending" : "ascending") : "none";
    return `<th aria-sort="${aria}"><button class="btn compact" type="button" data-host-sort="${next}">${h(label)}${active ? (descending ? " ↓" : " ↑") : ""}</button></th>`;
  };
  const rows = hosts.map((host) => {
    const link = id
      ? `<a class="mono host-name" href="#/inventories/${encodeURIComponent(id)}/hosts/${encodeURIComponent(host.name)}">${esc(host.name)}</a>`
      : `<span class="mono host-name">${esc(host.name)}</span>`;
    return `<tr><td data-label="${esc(t("name"))}">${link}</td><td class="mono host-address" data-label="${esc(t("address"))}">${esc((host.vars || {}).ansible_host || "")}</td><td class="host-groups-cell" data-label="${esc(t("groups"))}">${hostGroupCell(host.groups, id, host.name)}</td></tr>`;
  });
  return `<div class="table-wrap inventory-hosts-table"><table class="table"><thead><tr>${head("name", "name")}${head("address", "address")}${head("groups", "groups")}</tr></thead><tbody>${rows.join("")}</tbody></table></div>`;
}

export function inventoryGroupChildTable(children, id) {
  if (!children.length) return "";
  const rows = children.map((name) => `<tr><td data-label="${esc(t("name"))}"><a href="#/inventories/${encodeURIComponent(id)}/groups/${encodeURIComponent(name)}">${esc(name)}</a></td></tr>`);
  return `<div class="table-wrap inventory-groups-table"><table class="table"><thead><tr><th>${h("name")}</th></tr></thead><tbody>${rows.join("")}</tbody></table></div>`;
}

export function inventoryGroupTable(groups, id) {
  const rows = groups.map((group) => {
    const link = `<a href="#/inventories/${encodeURIComponent(id)}/groups/${encodeURIComponent(group.name)}">${esc(group.name)}</a>`;
    return `<tr><td data-label="${esc(t("name"))}">${link}</td><td data-label="${esc(t("hosts"))}">${esc(group.host_count)}</td><td class="group-children-cell" data-label="${esc(t("groups"))}">${groupChildCell(group.children, id, group.name)}</td></tr>`;
  });
  return `<div class="table-wrap inventory-groups-table"><table class="table"><thead><tr><th>${h("name")}</th><th>${h("hosts")}</th><th>${h("groups")}</th></tr></thead><tbody>${rows.join("")}</tbody></table></div>`;
}

async function pageInventory(id) {
  if (!needTeam()) return;
  const view = { ...inventoryHostState(), ...inventoryGroupState() };
  const [item, projects, credentials, inventories, firstPage, firstGroupPage] = await Promise.all([
    api("GET", `/api/v1/inventories/${encodeURIComponent(id)}`),
    can("operator") ? api("GET", "/api/v1/projects") : Promise.resolve([]),
    api("GET", "/api/v1/credentials"),
    api("GET", "/api/v1/inventories"),
    api("GET", inventoryHostUrl(id, view)),
    api("GET", inventoryGroupUrl(id, view)),
  ]);
  let page = firstPage;
  let groupPage = firstGroupPage;
  const pages = () => Math.max(1, Math.ceil(Number(page.total) / view.size));
  const groupPages = () => Math.max(1, Math.ceil(Number(groupPage.total) / view.groupSize));
  if (view.page > pages()) {
    view.page = pages();
    appState.setShownHash(inventoryHostHash(id, view));
    history.replaceState({ idx: (history.state && history.state.idx) || 0 }, "", appState.shownHash);
    page = await api("GET", inventoryHostUrl(id, view));
  }
  if (view.groupPage > groupPages()) {
    view.groupPage = groupPages();
    appState.setShownHash(inventoryHostHash(id, view));
    history.replaceState({ idx: (history.state && history.state.idx) || 0 }, "", appState.shownHash);
    groupPage = await api("GET", inventoryGroupUrl(id, view));
  }
  const notice = sourceNotice && sourceNotice.inventoryId === id ? sourceNotice : null;
  const constructed = item.source_kind === "constructed";
  const external = !constructed && (item.sources || []).some((source) => source.kind === "project" || source.kind === "netbox");
  const inputLinks = (item.input_ids || []).map((inputId) => {
    const input = inventories.find((row) => row.id === inputId);
    const name = input ? input.name : inputId;
    return `<a href="#/inventories/${encodeURIComponent(inputId)}">${esc(name)}</a>`;
  }).join(", ");
  const groups = page.groups || [];
  const groupOptions = [
    `<option value="">${h("all_groups")}</option>`,
    ...groups.map((group) => `<option value="${esc(group)}"${group === view.group ? " selected" : ""}>${esc(group)}</option>`),
  ].join("");
  const sortOptions = ["name", "address", "groups"].flatMap((field) => [
    `<option value="${field}"${view.sort === field ? " selected" : ""}>${h(field)} ↑</option>`,
    `<option value="-${field}"${view.sort === `-${field}` ? " selected" : ""}>${h(field)} ↓</option>`,
  ]).join("");
  const sourceCards = (item.sources || []).map((source) => `
    <section class="card" style="margin-top:10px">
      <div class="spread">
        <div><strong>${esc(sourceTitle(source))}</strong>${certificateBadge(certificateCheckOff(source))} <span class="small muted">${esc(sourceKindLabel(source.kind))} · ${esc(sourceSummary(source, credentials))}</span></div>
        <div class="row">
          ${can("operator") ? `<span class="small muted" data-source-status="${esc(source.id)}" aria-live="polite">${notice && notice.sourceId === source.id ? esc(notice.text) : ""}</span>` : ""}
          ${can("operator") ? `<button class="btn" type="button" data-edit-source="${esc(source.id)}">${h("edit")}</button>` : ""}
          ${can("operator") && source.kind !== "ini" ? `<button class="btn" type="button" data-sync-source="${esc(source.id)}">${h("refresh")}</button>` : ""}
          ${can("operator") ? `<button class="btn danger" type="button" data-drop-source="${esc(source.id)}">${h("remove")}</button>` : ""}
        </div>
      </div>
      <p class="small muted">${h("count_hosts", { count: source.host_count })}</p>
      <button class="btn" type="button" data-raw-source="${esc(source.id)}" aria-expanded="false" aria-controls="source-raw-${esc(source.id)}">${h("show_raw_data")}</button>
      <div class="source-raw" id="source-raw-${esc(source.id)}" hidden><pre class="mono" data-raw-body></pre></div>
    </section>`).join("");
  shell(item.name, `
    <section class="card" style="margin-bottom:14px">
      <div class="spread">
        <h2>${h("hosts")}</h2>
        ${external && can("operator") ? `<button class="btn" id="sync-inventory" type="button">${h("refresh_all_sources")}</button>` : ""}
      </div>
      <p class="small muted" id="inventory-last-sync">${esc(inventorySyncText(item))}</p>
      <div class="row" id="inventory-tabs">
        <button class="btn pill${view.tab === "hosts" ? " primary" : ""}" type="button" data-inventory-tab="hosts">${h("hosts")}</button>
        <button class="btn pill${view.tab === "groups" ? " primary" : ""}" type="button" data-inventory-tab="groups">${h("groups")}</button>
      </div>
      <div id="host-view"${view.tab === "groups" ? " hidden" : ""}>
        <div class="filter-bar">
          <label class="field"><span>${h("search_hosts")}</span><input class="search" id="host-search" type="search" value="${esc(view.search)}" placeholder="${h("search_hosts")}" aria-label="${h("search_hosts")}" autocomplete="off"></label>
          <label class="field"><span>${h("group")}</span><select id="host-group" aria-label="${h("group")}">${groupOptions}</select></label>
          <label class="field"><span>${h("page_size")}</span><select id="host-size" aria-label="${h("page_size")}">${[25, 50, 100].map((size) => `<option value="${size}"${size === view.size ? " selected" : ""}>${size}</option>`).join("")}</select></label>
          <label class="field host-sort-field"><span>${h("sort_by")}</span><select id="host-sort" aria-label="${h("sort_by")}">${sortOptions}</select></label>
        </div>
        <p class="small muted" id="host-total" tabindex="-1" aria-live="polite"></p>
        <div id="host-table"></div>
        <div class="row" id="host-pager" tabindex="-1"></div>
      </div>
      <div id="group-view"${view.tab === "hosts" ? " hidden" : ""}>
        <div class="filter-bar">
          <label class="field"><span>${h("search_groups")}</span><input class="search" id="group-search" type="search" value="${esc(view.groupSearch)}" placeholder="${h("search_groups")}" aria-label="${h("search_groups")}" autocomplete="off"></label>
          <label class="field"><span>${h("page_size")}</span><select id="group-size" aria-label="${h("page_size")}">${[25, 50, 100].map((size) => `<option value="${size}"${size === view.groupSize ? " selected" : ""}>${size}</option>`).join("")}</select></label>
        </div>
        <p class="small muted" id="group-total" tabindex="-1" aria-live="polite"></p>
        <div id="group-table"></div>
        <div class="row" id="group-pager" tabindex="-1"></div>
      </div>
    </section>
    ${constructed ? `<section class="card" style="margin-top:14px">
      <h2>${h("constructed_config")}</h2>
      <p class="small muted">${h("constructed_help")}</p>
      <p><strong>${h("input_inventories")}:</strong> ${inputLinks || h("none")}</p>
      <pre class="vars">${esc(item.body || "")}</pre>
    </section>` : `<section>
      <h2>${h("sources")}</h2>
      ${sourceCards || `<p class="small muted">${h("no_source_yet")}</p>`}
      <div id="source-edit"></div>
      ${can("operator") ? `<div class="card" id="add-source-card" style="margin-top:14px">
        <h2>${h("add_source")}</h2>
        <p class="small muted">${h("an_inventory_can_have_several_sources_they_are")}</p>
        <div class="choice-row">
          <button class="btn pill" type="button" data-add-kind="ini">${h("manual_2")}</button>
          <button class="btn pill" type="button" data-add-kind="project">${h("project_2")}</button>
          <button class="btn pill" type="button" data-add-kind="netbox">${h("netbox_2")}</button>
        </div>
        <div id="source-drafts"></div>
        <button class="btn pill primary" id="add-sources" type="button" style="margin-top:12px">${h("add")}</button>
      </div>` : ""}
    </section>`}
    ${can("operator") ? `<section class="card danger-zone" style="margin-top:14px">
      <h2>${h("danger_zone")}</h2>
      <p class="small muted">${h("deleting_cannot_be_undone")}</p>
      <button class="btn danger" id="delete-inventory" type="button">${h("delete_inventory")}</button>
    </section>` : ""}`,
    can("operator") ? `<a class="btn pill" href="#/inventories?edit=${esc(item.id)}">${h("edit")}</a><a class="btn pill" href="#/inventories?new=1">${h("inventory_2")}</a>` : "");
  if (notice) sourceNotice = null;
  const hostSearch = document.querySelector("#host-search");
  const hostGroup = document.querySelector("#host-group");
  const hostSize = document.querySelector("#host-size");
  const hostSort = document.querySelector("#host-sort");
  const hostTable = document.querySelector("#host-table");
  const hostTotal = document.querySelector("#host-total");
  const hostPager = document.querySelector("#host-pager");
  const groupSearch = document.querySelector("#group-search");
  const groupSize = document.querySelector("#group-size");
  const groupTotal = document.querySelector("#group-total");
  const groupTable = document.querySelector("#group-table");
  const groupPager = document.querySelector("#group-pager");
  const drawGroups = (data) => {
    view.groupPage = Math.max(1, Number(data.page) || view.groupPage);
    const groups = data.groups || [];
    const total = Number(data.total) || 0;
    groupTotal.textContent = total
      ? t("groups_shown_of_total", { shown: groups.length, total })
      : view.groupSearch ? t("no_groups_match") : t("no_groups_yet");
    groupTable.innerHTML = groups.length
      ? inventoryGroupTable(groups, id)
      : `<p class="small muted">${view.groupSearch ? h("no_groups_match") : h("no_groups_yet")}</p>${view.groupSearch ? `<button class="btn" id="clear-group-filter" type="button">${h("clear_filter")}</button>` : ""}`;
    const totalPages = Math.max(1, Math.ceil(total / view.groupSize));
    groupPager.innerHTML = totalPages > 1
      ? `<button class="btn" type="button" data-group-page="${view.groupPage - 1}"${view.groupPage <= 1 ? " disabled" : ""}>${h("previous_page")}</button>
        <span class="small muted">${h("page_of_pages", { page: view.groupPage, pages: totalPages })}</span>
        <button class="btn" type="button" data-group-page="${view.groupPage + 1}"${view.groupPage >= totalPages ? " disabled" : ""}>${h("next_page")}</button>`
      : "";
  };
  const focusGroups = (selector) => {
    const target = selector ? document.querySelector(selector) : null;
    (target || groupPager).focus();
  };
  const loadGroups = async (focus) => {
    groupTotal.textContent = t("loading");
    try {
      const data = await api("GET", inventoryGroupUrl(id, view));
      const totalPages = Math.max(1, Math.ceil(Number(data.total) / view.groupSize));
      if (view.groupPage > totalPages) {
        view.groupPage = totalPages;
        rememberHash();
        return loadGroups(focus);
      }
      groupPage = data;
      drawGroups(data);
      focusGroups(focus);
    } catch (error) {
      groupTotal.textContent = "";
      handle(error);
    }
  };
  const rememberHash = (push = false) => {
    const next = inventoryHostHash(id, view);
    if (push) history.pushState({ idx: ((history.state && history.state.idx) || 0) + 1 }, "", next);
    else history.replaceState({ idx: (history.state && history.state.idx) || 0 }, "", next);
    appState.setShownHash(next);
  };
  const drawHosts = (data) => {
    view.page = Math.max(1, Number(data.page) || view.page);
    const hosts = data.hosts || [];
    const total = Number(data.total) || 0;
    if (!hosts.length) {
      hostTable.innerHTML = view.search || view.group
        ? `<p class="small muted">${h("no_hosts_match")}</p><button class="btn" id="clear-host-filter" type="button">${h("clear_filter")}</button>`
        : `<p class="small muted">${h("no_hosts_yet")}</p>${can("operator") && !constructed ? `<button class="btn" id="host-add-source" type="button">${h("add_source")}</button>` : ""}`;
    } else {
      hostTable.innerHTML = inventoryHostTable(hosts, view, id);
    }
    hostTotal.textContent = total
      ? t("hosts_shown_of_total", { shown: hosts.length, total })
      : view.search || view.group ? t("no_hosts_match") : t("no_hosts_yet");
    const totalPages = Math.max(1, Math.ceil(total / view.size));
    hostPager.innerHTML = totalPages > 1
      ? `<button class="btn" type="button" data-host-page="${view.page - 1}"${view.page <= 1 ? " disabled" : ""}>${h("previous_page")}</button>
        <span class="small muted">${h("page_of_pages", { page: view.page, pages: totalPages })}</span>
        <button class="btn" type="button" data-host-page="${view.page + 1}"${view.page >= totalPages ? " disabled" : ""}>${h("next_page")}</button>`
      : "";
  };
  const focusHost = (selector) => {
    const target = selector ? document.querySelector(selector) : null;
    (target || hostPager).focus();
  };
  const loadHosts = async (focus) => {
    hostTotal.textContent = t("loading");
    try {
      const data = await api("GET", inventoryHostUrl(id, view));
      const totalPages = Math.max(1, Math.ceil(Number(data.total) / view.size));
      if (view.page > totalPages) {
        view.page = totalPages;
        rememberHash();
        return loadHosts(focus);
      }
      page = data;
      drawHosts(data);
      focusHost(focus);
    } catch (error) {
      hostTotal.textContent = "";
      handle(error);
    }
  };
  hostSearch.addEventListener("input", () => {
    if (hostSearch.hostTimer) clearTimeout(hostSearch.hostTimer);
    hostSearch.hostTimer = setTimeout(() => {
      view.search = hostSearch.value.trim();
      view.page = 1;
      rememberHash();
      loadHosts("#host-search");
    }, 200);
  });
  hostGroup.addEventListener("change", () => {
    view.group = hostGroup.value;
    view.page = 1;
    rememberHash(true);
    loadHosts("#host-group");
  });
  hostSize.addEventListener("change", () => {
    view.size = Number(hostSize.value) || 50;
    view.page = 1;
    rememberHash(true);
    loadHosts("#host-size");
  });
  hostSort.addEventListener("change", () => {
    view.sort = hostSort.value || "name";
    view.page = 1;
    rememberHash(true);
    loadHosts("#host-sort");
  });
  hostTable.addEventListener("click", (event) => {
    const clear = event.target.closest("#clear-host-filter");
    if (clear) {
      view.search = "";
      view.group = "";
      view.page = 1;
      hostSearch.value = "";
      hostGroup.value = "";
      rememberHash();
      loadHosts("#host-search");
      return;
    }
    const add = event.target.closest("#host-add-source");
    if (add) {
      document.querySelector("#add-source-card")?.scrollIntoView({ block: "start" });
      document.querySelector("#add-source-card [data-add-kind]")?.focus();
      return;
    }
    const sort = event.target.closest("[data-host-sort]");
    if (sort) {
      view.sort = sort.dataset.hostSort;
      view.page = 1;
      rememberHash(true);
      loadHosts(`[data-host-sort="${view.sort}"]`);
    }
  });
  hostPager.addEventListener("click", (event) => {
    const button = event.target.closest("[data-host-page]");
    if (!button || button.disabled) return;
    view.page = Number(button.dataset.hostPage);
    rememberHash(true);
    loadHosts(`[data-host-page="${view.page}"]`);
  });
  groupSearch.addEventListener("input", () => {
    if (groupSearch.groupTimer) clearTimeout(groupSearch.groupTimer);
    groupSearch.groupTimer = setTimeout(() => {
      view.groupSearch = groupSearch.value.trim();
      view.groupPage = 1;
      rememberHash();
      loadGroups("#group-search");
    }, 200);
  });
  groupSize.addEventListener("change", () => {
    view.groupSize = Number(groupSize.value) || 50;
    view.groupPage = 1;
    rememberHash(true);
    loadGroups("#group-size");
  });
  groupPager.addEventListener("click", (event) => {
    const button = event.target.closest("[data-group-page]");
    if (!button || button.disabled) return;
    view.groupPage = Number(button.dataset.groupPage);
    rememberHash(true);
    loadGroups(`[data-group-page="${view.groupPage}"]`);
  });
  groupTable.addEventListener("click", (event) => {
    const clear = event.target.closest("#clear-group-filter");
    if (clear) {
      view.groupSearch = "";
      view.groupPage = 1;
      groupSearch.value = "";
      rememberHash();
      loadGroups("#group-search");
    }
  });
  drawHosts(page);
  drawGroups(groupPage);
  document.querySelectorAll("[data-inventory-tab]").forEach((button) => {
    button.addEventListener("click", () => {
      view.tab = button.dataset.inventoryTab === "groups" ? "groups" : "hosts";
      view.page = 1;
      view.groupPage = 1;
      rememberHash(true);
      route();
    });
  });
  document.querySelectorAll("[data-raw-source]").forEach((button) => {
    button.addEventListener("click", async () => {
      const panel = document.getElementById(`source-raw-${button.dataset.rawSource}`);
      if (!panel) return;
      const show = panel.hidden;
      if (show && !button.dataset.loaded) {
        button.disabled = true;
        try {
          const source = await api("GET", `/api/v1/inventories/${encodeURIComponent(id)}/sources/${encodeURIComponent(button.dataset.rawSource)}`);
          panel.querySelector("[data-raw-body]").textContent = source.body || "";
          button.dataset.loaded = "1";
        } catch (error) {
          handle(error);
          button.disabled = false;
          return;
        }
        button.disabled = false;
      }
      panel.hidden = !show;
      button.textContent = t(show ? "hide_raw_data" : "show_raw_data");
      button.setAttribute("aria-expanded", String(show));
    });
  });
  const sync = document.querySelector("#sync-inventory");
  if (sync) {
    sync.addEventListener("click", async () => {
      sync.disabled = true;
      try {
        await api("POST", `/api/v1/inventories/${encodeURIComponent(id)}/sync`);
        await route();
      } catch (error) {
        await route();
        handle(error);
      }
    });
  }
  document.querySelectorAll("[data-edit-source]").forEach((button) => {
    button.addEventListener("click", async () => {
      const target = document.querySelector("#source-edit");
      const summary = (item.sources || []).find((row) => row.id === button.dataset.editSource);
      if (!target || !summary) return;
      target.innerHTML = `<p class="small muted">${h("loading")}</p>`;
      try {
        const source = await api("GET", `/api/v1/inventories/${encodeURIComponent(id)}/sources/${encodeURIComponent(summary.id)}`);
        target.innerHTML = "";
        const card = mountSourceDraft(target, projects, source.kind, {
          ...(source.source || {}),
          name: source.name,
          body: source.body,
          credential_id: source.credential_id || "",
        }, { editing: source.id, credentials });
        const errorNote = card.querySelector("[data-source-error]");
        card.querySelector("[data-save-draft]").addEventListener("click", async () => {
          const invalid = [...card.querySelectorAll("input, select, textarea")].find((control) => !control.checkValidity());
          if (invalid) {
            invalid.reportValidity();
            return;
          }
          if (!markEmptyFilters(card)) {
            errorNote.textContent = t("filter_value_is_required");
            const control = card.querySelector("[aria-invalid=\"true\"]");
            if (control) control.focus();
            return;
          }
          errorNote.textContent = "";
          const save = card.querySelector("[data-save-draft]");
          save.disabled = true;
          try {
            const saved = await api("PUT", `/api/v1/inventories/${encodeURIComponent(id)}/sources/${encodeURIComponent(source.id)}`, readSourceUpdate(card));
            const notices = netboxNoticeText(saved.collisions, saved.warnings);
            sourceNotice = saved.sync && saved.sync.ok
              ? {
                inventoryId: id,
                sourceId: source.id,
                text: notices || t("hosts_before_after", { before: saved.sync.before, after: saved.sync.after }),
              }
              : null;
            markSaved();
            route();
          } catch (error) {
            save.disabled = false;
            errorNote.textContent = t(error.message || "error.generic", error.vars);
            handle(error);
          }
        });
      } catch (error) {
        target.innerHTML = "";
        handle(error);
      }
    });
  });
  document.querySelectorAll("[data-sync-source]").forEach((button) => {
    button.addEventListener("click", async () => {
      const status = document.querySelector(`[data-source-status="${button.dataset.syncSource}"]`);
      button.disabled = true;
      button.textContent = t("refreshing");
      if (status) status.textContent = t("refreshing");
      try {
        const item = await api("POST", `/api/v1/inventories/${encodeURIComponent(id)}/sources/${encodeURIComponent(button.dataset.syncSource)}/sync`);
        const notices = netboxNoticeText(item.collisions, item.warnings);
        await route();
        const fresh = document.querySelector(`[data-source-status="${button.dataset.syncSource}"]`);
        const synced = (item.sources || []).find((row) => row.id === button.dataset.syncSource);
        if (fresh) {
          fresh.textContent = notices || t("updated_hosts", { count: synced ? synced.host_count : 0 });
        }
      } catch (error) {
        button.disabled = false;
        button.textContent = t("refresh");
        if (status) status.textContent = t(error.message || "error.generic", error.vars);
        handle(error);
      }
    });
  });
  document.querySelectorAll("[data-drop-source]").forEach((button) => {
    button.addEventListener("click", async () => {
      const source = (item.sources || []).find((row) => row.id === button.dataset.dropSource);
      if (!(await confirmDialog({ title: t("remove"), body: t("remove_this_source", { name: source ? sourceTitle(source) : "" }), confirmLabel: t("remove"), danger: true }))) return;
      try {
        await api("DELETE", `/api/v1/inventories/${encodeURIComponent(id)}/sources/${encodeURIComponent(button.dataset.dropSource)}`);
        route();
      } catch (error) { handle(error); }
    });
  });
  if (can("operator") && !constructed) {
    bindSourcePicks(projects, credentials);
    document.querySelector("#add-sources").addEventListener("click", async () => {
      const drafts = [...document.querySelectorAll("#source-drafts [data-kind]")].map(readSourceDraft);
      if (!drafts.length) return;
      try {
        for (const source of drafts) {
          await api("POST", `/api/v1/inventories/${encodeURIComponent(id)}/sources`, source);
        }
        markSaved();
        route();
      } catch (error) { handle(error); }
    });
  }
  if (can("operator")) {
    document.querySelector("#delete-inventory").addEventListener("click", async () => {
      if (!(await confirmDialog({ title: t("delete_inventory"), body: t("delete_this_inventory", { name: item.name }), confirmLabel: t("delete"), danger: true }))) return;
      try {
        await api("DELETE", `/api/v1/inventories/${encodeURIComponent(id)}`);
        go("#/inventories");
      } catch (error) { handle(error); }
    });
  }
  appState.setLeaveGuard(sourceEditGuard);
}

export function sourceEditGuard() {
  return document.querySelector("#source-edit [data-dirty]") !== null
    || document.querySelector("#source-drafts [data-kind]") !== null;
}

function looksSecretVar(name) {
  return /(pass(word|phrase)?|secret|token|api[-_]?key|private[-_]?key|access[-_]?key|auth[-_]?key|credential|vault)/i.test(name);
}

function hiddenVar(item) {
  return item.masked === true || looksSecretVar(item.name);
}

function variableText(item) {
  return hiddenVar(item) ? "••••••" : String(item.value ?? "");
}

function variableOrigin(item) {
  const origin = item.origin === "host" ? t("host") : String(item.origin ?? "");
  return origin.replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g, " ").trim();
}

function yamlPlain(text) {
  return /^[A-Za-z0-9_][A-Za-z0-9_.\/-]*$/.test(text)
    && !/^(true|false|yes|no|on|off|null|none)$/i.test(text)
    && !/^[+-]?(\d+(\.\d+)?|\.\d+)$/.test(text);
}

function variableScalar(value) {
  const text = String(value ?? "");
  return yamlPlain(text) ? esc(text) : esc(JSON.stringify(text));
}

function variableKey(name) {
  const text = String(name ?? "");
  return /^[A-Za-z_][A-Za-z0-9_.-]*$/.test(text) ? esc(text) : esc(JSON.stringify(text));
}

export function effectiveVariablesYaml(vars) {
  return vars.map((item) => {
    const value = variableScalar(variableText(item));
    return `<span class="vars-key">${variableKey(item.name)}</span>: <span class="vars-value">${value}</span> <span class="vars-comment"># ${esc(variableOrigin(item))}</span>`;
  }).join("\n");
}

function jsonVariableMarkup(text) {
  const pattern = /("(?:\\.|[^"\\])*")(?=\s*:)|("(?:\\.|[^"\\])*")|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)|\b(true|false|null)\b/g;
  let result = "";
  let last = 0;
  let match;
  while ((match = pattern.exec(text)) !== null) {
    result += esc(text.slice(last, match.index));
    if (match[1]) result += `<span class="vars-key">${esc(match[1])}</span>`;
    else if (match[2]) result += `<span class="vars-value">${esc(match[2])}</span>`;
    else result += esc(match[0]);
    last = pattern.lastIndex;
  }
  return result + esc(text.slice(last));
}

export function effectiveVariablesJson(vars) {
  const rows = vars.map((item) => ({
    name: String(item.name ?? ""),
    value: hiddenVar(item) ? "••••••" : (item.value ?? ""),
    origin: variableOrigin(item),
  }));
  return jsonVariableMarkup(JSON.stringify(rows, null, 2));
}

export function variablesViewer(vars) {
  variablesSerial += 1;
  const id = `vars-${variablesSerial}`;
  const empty = `<p class="small muted">${h("no_variables")}</p>`;
  const yaml = vars.length ? `<pre class="vars">${effectiveVariablesYaml(vars)}</pre>` : empty;
  const json = vars.length ? `<pre class="vars">${effectiveVariablesJson(vars)}</pre>` : empty;
  return `<div class="vars-view" data-vars-view>
    <div class="spread tab-bar">
      <div class="tabs" role="tablist" aria-label="${h("variables")}">
        <button class="btn pill primary" type="button" role="tab" data-vars-tab="yaml" aria-selected="true" aria-controls="${id}-yaml" tabindex="0">${h("yaml")}</button>
        <button class="btn pill" type="button" role="tab" data-vars-tab="json" aria-selected="false" aria-controls="${id}-json" tabindex="-1">${h("json")}</button>
      </div>
    </div>
    <div id="${id}-yaml" role="tabpanel" data-vars-panel="yaml">${yaml}</div>
    <div id="${id}-json" role="tabpanel" data-vars-panel="json" hidden>${json}</div>
  </div>`;
}

function bindVariablesViews(root = document) {
  root.querySelectorAll("[data-vars-view]").forEach((view) => {
    const buttons = [...view.querySelectorAll("[data-vars-tab]")];
    const panels = [...view.querySelectorAll("[data-vars-panel]")];
    const choose = (format, focus) => {
      buttons.forEach((button) => {
        const active = button.dataset.varsTab === format;
        button.classList.toggle("primary", active);
        button.setAttribute("aria-selected", String(active));
        button.tabIndex = active ? 0 : -1;
        if (active && focus) button.focus();
      });
      panels.forEach((panel) => {
        panel.hidden = panel.dataset.varsPanel !== format;
      });
    };
    buttons.forEach((button, index) => {
      button.addEventListener("click", () => choose(button.dataset.varsTab, false));
      button.addEventListener("keydown", (event) => {
        let next = null;
        if (event.key === "ArrowRight") next = (index + 1) % buttons.length;
        else if (event.key === "ArrowLeft") next = (index - 1 + buttons.length) % buttons.length;
        else if (event.key === "Home") next = 0;
        else if (event.key === "End") next = buttons.length - 1;
        if (next === null) return;
        event.preventDefault();
        choose(buttons[next].dataset.varsTab, true);
      });
    });
  });
}

function inventoryLaunchCard(title, templates, buttonLabel, buttonId, selectId) {
  if (!templates.length) {
    return `<section class="card"><h2>${h(title)}</h2><p class="small muted">${h("no_ansible_templates")}</p></section>`;
  }
  return `<section class="card">
    <h2>${h(title)}</h2>
    <div class="row">
      <label class="field"><span>${h("template")}</span><select id="${selectId}">${templates.map((item) => `<option value="${esc(item.id)}">${esc(item.name)}</option>`).join("")}</select></label>
      <button class="btn pill primary" id="${buttonId}" type="button">${h(buttonLabel)}</button>
    </div>
  </section>`;
}

function bindInventoryLaunch(buttonId, selectId, templates, preset) {
  const button = document.querySelector(`#${buttonId}`);
  if (!button) return;
  button.addEventListener("click", async () => {
    const item = templates.find((row) => row.id === document.querySelector(`#${selectId}`).value);
    if (!item) return;
    try {
      await openLaunchPrompt(item, !item.prompt_on_launch, preset);
    } catch (error) {
      handle(error);
    }
  });
}

async function pageInventoryHost(id, name) {
  if (!needTeam()) return;
  const params = new URLSearchParams((location.hash || "").split("?")[1] || "");
  const historyPage = Math.max(1, Number(params.get("history_page")) || 1);
  const historySize = 25;
  const base = `#/inventories/${encodeURIComponent(id)}/hosts/${encodeURIComponent(name)}`;
  const [item, host, templates, history] = await Promise.all([
    api("GET", `/api/v1/inventories/${encodeURIComponent(id)}`),
    api("GET", `/api/v1/inventories/${encodeURIComponent(id)}/hosts/${encodeURIComponent(name)}`),
    can("operator") ? api("GET", "/api/v1/templates") : Promise.resolve([]),
    api("GET", `/api/v1/inventories/${encodeURIComponent(id)}/hosts/${encodeURIComponent(name)}/history?page=${historyPage}&page_size=${historySize}`),
  ]);
  const ansibleTemplates = (templates || []).filter((item) => item.tool === "ansible");
  const source = host.source || {};
  const netbox = host.netbox_url
    ? `<p><a href="${esc(host.netbox_url)}" target="_blank" rel="noopener">${h("open_in_netbox")}</a></p>`
    : "";
  const launch = can("operator") ? inventoryLaunchCard("run_a_template_on_this_host", ansibleTemplates, "run_a_template_on_this_host", "host-launch", "host-template") : "";
  const historyPages = Math.max(1, Math.ceil(Number(history.total) / historySize));
  const historyPager = historyPages > 1
    ? `<div class="row"><button class="btn" type="button" data-history-page="${historyPage - 1}"${historyPage <= 1 ? " disabled" : ""}>${h("previous_page")}</button><span class="small muted">${h("page_of_pages", { page: historyPage, pages: historyPages })}</span><button class="btn" type="button" data-history-page="${historyPage + 1}"${historyPage >= historyPages ? " disabled" : ""}>${h("next_page")}</button></div>`
    : "";
  shell(host.name, `
    <p class="small muted"><a href="#/inventories/${encodeURIComponent(id)}">${h("back_to_inventory")}</a> · ${esc(item.name)}</p>
    <section class="card">
      <h2>${h("host")}</h2>
      <p><strong>${esc(host.name)}</strong></p>
      <h3 class="host-groups-title">${h("groups")}</h3>
      ${hostGroupDetail(host.groups, id)}
      <p>${h("source")}: ${esc(source.name || "")} <span class="small muted">${esc(sourceKindLabel(source.kind || ""))}</span></p>
      ${netbox}
    </section>
    <section class="card">
      <h2>${h("effective_variables")}</h2>
      <p class="small muted">${h("secret_looking_variables_are_masked")}</p>
      ${variablesViewer(host.vars || [])}
    </section>
    <section class="card">
      <h2>${h("run_history")}</h2>
      ${hostHistoryTable(history.entries || [])}
      ${historyPager}
    </section>
    ${launch}`);
  bindVariablesViews();
  bindHostGroupFilter();
  document.querySelectorAll("[data-history-page]").forEach((button) => {
    button.addEventListener("click", () => {
      if (button.disabled) return;
      go(Number(button.dataset.historyPage) > 1 ? `${base}?history_page=${button.dataset.historyPage}` : base);
    });
  });
  bindInventoryLaunch("host-launch", "host-template", ansibleTemplates, { inventoryId: id, limit: host.name });
}

async function pageInventoryGroup(id, name) {
  if (!needTeam()) return;
  const state = inventoryGroupDetailState();
  const size = 50;
  const [item, group, templates] = await Promise.all([
    api("GET", `/api/v1/inventories/${encodeURIComponent(id)}`),
    api("GET", inventoryGroupDetailUrl(id, name, state)),
    can("operator") ? api("GET", "/api/v1/templates") : Promise.resolve([]),
  ]);
  const ansibleTemplates = (templates || []).filter((item) => item.tool === "ansible");
  const link = (groupName) => `<a href="#/inventories/${encodeURIComponent(id)}/groups/${encodeURIComponent(groupName)}">${esc(groupName)}</a>`;
  const parents = (group.parents || []).map(link).join(", ") || `<span class="small muted">${h("no_parent_groups")}</span>`;
  const vars = Array.isArray(group.effective_vars)
    ? group.effective_vars
    : Object.entries(group.vars || {}).map(([key, value]) => ({ name: key, value, origin: group.name }));
  const childTotal = Number(group.children_total) || 0;
  const childMatching = Number(group.children_matching) || 0;
  const childPageSize = Number(group.children_page_size) || 50;
  const childPages = Math.max(1, Math.ceil(childMatching / childPageSize));
  const allChildren = group.name === "all"
    && Number(group.group_total) > 1
    && childTotal + 1 >= Number(group.group_total);
  const children = group.children || [];
  const childTable = children.length
    ? inventoryGroupChildTable(children, id)
    : `<p class="small muted">${state.childSearch ? h("no_child_groups_match") : h("no_child_groups")}</p>`;
  const childPager = !allChildren && childPages > 1
    ? `<div class="row" id="child-group-pager"><button class="btn" type="button" data-child-page="${state.childPage - 1}"${state.childPage <= 1 ? " disabled" : ""}>${h("previous_page")}</button><span class="small muted">${h("page_of_pages", { page: state.childPage, pages: childPages })}</span><button class="btn" type="button" data-child-page="${state.childPage + 1}"${state.childPage >= childPages ? " disabled" : ""}>${h("next_page")}</button></div>`
    : "";
  const childTotalText = childMatching
    ? t("children_shown_of_total", { shown: children.length, total: childMatching })
    : state.childSearch ? t("no_child_groups_match") : t("no_child_groups");
  const childrenBlock = allChildren
    ? `<p><a class="btn pill" href="#/inventories/${encodeURIComponent(id)}?tab=groups">${h("all_groups_count", { count: childTotal })}</a></p>`
    : `<div class="filter-bar">
        <label class="field"><span>${h("search_child_groups")}</span><input class="search" id="child-group-search" type="search" value="${esc(state.childSearch)}" placeholder="${h("search_child_groups")}" aria-label="${h("search_child_groups")}" autocomplete="off"></label>
      </div>
      <p class="small muted" id="child-group-total" tabindex="-1" aria-live="polite">${esc(childTotalText)}</p>
      <div id="child-group-table">${childTable}</div>
      ${childPager}`;
  const totalPages = Math.max(1, Math.ceil(Number(group.total) / size));
  const pager = totalPages > 1
    ? `<div class="row" id="group-pager"><button class="btn" type="button" data-group-page="${state.page - 1}"${state.page <= 1 ? " disabled" : ""}>${h("previous_page")}</button><span class="small muted">${h("page_of_pages", { page: state.page, pages: totalPages })}</span><button class="btn" type="button" data-group-page="${state.page + 1}"${state.page >= totalPages ? " disabled" : ""}>${h("next_page")}</button></div>`
    : "";
  const hosts = group.hosts && group.hosts.length
    ? inventoryHostTable(group.hosts, { sort: "name" }, id)
    : `<p class="small muted">${h("no_hosts_yet")}</p>`;
  const launch = can("operator") ? inventoryLaunchCard("use_as_limit", ansibleTemplates, "use_as_limit", "group-launch", "group-template") : "";
  shell(group.name, `
    <p class="small muted"><a href="#/inventories/${encodeURIComponent(id)}">${h("back_to_inventory")}</a> · ${esc(item.name)}</p>
    <section class="card">
      <h2>${h("group")}</h2>
      <p><strong>${esc(group.name)}</strong></p>
      <p>${h("parent_groups")}: ${parents}</p>
    </section>
    <section class="card">
      <h2>${h("child_groups")} (${childTotal})</h2>
      ${childrenBlock}
    </section>
    <section class="card">
      <h2>${h("group_variables")}</h2>
      <p class="small muted">${h("secret_looking_variables_are_masked")}</p>
      ${variablesViewer(vars)}
    </section>
    <section class="card">
      <h2>${h("hosts")}</h2>
      <p class="small muted">${h("hosts_shown_of_total", { shown: (group.hosts || []).length, total: group.total })}</p>
      ${hosts}
      ${pager}
    </section>
    ${launch}`);
  bindVariablesViews();
  const rememberHash = (push = false) => {
    const next = inventoryGroupDetailHash(id, name, state);
    if (push) history.pushState({ idx: ((history.state && history.state.idx) || 0) + 1 }, "", next);
    else history.replaceState({ idx: (history.state && history.state.idx) || 0 }, "", next);
    appState.setShownHash(next);
  };
  if (!allChildren) {
    const search = document.querySelector("#child-group-search");
    const childTableNode = document.querySelector("#child-group-table");
    const childTotalNode = document.querySelector("#child-group-total");
    const childPagerNode = document.querySelector("#child-group-pager");
    const drawChildren = (data) => {
      const matching = Number(data.children_matching) || 0;
      const rows = data.children || [];
      childTableNode.innerHTML = rows.length
        ? inventoryGroupChildTable(rows, id)
        : `<p class="small muted">${state.childSearch ? h("no_child_groups_match") : h("no_child_groups")}</p>`;
      childTotalNode.textContent = matching
        ? t("children_shown_of_total", { shown: rows.length, total: matching })
        : state.childSearch ? t("no_child_groups_match") : t("no_child_groups");
      const pages = Math.max(1, Math.ceil(matching / childPageSize));
      if (childPagerNode) {
        childPagerNode.innerHTML = pages > 1
          ? `<button class="btn" type="button" data-child-page="${state.childPage - 1}"${state.childPage <= 1 ? " disabled" : ""}>${h("previous_page")}</button><span class="small muted">${h("page_of_pages", { page: state.childPage, pages })}</span><button class="btn" type="button" data-child-page="${state.childPage + 1}"${state.childPage >= pages ? " disabled" : ""}>${h("next_page")}</button>`
          : "";
      }
    };
    const loadChildren = async (focus) => {
      childTotalNode.textContent = t("loading");
      try {
        const data = await api("GET", inventoryGroupDetailUrl(id, name, state));
        const pages = Math.max(1, Math.ceil((Number(data.children_matching) || 0) / childPageSize));
        if (state.childPage > pages) {
          state.childPage = pages;
          rememberHash();
          return loadChildren(focus);
        }
        drawChildren(data);
        (focus ? document.querySelector(focus) : childPagerNode)?.focus();
      } catch (error) {
        childTotalNode.textContent = "";
        handle(error);
      }
    };
    search.addEventListener("input", () => {
      if (search.childTimer) clearTimeout(search.childTimer);
      search.childTimer = setTimeout(() => {
        state.childSearch = search.value.trim();
        state.childPage = 1;
        rememberHash();
        loadChildren("#child-group-search");
      }, 200);
    });
    if (childPagerNode) {
      childPagerNode.addEventListener("click", (event) => {
        const button = event.target.closest("[data-child-page]");
        if (!button || button.disabled) return;
        state.childPage = Number(button.dataset.childPage);
        rememberHash(true);
        loadChildren(`[data-child-page="${state.childPage}"]`);
      });
    }
  }
  document.querySelectorAll("[data-group-page]").forEach((button) => {
    button.addEventListener("click", () => {
      if (button.disabled) return;
      state.page = Number(button.dataset.groupPage);
      go(inventoryGroupDetailHash(id, name, state));
    });
  });
  bindInventoryLaunch("group-launch", "group-template", ansibleTemplates, { inventoryId: id, limit: group.name });
}

registerRedirect("#/inventories/new", "#/inventories?new=1");
registerRoute("#/inventories/:id/hosts/:name", (params) => pageInventoryHost(params.id, decodeURIComponent(params.name)));
registerRoute("#/inventories/:id/groups/:name", (params) => pageInventoryGroup(params.id, decodeURIComponent(params.name)));
registerRoute("#/inventories/:id", (params) => pageInventory(params.id));
registerRoute("#/inventories", pageInventories);
