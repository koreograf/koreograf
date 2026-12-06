"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { catalog } = require("./catalog.js");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

test("the runtime warning names a missing container runtime", async () => {
  const { environmentRuntimeWarning } = await load("features/templates.js");
  const cases = [
    ["auto", null, "ee", "this_execution_environment_is_ignored_until_docker_or"],
    ["auto", "", "ee", "this_execution_environment_is_ignored_until_docker_or"],
    ["auto", "docker", "ee", ""],
    ["auto", "podman", "ee", ""],
    ["auto", null, "", ""],
    ["docker", null, "ee", "an_execution_environment_is_set_but_neither_docker"],
    ["docker", "docker", "ee", ""],
    ["local", null, "ee", ""],
    ["", null, "ee", "this_execution_environment_is_ignored_until_docker_or"],
    [null, null, "ee", "this_execution_environment_is_ignored_until_docker_or"],
  ];
  for (const [mode, runtime, environmentId, want] of cases) {
    assert.equal(environmentRuntimeWarning(mode, runtime, environmentId), want, `${mode}/${runtime}/${environmentId}`);
  }
});

test("the playbook choice prefers the current path and falls back to the first book", async () => {
  const { playbookChoice } = await load("features/templates.js");
  assert.equal(playbookChoice(["a.yml", "b.yml"], "b.yml"), "b.yml");
  assert.equal(playbookChoice(["a.yml", "b.yml"], ""), "a.yml");
  assert.equal(playbookChoice(["a.yml"], "custom/path.yml"), "");
  assert.equal(playbookChoice([], ""), "");
  assert.equal(playbookChoice([], "x.yml"), "");
});

test("the template environments follow the selected tool", async () => {
  const { environmentsFor } = await load("features/templates.js");
  const environments = [
    { id: "a1", tool: "ansible" },
    { id: "t1", tool: "opentofu" },
    { id: "s1", tool: "shell" },
    { id: "any1", tool: "any" },
    { id: "legacy" },
  ];
  const ids = (tool) => environmentsFor(environments, tool).map((row) => row.id).join(",");
  assert.equal(ids("ansible"), "a1,any1,legacy");
  assert.equal(ids("opentofu"), "t1,any1,legacy");
  assert.equal(ids("shell"), "s1,any1,legacy");
});

test("the template credential kinds follow the tool", async () => {
  const { TOOL_CREDENTIAL_KINDS } = await load("core/template-fields.js");
  assert.deepEqual(TOOL_CREDENTIAL_KINDS.ansible, ["ssh", "vault"]);
  assert.deepEqual(TOOL_CREDENTIAL_KINDS.opentofu, ["aws", "azure", "gce", "vmware", "openstack", "kubernetes", "env"]);
  assert.deepEqual(TOOL_CREDENTIAL_KINDS.shell, ["ssh", "env"]);
});

test("the credential hint mentions vault only when the tool offers it", async () => {
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("en", catalog("en"));
  await i18n.setLang("en");
  const { credentialFields, credentialHintKey } = await load("core/template-fields.js");
  const en = catalog("en");
  const vaultHint = en.one_credential_of_each_kind_choose_vault_credentials;
  const plainHint = en.one_credential_of_each_kind;
  const credentials = [
    { id: "ssh-1", kind: "ssh", name: "Machine" },
    { id: "aws-1", kind: "aws", name: "Cloud" },
    { id: "vault-1", kind: "vault", name: "Secrets" },
  ];

  const ansible = credentialFields(credentials, [], "ansible");
  assert.ok(ansible.includes(vaultHint), "ansible lost the vault hint");
  assert.match(ansible, /id="template-credential-hint"/, "the hint has no id for the tool switch");
  assert.ok(credentialFields(credentials, [], "").includes(vaultHint), "the tool-less form lost the vault hint");
  for (const tool of ["opentofu", "shell"]) {
    const html = credentialFields(credentials, [], tool);
    assert.ok(!html.includes(vaultHint), `${tool} still mentions vault search`);
    assert.ok(html.includes(plainHint), `${tool} lost its short hint`);
  }

  const nothingToChoose = credentialFields([{ id: "vault-1", kind: "vault", name: "Secrets" }], [], "opentofu");
  assert.ok(!nothingToChoose.includes(vaultHint), "opentofu with nothing to choose mentions vault");
  assert.ok(!nothingToChoose.includes(plainHint), "opentofu with nothing to choose still shows a hint");
  assert.equal(credentialHintKey("ansible", []), "one_credential_of_each_kind_choose_vault_credentials");
  assert.equal(credentialHintKey("", []), "one_credential_of_each_kind_choose_vault_credentials");
  assert.equal(credentialHintKey("opentofu", ["aws"]), "one_credential_of_each_kind");
  assert.equal(credentialHintKey("shell", ["ssh"]), "one_credential_of_each_kind");
  assert.equal(credentialHintKey("opentofu", []), "");
});

test("the shared ansible fields keep the template control layout", async () => {
  const { ansibleFields, extraVarsField } = await load("core/template-fields.js");
  const html = ansibleFields({ job_type: "check", tags: "web", skip_tags: "slow", limit: "web", verbosity: 2, forks: 5, diff: true });
  assert.match(html, /class="field-row"/);
  assert.match(html, /<select class="fit" name="job_type">/);
  assert.match(html, /<select class="fit" name="verbosity">/);
  assert.match(html, /<input class="tiny" name="forks"/);
  assert.match(html, /<input name="diff" type="checkbox" checked>/);
  assert.match(html, /data-chips="tags"/);
  assert.match(html, /name="tags" value="web"/);
  assert.match(html, /<input class="fit" name="limit" value="web"/);
  assert.match(extraVarsField({ a: 1 }), /name="extra_vars"/);
  assert.match(extraVarsField({ a: 1 }, "node-extra"), /id="node-extra"/);
});

test("the shared credential picker filters a single node select by tool", async () => {
  const { credentialFields } = await load("core/template-fields.js");
  const html = credentialFields(launchCredentials, [], "ansible", { singleId: "node-credential" });
  assert.match(html, /<select class="fit" id="node-credential">/);
  assert.match(html, /value="ssh-1"/);
  assert.match(html, /value="vault-1"/);
  assert.doesNotMatch(html, /value="aws-1"/);
  assert.doesNotMatch(html, /value="netbox-1"/);
});

const launchCredentials = [
  { id: "ssh-1", kind: "ssh", name: "Machine" },
  { id: "vault-1", kind: "vault", name: "Secrets" },
  { id: "aws-1", kind: "aws", name: "Cloud" },
  { id: "netbox-1", kind: "netbox", name: "NetBox" },
];

async function openLaunch(tool, item, launchWithOptions = true, inventories = []) {
  const state = await load("core/state.js");
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  const main = document.createElement("main");
  main.className = "main";
  document.body.appendChild(main);
  const posts = [];
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "POST") {
      posts.push(JSON.parse(init.body));
      return { ok: true, status: 200, text: async () => JSON.stringify({ id: "job-1" }) };
    }
    const body = path.startsWith("/api/v1/credentials")
      ? launchCredentials
      : path.startsWith("/api/v1/inventories") ? inventories : [];
    return { ok: true, status: 200, text: async () => JSON.stringify(body) };
  };
  const { openLaunchPrompt } = await load("features/templates.js");
  await openLaunchPrompt({ id: `tpl-${tool}`, name: tool, tool, extra_vars: {}, spec: {}, ...item }, launchWithOptions);
  const dialog = document.querySelector("#launch-prompt");
  return { form: dialog.querySelector(".dialog-form"), posts };
}

async function openTemplateForm(item = null) {
  const state = await load("core/state.js");
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  const main = document.createElement("main");
  main.className = "main";
  document.body.appendChild(main);
  globalThis.fetch = async (path) => {
    const body = path.startsWith("/api/v1/runner") ? {} : [];
    return { ok: true, status: 200, text: async () => JSON.stringify(body) };
  };
  const { openTemplateDialog } = await load("features/templates.js");
  await openTemplateDialog(item);
  return document.querySelector("#template-dialog-form");
}

test("the tool select is the first field of the template form", async () => {
  const form = await openTemplateForm();
  const general = form.querySelector('[data-dialog-panel="general"]');
  const controls = general.querySelectorAll("*").filter((node) => ["INPUT", "SELECT", "TEXTAREA"].includes(node.tagName));
  assert.ok(controls.length, "the general tab has no fields");
  assert.equal(controls[0].getAttribute("name"), "tool");
});

test("prompt on launch selects every field and a cleared field narrows the list", async () => {
  const form = await openTemplateForm();
  const master = form.prompt_on_launch;
  assert.equal(master.checked, false, "a new template starts with no prompt fields");
  master.checked = true;
  master.dispatchEvent({ type: "change" });
  const fields = form.querySelectorAll('input[name="prompt_field"]');
  assert.ok(fields.length, "the prompt list is empty");
  assert.ok(fields.every((input) => input.checked), "select all did not tick every field");
  const limit = fields.find((input) => input.value === "limit");
  limit.checked = false;
  limit.dispatchEvent({ type: "change" });
  assert.equal(master.checked, false, "the master stayed checked after clearing a field");
  assert.equal(master.indeterminate, true, "the master did not show the partial selection");
});

test("the prompt payload stores a subset and leaves the select-all empty", async () => {
  const { promptFieldsForTool, promptFieldsPayload } = await load("features/templates.js");
  assert.deepEqual(promptFieldsPayload("ansible", ["limit"]), {
    prompt_on_launch: false,
    prompt_fields: ["limit"],
  });
  assert.deepEqual(promptFieldsPayload("ansible", promptFieldsForTool("ansible")), {
    prompt_on_launch: true,
    prompt_fields: [],
  });
  assert.deepEqual(promptFieldsPayload("shell", []), {
    prompt_on_launch: false,
    prompt_fields: [],
  });
});

test("the launch dialog offers only the credential kinds the tool uses", async () => {
  const cases = [
    ["ansible", ["ssh"], ["aws"], true],
    ["opentofu", ["aws"], ["ssh"], false],
    ["shell", ["ssh"], ["aws"], false],
  ];
  for (const [tool, visible, hidden, vault] of cases) {
    const { form } = await openLaunch(tool, { credential_ids: ["netbox-1"] });
    for (const kind of visible) {
      const field = form.querySelector(`[data-credential-field="${kind}"]`);
      assert.ok(field && !field.hidden, `${tool} does not offer ${kind}`);
    }
    for (const kind of hidden) {
      const field = form.querySelector(`[data-credential-field="${kind}"]`);
      assert.ok(field && field.hidden, `${tool} offers ${kind}`);
    }
    assert.equal(form.querySelector('[data-credential-kind="netbox"]'), null, `${tool} offers netbox`);
    assert.equal(form.querySelector("#template-vault-field").hidden, !vault, `${tool} vault field`);
    const legacy = form.querySelector("#template-legacy-credentials");
    assert.equal(legacy.hidden, false, `${tool} hides the stored netbox credential`);
    assert.match(legacy.innerHTML, /NetBox/, `${tool} does not show the stored netbox credential`);
  }
});

test("the launch dialog keeps the stored credentials in the payload", async () => {
  const { form, posts } = await openLaunch("ansible", { credential_ids: ["ssh-1", "vault-1", "netbox-1"] });
  form.extra_vars.value = "{}";
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(posts.length, 1, "the launch did not post");
  assert.deepEqual([...posts[0].credential_ids].sort(), ["netbox-1", "ssh-1", "vault-1"]);
});

test("the launch dialog names the template and shows the inventory", async () => {
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", catalog("de"));
  try {
    await openLaunch("ansible", {
      name: "Deploy web",
      inventory_id: "inv-1",
      spec: { job_type: "run", tags: "", skip_tags: "", limit: "" },
    }, false, [{ id: "inv-1", name: "Web hosts" }]);
    const dialog = document.querySelector("#launch-prompt");
    assert.match(dialog.querySelector("h2").innerHTML, /Deploy web/, "the launch title does not name the template");
    assert.match(dialog.querySelector("#launch-inventory").innerHTML, /Web hosts/, "the launch dialog does not show the inventory");
    assert.equal(dialog.querySelector('select[name="inventory_id"]'), null, "the inventory became an unprompted field");
    dialog.remove();
  } finally {
    i18n.setCatalog("de");
  }
});

test("a partial prompt shows and posts only the listed fields", async () => {
  const { form, posts } = await openLaunch("ansible", {
    prompt_on_launch: false,
    prompt_fields: ["limit"],
    inventory_id: "inv-1",
    extra_vars: { keep: "template" },
    spec: { job_type: "run", tags: "ping", limit: "web" },
  }, false);
  assert.equal(form.querySelector('select[name="inventory_id"]'), null, "the inventory is prompted");
  assert.equal(form.querySelector("[data-credential-field]"), null, "credentials are prompted");
  assert.equal(form.querySelector('textarea[name="extra_vars"]'), null, "extra vars are prompted");
  assert.equal(form.querySelector('input[name="tags"]'), null, "tags are prompted");
  assert.equal(form.querySelector('select[name="job_type"]'), null, "the job type is prompted");
  const limit = form.querySelector('input[name="limit"]');
  assert.equal(limit.value, "web", "the limit is not pre-filled");
  limit.value = "db";
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(posts.length, 1, "the launch did not post");
  assert.deepEqual(posts[0], { extra_vars: {}, spec: { limit: "db" } });
});

test("a prompt list wins over an enabled master flag", async () => {
  const { form } = await openLaunch("ansible", {
    prompt_on_launch: true,
    prompt_fields: ["limit"],
    spec: { job_type: "run", tags: "ping", limit: "web" },
  }, false);
  assert.ok(form.querySelector('input[name="limit"]'), "the listed limit is missing");
  assert.equal(form.querySelector('input[name="tags"]'), null, "tags are not in the prompt list");
  assert.equal(form.querySelector('select[name="inventory_id"]'), null, "the inventory is not in the prompt list");
});

test("a full prompt keeps at most four inputs before Advanced", async () => {
  const { form } = await openLaunch("ansible", { prompt_on_launch: true, extra_vars: {} });
  const body = form.querySelector(".dialog-body");
  const advanced = body.querySelector("#launch-advanced");
  assert.ok(advanced, "the full prompt has no Advanced disclosure");
  const controls = body.querySelectorAll("input, select, textarea")
    .filter((node) => !advanced.contains(node))
    .filter((node) => node.getAttribute("type") !== "hidden" && !node.hidden && !node.closest("[hidden]"));
  assert.ok(controls.length <= 4, `the launch dialog shows ${controls.length} inputs before Advanced`);
  assert.ok(controls.some((node) => node.getAttribute("name") === "inventory_id"), "the inventory left the common fields");
  assert.ok(controls.some((node) => node.getAttribute("name") === "limit"), "the limit left the common fields");
  assert.ok(advanced.contains(form.querySelector('textarea[name="extra_vars"]')), "extra vars are not behind Advanced");
});

test("a single prompt field stays visible without Advanced", async () => {
  const { form } = await openLaunch("ansible", {
    prompt_on_launch: false,
    prompt_fields: ["limit"],
    spec: { job_type: "run", tags: "ping", limit: "web" },
  }, false);
  assert.ok(form.querySelector('input[name="limit"]'), "the prompted limit is missing");
  assert.equal(form.querySelector("#launch-advanced"), null, "a single prompted field is hidden behind Advanced");
});

test("the template help text does not mention a pill", async () => {
  for (const language of ["de", "en"]) {
    const found = Object.entries(catalog(language)).filter(([, value]) => /pill|pille/i.test(value));
    assert.deepEqual(found, [], `${language} still names a pill`);
  }
});

test("the template validation errors map to their fields", async () => {
  const { ERROR_FIELD } = await load("core/forms.js");
  const expected = {
    tool_is_ansible_opentofu_or_shell: "tool",
    project_is_missing: "project_id",
    execution_environment_is_missing: "environment_id",
    the_execution_environment_is_for_another_tool: "environment_id",
    action_is_plan_or_apply: "action",
    ansible_needs_a_playbook_as_the_entry: "entrypoint",
    opentofu_needs_a_module_directory: "entrypoint",
    shell_needs_a_path_or_spec_script: "entrypoint",
    the_entry_path_must_be_relative_and_must: "entrypoint",
    extra_variables_must_be_a_json_object: "extra_vars",
    "template.vars_not_objects": "extra_vars",
  };
  for (const [key, field] of Object.entries(expected)) {
    assert.equal(ERROR_FIELD[key], field, key);
  }
});

test("the vault picker adds by search and removes a pill", async () => {
  const { bindVaultPicker } = await load("core/template-fields.js");
  const form = document.createElement("form");
  form.innerHTML = '<div id="vault-pills"></div><input id="vault-search"><div id="vault-options"></div>';
  document.body.appendChild(form);
  const credentials = Array.from({ length: 30 }, (_item, index) => ({
    id: `vault-${index}`,
    kind: "vault",
    name: index === 3 ? "Alpha vault" : index === 17 ? "Beta vault" : `Vault ${index}`,
  }));
  const picker = bindVaultPicker(form, credentials, [], false);
  const search = form.querySelector("#vault-search");
  const pills = form.querySelector("#vault-pills");
  assert.equal(picker.ids().length, 0, "pills did not start empty");

  search.value = "alpha";
  search.dispatchEvent({ type: "input" });
  search.dispatchEvent({ type: "keydown", key: "Enter" });
  assert.equal(picker.ids().join(","), "vault-3", "search did not add the highlighted vault");

  search.value = "beta";
  search.dispatchEvent({ type: "input" });
  search.dispatchEvent({ type: "keydown", key: "Enter" });
  assert.equal(picker.ids().join(","), "vault-3,vault-17", "second search did not append");

  const removeButton = pills.querySelector(".chip-remove");
  pills.dispatchEvent({ type: "click", target: removeButton });
  assert.equal(picker.ids().join(","), "vault-17", "remove did not drop the first pill");

  const before = picker.ids().join(",");
  search.value = "";
  search.dispatchEvent({ type: "keydown", key: "Backspace" });
  assert.equal(picker.ids().join(","), before, "Backspace removed a pill");

  const readonlyForm = document.createElement("form");
  readonlyForm.innerHTML = '<div id="vault-pills"></div>';
  const readonly = bindVaultPicker(readonlyForm, credentials, ["vault-3"], true);
  assert.equal(readonly.ids().join(","), "vault-3", "read-only picker lost the selected vault");
  const readonlyPills = readonlyForm.querySelector("#vault-pills");
  assert.match(readonlyPills.innerHTML, /Alpha vault/);
  assert.doesNotMatch(readonlyPills.innerHTML, /chip-remove/);
});
