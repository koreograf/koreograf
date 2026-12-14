"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { readCatalog } = require("./catalog.js");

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

test("NetBox notices show group collisions and duplicate host warnings", async () => {
  const { netboxNoticeText } = await load();
  const warning = netboxNoticeText(["web (device_roles, tags)"], ["Host_One (device netbox_id 1 kept, virtual_machine netbox_id 2 dropped)"]);
  assert.match(warning, /netbox_collisions/);
  assert.match(warning, /netbox_warnings/);
  assert.equal(netboxNoticeText([], []), "");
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
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  const de = readCatalog(join(__dirname, "..", "i18n", "inventories"), "de");
  i18n.setCatalog("de", de);
  const { inventoryGroupTable } = await load();
  const children = Array.from({ length: 65 }, (_, index) => `child_${String(index).padStart(2, "0")}`);
  const html = inventoryGroupTable([{ name: "big", host_count: 12, children }], "inv-1");
  const row = /<tbody>(.*)<\/tbody>/.exec(html)[1];
  assert.equal((row.match(/class="host-group-chip(?:\s|")/g) || []).length, 3);
  assert.match(row, />\+63<\/button>/);
  const aria = /aria-label="([^"]+)"/.exec(row)[1];
  assert.ok(aria.startsWith("+63:"), `the accessible name does not start with the visible +63: ${aria}`);
  assert.match(row, /href="#\/inventories\/inv-1\/groups\/child_00"/);
  assert.match(row, /href="#\/inventories\/inv-1\/groups\/child_01"/);
  assert.doesNotMatch(row, />child_02</);
  assert.match(row, /class="group-children-cell"/);
  const short = inventoryGroupTable([{ name: "app", host_count: 1, children: ["web"] }], "inv-1");
  assert.match(short, /href="#\/inventories\/inv-1\/groups\/web"/);
  assert.doesNotMatch(short, /host-group-more/);
  const empty = inventoryGroupTable([{ name: "web", host_count: 1, children: [] }], "inv-1");
  assert.match(empty, new RegExp(de.no_child_groups));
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

test("the constructed form writes YAML that reads back into the form", async () => {
  const { constructedFormToYaml, constructedStateFromYaml } = await load();
  const state = {
    limit: [
      { kind: "include", value: "web" },
      { kind: "intersect", value: "prod" },
      { kind: "exclude", value: "ghost" },
    ],
    groups: [
      {
        name: "web_only",
        members: [
          { type: "host", value: "web-1" },
          { type: "group", value: "prod" },
        ],
        custom: "",
      },
    ],
    compose: [{ name: "label", variable: "os_family", expression: "os_family" }],
    keyedGroups: [{ key: "os_family", prefix: "os", separator: "_" }],
  };
  const yaml = constructedFormToYaml(state);
  assert.match(yaml, /limit: "web:&prod:!ghost"/);
  assert.match(yaml, /web_only:/);
  const parsed = constructedStateFromYaml(yaml);
  assert.equal(parsed.representable, true);
  assert.deepEqual(parsed.state.limit, state.limit);
  assert.deepEqual(parsed.state.groups, state.groups);
  assert.deepEqual(parsed.state.compose, state.compose);
  assert.deepEqual(parsed.state.keyedGroups, state.keyedGroups);
});

test("constructed YAML the form cannot show stays available unchanged", async () => {
  const { constructedStateFromYaml } = await load();
  const sourceVars = "plugin: ansible.builtin.constructed\nstrict: true\nsource_vars:\n  region: eu\n";
  const source = constructedStateFromYaml(sourceVars);
  assert.equal(source.representable, false);
  assert.equal(source.raw, sourceVars);
  const parent = "plugin: ansible.builtin.constructed\nkeyed_groups:\n  - key: os_family\n    parent_group: systems\n";
  const keyed = constructedStateFromYaml(parent);
  assert.equal(keyed.representable, false);
  assert.equal(keyed.raw, parent);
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

test("a host with 78 groups keeps two chips and a plus control", async () => {
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", readCatalog(join(__dirname, "..", "i18n", "inventories"), "de"));
  const { inventoryHostTable } = await load();
  const groups = ["all", "ungrouped", ...Array.from({ length: 78 }, (_, index) => `group_${String(index).padStart(2, "0")}`)];
  const html = inventoryHostTable([{ name: "big-host", vars: { ansible_host: "10.20.0.1" }, groups }], { sort: "name" }, "inv-1");
  const row = /<tbody>(.*)<\/tbody>/.exec(html)[1];
  assert.equal((row.match(/class="host-group-chip(?:\s|")/g) || []).length, 3, "the row does not show two chips and the more control");
  assert.match(row, />\+76<\/button>/);
  const aria = /aria-label="([^"]+)"/.exec(row)[1];
  assert.ok(aria.startsWith("+76:"), `the accessible name does not start with the visible +76: ${aria}`);
  assert.match(row, /href="#\/inventories\/inv-1\/groups\/group_00"/);
  assert.match(row, /href="#\/inventories\/inv-1\/groups\/group_01"/);
  assert.doesNotMatch(row, />group_02</);
  assert.doesNotMatch(row, />all</);
  assert.doesNotMatch(row, />ungrouped</);
  assert.match(row, /class="mono host-address"/);
  assert.doesNotMatch(row, /<img/);
});

test("the host detail groups chips by prefix and adds a filter from eight groups", async () => {
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  const de = readCatalog(join(__dirname, "..", "i18n", "inventories"), "de");
  i18n.setCatalog("de", de);
  const { hostGroupDetail } = await load();
  const groups = ["all", "site_berlin", "site_paris", "env_prod", "env_test", "role_web", "role_db", "standalone", "service_api"];
  const detail = hostGroupDetail(groups, "inv-1");
  assert.match(detail, /<h3>site_<\/h3>/);
  assert.match(detail, /<h3>env_<\/h3>/);
  assert.match(detail, /<h3>role_<\/h3>/);
  assert.match(detail, new RegExp(`<h3>${de.other_groups}</h3>`));
  assert.match(detail, /id="host-group-filter"/);
  assert.match(detail, /href="#\/inventories\/inv-1\/groups\/site_berlin"/);
  assert.doesNotMatch(detail, />all</);
  assert.doesNotMatch(detail, /site_berlin, /);
  const few = hostGroupDetail(["site_berlin", "env_prod"], "inv-1");
  assert.doesNotMatch(few, /id="host-group-filter"/);
});

test("group names render as escaped text in chips", async () => {
  const { hostGroupChip, hostGroupDetail } = await load();
  const name = `<img src=x onerror="alert(1)">`;
  assert.doesNotMatch(hostGroupChip(name, "inv-1"), /<img/);
  assert.match(hostGroupChip(name, "inv-1"), /&lt;img/);
  assert.doesNotMatch(hostGroupDetail([name, `${name}_two`], "inv-1"), /<img/);
});

function deferredSend() {
  const requests = [];
  const send = (payload, signal) => new Promise((resolve, reject) => {
    const entry = { payload, signal, resolve, reject };
    requests.push(entry);
    signal.addEventListener("abort", () => {
      const error = new Error("aborted");
      error.name = "AbortError";
      reject(error);
    });
  });
  return { requests, send };
}

test("a constructed preview starts one newest request and aborts the old one", async () => {
  const { latestRequest } = await load();
  const { requests, send } = deferredSend();
  const queue = latestRequest(send);

  const first = queue.run({ id: "one" });
  assert.equal(requests.length, 1);
  const second = queue.run({ id: "two" });
  assert.equal(requests.length, 2);
  assert.equal(requests[0].signal.aborted, true);
  assert.equal(requests[1].signal.aborted, false);

  requests[0].resolve({ host_count: 1 });
  const old = await first;
  assert.equal(old.stale, true);

  requests[1].resolve({ host_count: 2 });
  const fresh = await second;
  assert.equal(fresh.stale, false);
  assert.deepEqual(fresh.result, { host_count: 2 });
});

test("a response that is not the newest cannot replace the newer preview", async () => {
  const { latestRequest } = await load();
  const { requests, send } = deferredSend();
  const queue = latestRequest(send);

  const first = queue.run({ id: "one" });
  const second = queue.run({ id: "two" });
  assert.equal(requests[0].signal.aborted, true);

  requests[1].resolve({ host_count: 2 });
  const fresh = await second;
  assert.equal(fresh.stale, false);
  assert.equal(fresh.result.host_count, 2);

  requests[0].resolve({ host_count: 1 });
  const old = await first;
  assert.equal(old.stale, true);
});
