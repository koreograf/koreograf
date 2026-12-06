"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);
const tick = () => new Promise((resolve) => setImmediate(resolve));

async function setup() {
  const state = await load("core/state.js");
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", {
    apply: "Apply",
    opentofu_apply_confirmation_title: "Apply OpenTofu?",
    opentofu_apply_confirmation_body: 'Start OpenTofu apply for "{name}"?',
  });
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  return state;
}

test("only an OpenTofu apply asks for confirmation", async () => {
  await setup();
  const { confirmTofuApply } = await load("core/tofu.js");
  const answer = confirmTofuApply({ name: "apply-prod" });
  const dialog = document.querySelector("#tofu-apply-confirm");
  assert.ok(dialog, "the confirmation has no stable id");
  assert.match(dialog.innerHTML, /Apply OpenTofu\?/);
  assert.match(dialog.innerHTML, /apply-prod/);
  assert.match(dialog.innerHTML, /Apply/);
  dialog.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  assert.equal(await answer, false, "cancel did not resolve false");

  const confirmed = confirmTofuApply({ name: "apply-prod" });
  const form = document.querySelector("#tofu-apply-confirm").querySelector(".dialog-form");
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  assert.equal(await confirmed, true, "confirm did not resolve true");
  await tick();
  assert.equal(document.querySelector("#tofu-apply-confirm"), null, "confirm did not close the dialog");
});

test("the launch dialog waits for the OpenTofu confirmation", async () => {
  await setup();
  const { openLaunchPrompt } = await load("features/templates.js");
  let posts = 0;
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "POST") {
      posts += 1;
      return { ok: true, status: 200, text: async () => JSON.stringify({ id: "job-1" }) };
    }
    return { ok: true, status: 200, text: async () => "[]" };
  };
  const item = { id: "tofu-1", name: "apply-prod", tool: "opentofu", extra_vars: {}, spec: { action: "apply" } };
  await openLaunchPrompt(item, true);
  let dialog = document.querySelector("#launch-prompt");
  assert.ok(dialog, "the launch dialog did not open");
  const form = dialog.querySelector(".dialog-form");
  form.extra_vars.value = "{}";
  const button = form.querySelector('button[type="submit"]');

  form.dispatchEvent({ type: "submit", preventDefault() {} });
  let confirm = document.querySelector("#tofu-apply-confirm");
  assert.ok(confirm, "the OpenTofu launch did not ask for confirmation");
  confirm.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  await tick();
  await tick();
  assert.equal(posts, 0, "cancel still launched a job");
  assert.ok(document.querySelector("#launch-prompt"), "cancel closed the launch form");
  assert.equal(form.extra_vars.value, "{}");
  assert.equal(button.disabled, false, "cancel left the launch button disabled");

  form.dispatchEvent({ type: "submit", preventDefault() {} });
  confirm = document.querySelector("#tofu-apply-confirm");
  assert.ok(confirm, "the retried OpenTofu launch did not ask for confirmation");
  confirm.querySelector(".dialog-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  await tick();
  assert.equal(posts, 1, "confirm did not launch exactly one job");
  assert.equal(document.querySelector("#launch-prompt"), null, "confirm did not close the launch form");
  assert.equal(location.hash, "#/jobs/job-1", "confirm did not open the new job");
});

test("the template list opens the launch dialog before an OpenTofu apply", async () => {
  await setup();
  const router = await load("core/router.js");
  await load("features/templates.js");
  const templates = [{ id: "tofu-1", name: "apply-prod", tool: "opentofu", spec: { action: "apply" } }];
  let posts = 0;
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "POST") {
      posts += 1;
      return { ok: true, status: 200, text: async () => JSON.stringify({ id: "job-1" }) };
    }
    const body = path.startsWith("/api/v1/templates") ? templates : [];
    return { ok: true, status: 200, text: async () => JSON.stringify(body) };
  };
  location.hash = "#/templates";
  await router.matchRoute("#/templates").handler();
  document.querySelector('[data-launch="tofu-1"]').dispatchEvent({ type: "click" });
  await tick();
  const launch = document.querySelector("#launch-prompt");
  assert.ok(launch, "the template list launch did not open the launch dialog");
  assert.equal(posts, 0, "the template launch posted before confirming");
  launch.querySelector(".dialog-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  assert.ok(document.querySelector("#tofu-apply-confirm"), "the launch skipped the OpenTofu confirmation");
  assert.equal(posts, 0, "the template launch posted before confirming the apply");
  document.querySelector("#tofu-apply-confirm .dialog-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  await tick();
  assert.equal(posts, 1, "the confirmed launch did not post");
});

test("the workflow list confirms an OpenTofu apply before posting", async () => {
  await setup();
  const router = await load("core/router.js");
  await load("features/workflows/index.js");
  const templates = [{ id: "apply", name: "apply-prod", tool: "opentofu", spec: { action: "apply" } }];
  const workflows = [{ id: "w1", name: "Deploy", description: "", graph: { nodes: [{ id: "n1", template_id: "apply" }], edges: [] } }];
  let posts = 0;
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "POST") {
      posts += 1;
      return { ok: true, status: 200, text: async () => JSON.stringify({ id: "run-1" }) };
    }
    let body = [];
    if (path.startsWith("/api/v1/workflows")) body = workflows;
    else if (path.startsWith("/api/v1/templates")) body = templates;
    return { ok: true, status: 200, text: async () => JSON.stringify(body) };
  };
  location.hash = "#/workflows";
  await router.matchRoute("#/workflows").handler();
  document.querySelector('[data-launch="w1"]').dispatchEvent({ type: "click" });
  await tick();
  assert.ok(document.querySelector("#tofu-apply-confirm"), "the workflow list launch skipped the confirmation");
  assert.equal(posts, 0, "the workflow list launch posted before confirming");
  document.querySelector("#tofu-apply-confirm").dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  await tick();
  await tick();
  assert.equal(posts, 0, "cancel still launched the workflow");
});

test("the workflow editor confirms an OpenTofu apply before launching", async () => {
  await setup();
  const { mountEditor } = await load("features/workflows/editor.js");
  const templates = [{ id: "apply", name: "apply-prod", tool: "opentofu", spec: { action: "apply" } }];
  const workflow = {
    id: "w1",
    name: "Deploy",
    description: "",
    graph: { nodes: [{ id: "n1", template_id: "apply", name: "Apply", x: 20, y: 20 }], edges: [] },
  };
  let puts = 0;
  let posts = 0;
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "PUT") puts += 1;
    if (init && init.method === "POST") posts += 1;
    return { ok: true, status: 200, text: async () => JSON.stringify({ id: "run-1" }) };
  };
  mountEditor(workflow, templates, false, {}, { inventories: [], credentials: [] }, {});
  document.querySelector("#wf-launch").dispatchEvent({ type: "click" });
  await tick();
  assert.ok(document.querySelector("#tofu-apply-confirm"), "the workflow editor launch skipped the confirmation");
  assert.equal(puts + posts, 0, "the workflow editor launch saved or posted before confirming");
  document.querySelector("#tofu-apply-confirm .dialog-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  await tick();
  await tick();
  assert.equal(puts, 0, "the confirmed editor launch persisted a clean graph");
  assert.equal(posts, 1, "the confirmed editor launch did not post");

  document.querySelector('[data-id="n1"]').dispatchEvent({ type: "keydown", key: "ArrowRight", preventDefault() {} });
  location.hash = "#/workflows/w1";
  document.querySelector("#wf-launch").dispatchEvent({ type: "click" });
  await tick();
  document.querySelector("#workflow-launch-dialog [data-launch-save]").dispatchEvent({ type: "click" });
  await tick();
  assert.ok(document.querySelector("#tofu-apply-confirm"), "the dirty launch skipped the confirmation");
  document.querySelector("#tofu-apply-confirm .dialog-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  await tick();
  await tick();
  assert.equal(puts, 1, "the confirmed save and launch did not save");
  assert.equal(posts, 2, "the confirmed save and launch did not post");
});

test("the launch dialog offers the OpenTofu action and defaults to the template", async () => {
  await setup();
  const { openLaunchPrompt } = await load("features/templates.js");
  let posted = null;
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "POST") {
      posted = JSON.parse(init.body);
      return { ok: true, status: 200, text: async () => JSON.stringify({ id: "job-1" }) };
    }
    return { ok: true, status: 200, text: async () => "[]" };
  };
  const item = { id: "tofu-plan", name: "plan-prod", tool: "opentofu", extra_vars: {}, spec: { action: "plan" } };
  await openLaunchPrompt(item, true);
  const form = document.querySelector("#launch-prompt").querySelector(".dialog-form");
  assert.ok(form.action, "the OpenTofu launch dialog has no action select");
  assert.equal(form.action.value, "plan", "the select did not start on the template action");
  form.extra_vars.value = "{}";
  form.action.value = "apply";
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  const confirm = document.querySelector("#tofu-apply-confirm");
  assert.ok(confirm, "choosing apply did not ask for confirmation");
  confirm.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  await tick();
  await tick();
  assert.equal(posted, null, "cancelling the apply confirmation started a job");
  assert.ok(document.querySelector("#launch-prompt"), "cancelling the confirmation closed the launch form");

  form.dispatchEvent({ type: "submit", preventDefault() {} });
  document.querySelector("#tofu-apply-confirm .dialog-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  await tick();
  assert.ok(posted, "the confirmed apply did not post");
  assert.deepEqual(posted.spec, { action: "apply" }, "the launch did not send the chosen action");
  assert.equal(posted.launch_with_options, true);
});

test("launching a plan does not ask for confirmation", async () => {
  await setup();
  const { openLaunchPrompt } = await load("features/templates.js");
  let posted = null;
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "POST") {
      posted = JSON.parse(init.body);
      return { ok: true, status: 200, text: async () => JSON.stringify({ id: "job-1" }) };
    }
    return { ok: true, status: 200, text: async () => "[]" };
  };
  const item = { id: "tofu-plan", name: "plan-prod", tool: "opentofu", extra_vars: {}, spec: { action: "apply" } };
  await openLaunchPrompt(item, true);
  const form = document.querySelector("#launch-prompt").querySelector(".dialog-form");
  assert.equal(form.action.value, "apply", "the select did not start on the template action");
  form.action.value = "plan";
  form.extra_vars.value = "{}";
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  assert.equal(document.querySelector("#tofu-apply-confirm"), null, "a plan launch asked for confirmation");
  await tick();
  await tick();
  assert.deepEqual(posted.spec, { action: "plan" }, "the plan launch did not send the chosen action");
});

test("the template list offers launch with options for an OpenTofu template", async () => {
  await setup();
  const router = await load("core/router.js");
  await load("features/templates.js");
  const templates = [{ id: "tofu-plan", name: "plan-prod", tool: "opentofu", spec: { action: "plan" }, prompt_on_launch: false }];
  let posted = null;
  globalThis.fetch = async (path, init) => {
    if (init && init.method === "POST") {
      posted = JSON.parse(init.body);
      return { ok: true, status: 200, text: async () => JSON.stringify({ id: "job-1" }) };
    }
    const body = path.startsWith("/api/v1/templates") ? templates : [];
    return { ok: true, status: 200, text: async () => JSON.stringify(body) };
  };
  location.hash = "#/templates";
  await router.matchRoute("#/templates").handler();
  const options = document.querySelector('[data-launch-options="tofu-plan"]');
  assert.ok(options, "the OpenTofu row has no launch with options button");
  options.dispatchEvent({ type: "click" });
  await tick();
  await tick();
  await tick();
  const form = document.querySelector("#launch-prompt").querySelector(".dialog-form");
  assert.ok(form.action, "launch with options did not show the action select");
  form.extra_vars.value = "{}";
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  await tick();
  assert.deepEqual(posted.spec, { action: "plan" });
  assert.equal(posted.launch_with_options, true, "launch with options did not set the flag");
});
