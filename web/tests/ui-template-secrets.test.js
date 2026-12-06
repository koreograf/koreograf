"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { catalog } = require("./catalog.js");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);
const tick = () => new Promise((resolve) => setImmediate(resolve));
const settle = async () => {
  for (let index = 0; index < 6; index += 1) await tick();
};

function reply(body) {
  return { ok: true, status: 200, text: async () => JSON.stringify(body) };
}

async function mount() {
  const state = await load("core/state.js");
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", catalog("de"));
  i18n.setCatalog("en", catalog("en"));
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  const calls = [];
  const template = {
    id: "tpl-1",
    name: "Deploy",
    description: "",
    tool: "shell",
    project_id: null,
    inventory_id: null,
    credential_id: null,
    credential_ids: [],
    environment_id: null,
    no_environment: false,
    entrypoint: "",
    extra_vars: { db_password: "hunter2", keep: "visible" },
    spec: { script: "true" },
    created_at: "2026-01-01T00:00:00Z",
    update_on_launch: true,
    prompt_on_launch: false,
    prompt_fields: [],
    group_id: null,
    fact_cache: false,
  };
  globalThis.fetch = async (path, init = {}) => {
    calls.push({
      method: init.method || "GET",
      path,
      body: init.body ? JSON.parse(init.body) : null,
    });
    if (path === "/api/v1/templates") return reply([template]);
    if (path === "/api/v1/runner") {
      return reply({
        runner_mode: "auto",
        runtime: null,
        container_image: false,
        local_tools: {},
        default_environment_ansible: "",
        default_environment_opentofu: "",
        default_environment_shell: "",
      });
    }
    if (path === `/api/v1/templates/${template.id}` && init.method === "PUT") return reply(template);
    return reply([]);
  };
  const router = await load("core/router.js");
  await load("features/templates.js");
  location.hash = `#/templates?edit=${template.id}`;
  await router.matchRoute("#/templates").handler();
  return { calls, template };
}

test("secret-looking extra var keys are found at any depth", async () => {
  const { secretExtraVarKeys } = await load("features/templates.js");
  assert.deepEqual(secretExtraVarKeys({
    keep: "visible",
    nested: { API_TOKEN: "token", client_secret: "secret" },
    items: [{ db_password: "hunter2" }],
  }), ["API_TOKEN", "client_secret", "db_password"]);
  assert.deepEqual(secretExtraVarKeys({ credential_id: "id", token_name: "name", pass: "secret" }), ["pass"]);
  assert.deepEqual(secretExtraVarKeys({ plain: "value" }), []);
});

test("saving a template with secret-looking extra var keys shows a warning first", async () => {
  const { calls, template } = await mount();
  const dialog = document.querySelector("#template-dialog");
  assert.ok(dialog, "the template editor did not open");
  const form = dialog.querySelector(".dialog-form");
  form.entrypoint.setCustomValidity = () => {};
  form.entrypoint.reportValidity = () => true;
  form.extra_vars.value = JSON.stringify({ db_password: "hunter2", nested: { api_token: "token" }, keep: "visible" });
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  await settle();

  const warning = document.querySelector("#confirm-dialog");
  assert.ok(warning, "saving did not show the secret warning");
  assert.match(warning.innerHTML, /db_password/);
  assert.match(warning.innerHTML, /api_token/);
  assert.match(warning.innerHTML, /Vault/);
  assert.equal(calls.filter((call) => call.method === "PUT").length, 0, "the template was saved before confirming the warning");

  warning.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  await settle();
  assert.equal(calls.filter((call) => call.method === "PUT").length, 0, "cancelling the warning still saved the template");

  form.dispatchEvent({ type: "submit", preventDefault() {} });
  await settle();
  document.querySelector("#confirm-dialog .dialog-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await settle();
  const puts = calls.filter((call) => call.method === "PUT");
  assert.equal(puts.length, 1, "confirming the warning did not save the template");
  assert.equal(puts[0].path, `/api/v1/templates/${template.id}`);
  assert.equal(puts[0].body.extra_vars.db_password, "hunter2");
  assert.equal(puts[0].body.extra_vars.nested.api_token, "token");
  assert.equal(puts[0].body.extra_vars.keep, "visible");
});
