"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = () => import(pathToFileURL(join(__dirname, "..", "js", "features", "inventories.js")).href);

function control(value, checked = false) {
  return {
    value,
    checked,
    attributes: {},
    setAttribute(name, item) { this.attributes[name] = String(item); },
    removeAttribute(name) { delete this.attributes[name]; },
    getAttribute(name) { return this.attributes[name] ?? null; },
  };
}

function sourceCard(kind, values = {}) {
  const single = {
    "[name=source_name]": control(values.name || ""),
    "[name=body]": control(values.body || ""),
    "[name=project_id]": control(values.project_id || ""),
    "[name=path]": control(values.path || ""),
    "[name=credential_id]": control(values.credential_id || ""),
    "[name=group_names_raw]": control("", values.group_names_raw),
    "[name=load_config_context]": control("", values.load_config_context),
    "[name=max_hosts]": control(values.max_hosts ?? ""),
    "[name=validate_certs]": control("", values.validate_certs),
    "[name=virtual_machines]": control("", values.virtual_machines),
  };
  return {
    dataset: { kind },
    querySelector(selector) {
      return single[selector];
    },
    querySelectorAll(selector) {
      if (selector === "[name=group_by]:checked") return (values.group_by || []).map((value) => control(value, true));
      if (selector === "[data-filter-row]") return values.filters || [];
      return [];
    },
  };
}

function filterRow(key, value) {
  const controls = {
    "[data-filter-key]": control(key),
    "[data-filter-key-custom]": control(""),
    "[data-filter-value]": control(value),
  };
  return {
    querySelector(selector) {
      return controls[selector];
    },
  };
}

test("the host history table links the job and shows the role result", async () => {
  const { hostHistoryTable } = await load();
  const html = hostHistoryTable([
    {
      time: "2026-01-01T00:00:00Z",
      job_id: "job-1",
      job_name: "Patch web",
      playbook: "site.yml",
      role: "web",
      result: "changed",
    },
  ]);
  assert.match(html, /href="#\/jobs\/job-1"/);
  assert.match(html, /Patch web/);
  assert.match(html, /site.yml/);
  assert.match(html, />web</);
  assert.match(html, /class="pill changed"/);
  assert.equal(hostHistoryTable([]), `<p class="small muted">no_run_history</p>`);
});

test("a masked vaulted file never shows its value in the variable view", async () => {
  const { effectiveVariablesYaml, effectiveVariablesJson } = await load();
  const vars = [
    { name: "accounts_users", value: "ada", origin: "all" },
    { name: "group_vars/all/vault.yml", value: "••••••", origin: "all", masked: true },
  ];
  const yaml = effectiveVariablesYaml(vars);
  assert.match(yaml, /accounts_users/);
  assert.match(yaml, /group_vars\/all\/vault\.yml/);
  assert.match(yaml, /••••••/);
  assert.doesNotMatch(yaml, /ANSIBLE_VAULT/);
  assert.doesNotMatch(effectiveVariablesJson(vars), /ANSIBLE_VAULT/);
});

test("the inventory list filter matches names and source details", async () => {
  const { inventoryMatches } = await load();
  const item = {
    name: "Production",
    sources: [{ kind: "project", name: "Git", source: { path: "hosts.ini" } }],
  };
  assert.equal(inventoryMatches(item, [], ""), true);
  assert.equal(inventoryMatches(item, [], "production"), true);
  assert.equal(inventoryMatches(item, [], "hosts.ini"), true);
  assert.equal(inventoryMatches(item, [], "staging"), false);
});

test("the host list state falls back to the first page and default size", async () => {
  const { inventoryHostState } = await load();
  assert.deepEqual(inventoryHostState("#/inventories/inv-1"), {
    page: 1,
    search: "",
    group: "",
    size: 50,
    sort: "name",
    tab: "hosts",
  });
  assert.deepEqual(inventoryHostState("#/inventories/inv-1?page=0&size=500&tab=unknown"), {
    page: 1,
    search: "",
    group: "",
    size: 50,
    sort: "name",
    tab: "hosts",
  });
});

test("the host hash keeps only filters that differ from the defaults", async () => {
  const { inventoryHostHash } = await load();
  assert.equal(inventoryHostHash("inv-1", { page: 1, search: "", group: "", size: 50, sort: "name", tab: "hosts" }), "#/inventories/inv-1");
  assert.equal(
    inventoryHostHash("inv-1", { page: 2, search: "web", group: "apps", size: 100, sort: "-address", tab: "groups" }),
    "#/inventories/inv-1?page=2&q=web&group=apps&size=100&sort=-address&tab=groups"
  );
});

test("the host request carries paging, search and sorting", async () => {
  const { inventoryHostUrl } = await load();
  assert.equal(inventoryHostUrl("inv-1", { page: 1, search: "", group: "", size: 50, sort: "name" }), "/api/v1/inventories/inv-1/hosts?page=1&page_size=50&sort=name");
  assert.equal(inventoryHostUrl("inv-1", { page: 3, search: "a&b", group: "apps", size: 100, sort: "-address" }), "/api/v1/inventories/inv-1/hosts?page=3&page_size=100&search=a%26b&group=apps&sort=-address");
});

test("a NetBox source draft keeps the filters and defaults", async () => {
  const { readSourceDraft } = await load();
  const card = sourceCard("netbox", {
    name: " NetBox ",
    credential_id: "cred-1",
    group_by: ["sites", "tags"],
    load_config_context: true,
    max_hosts: "0",
    validate_certs: true,
    filters: [filterRow("site", "berlin"), filterRow("status", "active"), filterRow("", "ignored")],
  });
  assert.deepEqual(readSourceDraft(card), {
    kind: "netbox",
    name: "NetBox",
    credential_id: "cred-1",
    group_by: ["sites", "tags"],
    group_names_raw: false,
    load_config_context: true,
    max_hosts: 2000,
    query_filters: ["site=berlin", "status=active"],
    validate_certs: true,
    virtual_machines: false,
  });
});

test("an empty NetBox filter value is marked invalid and kept", async () => {
  const { markEmptyFilters } = await load();
  const empty = filterRow("status", "");
  const filled = filterRow("site", "berlin");
  const skipped = filterRow("", "ignored");
  const card = sourceCard("netbox", { filters: [empty, filled, skipped] });
  assert.equal(markEmptyFilters(card), false);
  assert.equal(empty.querySelector("[data-filter-value]").getAttribute("aria-invalid"), "true");
  assert.equal(filled.querySelector("[data-filter-value]").getAttribute("aria-invalid"), null);
  assert.equal(skipped.querySelector("[data-filter-value]").getAttribute("aria-invalid"), null);
  assert.equal(markEmptyFilters(sourceCard("netbox", { filters: [filterRow("status", "active")] })), true);
});

test("a project source draft carries the project and inventory file", async () => {
  const { readSourceDraft } = await load();
  const card = sourceCard("project", { name: "Git", project_id: "proj-1", path: "hosts.ini" });
  assert.deepEqual(readSourceDraft(card), {
    kind: "project",
    name: "Git",
    project_id: "proj-1",
    path: "hosts.ini",
  });
});

function constructedCard(values = {}) {
  return {
    querySelector(selector) {
      if (selector === "[name=body]") return control(values.body || "");
      return null;
    },
    querySelectorAll(selector) {
      if (selector === "[name=input_ids] option:checked") {
        return (values.input_ids || []).map((value) => ({ value }));
      }
      return [];
    },
  };
}

test("a constructed draft reads its inputs and YAML", async () => {
  const { readConstructedDraft } = await load();
  const draft = readConstructedDraft(
    constructedCard({
      input_ids: ["inventory-1", "inventory-2"],
      body: "plugin: ansible.builtin.constructed\nlimit: web\n",
    }),
  );
  assert.deepEqual(draft, {
    kind: "constructed",
    input_ids: ["inventory-1", "inventory-2"],
    body: "plugin: ansible.builtin.constructed\nlimit: web\n",
  });
});

test("a constructed inventory never shows the sync action", async () => {
  const { canSyncInventory } = await load();
  assert.equal(
    canSyncInventory({
      source_kind: "constructed",
      sources: [{ kind: "project" }],
    }),
    false,
  );
});
