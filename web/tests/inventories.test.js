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

test("the group list state keeps search and page in the hash", async () => {
  const { inventoryGroupState, inventoryGroupUrl, inventoryHostHash } = await load();
  globalThis.location.hash = "#/inventories/inv-1?tab=groups&gq=web&gpage=3&gsize=25";
  assert.deepEqual(inventoryGroupState(), { groupPage: 3, groupSearch: "web", groupSize: 25 });
  assert.equal(
    inventoryGroupUrl("inv-1", { groupPage: 3, groupSearch: "a&b", groupSize: 25 }),
    "/api/v1/inventories/inv-1/groups?page=3&page_size=25&search=a%26b"
  );
  assert.equal(
    inventoryHostHash("inv-1", { page: 1, search: "", group: "", size: 50, sort: "name", tab: "groups", groupPage: 3, groupSearch: "web", groupSize: 25 }),
    "#/inventories/inv-1?gq=web&gpage=3&gsize=25&tab=groups"
  );
  globalThis.location.hash = "#/inventories/inv-1";
  assert.deepEqual(inventoryGroupState(), { groupPage: 1, groupSearch: "", groupSize: 50 });
});

test("the group page keeps child paging in the URL and the child table lists names", async () => {
  const { inventoryGroupDetailState, inventoryGroupDetailHash, inventoryGroupDetailUrl, inventoryGroupChildTable } = await load();
  globalThis.location.hash = "#/inventories/inv-1/groups/big?page=2&child_page=3&child_q=web";
  assert.deepEqual(inventoryGroupDetailState(), { page: 2, childPage: 3, childSearch: "web" });
  assert.equal(
    inventoryGroupDetailHash("inv-1", "big", { page: 2, childPage: 3, childSearch: "web" }),
    "#/inventories/inv-1/groups/big?page=2&child_page=3&child_q=web"
  );
  assert.equal(
    inventoryGroupDetailUrl("inv-1", "big", { page: 1, childPage: 2, childSearch: "a&b" }),
    "/api/v1/inventories/inv-1/groups/big?page=1&page_size=50&children_page=2&children_page_size=50&children_search=a%26b"
  );
  const table = inventoryGroupChildTable(["web-1", "web-2"], "inv-1");
  assert.match(table, /href="#\/inventories\/inv-1\/groups\/web-1"/);
  assert.match(table, /href="#\/inventories\/inv-1\/groups\/web-2"/);
  assert.equal(inventoryGroupChildTable([], "inv-1"), "");
  globalThis.location.hash = "#/inventories/inv-1";
});

test("a group with 65 children keeps two chips and a plus control", async () => {
  const { inventoryGroupTable } = await load();
  const children = Array.from({ length: 65 }, (_, index) => `child_${String(index).padStart(2, "0")}`);
  const html = inventoryGroupTable([{ name: "big", host_count: 12, children }], "inv-1");
  const row = /<tbody>(.*)<\/tbody>/.exec(html)[1];
  assert.equal((row.match(/class="host-group-chip(?:\s|")/g) || []).length, 3);
  assert.match(row, />\+63<\/button>/);
  assert.match(row, /href="#\/inventories\/inv-1\/groups\/child_00"/);
  assert.match(row, /href="#\/inventories\/inv-1\/groups\/child_01"/);
  assert.doesNotMatch(row, />child_02</);
  assert.match(row, /class="group-children-cell"/);
  const short = inventoryGroupTable([{ name: "app", host_count: 1, children: ["web"] }], "inv-1");
  assert.match(short, /href="#\/inventories\/inv-1\/groups\/web"/);
  assert.doesNotMatch(short, /host-group-more/);
  const empty = inventoryGroupTable([{ name: "web", host_count: 1, children: [] }], "inv-1");
  assert.match(empty, /no_child_groups/);
});
