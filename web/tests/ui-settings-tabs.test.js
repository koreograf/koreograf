"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { stylesheet } = require("./css.js");
const { catalog } = require("./catalog.js");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

async function admin() {
  const state = await load("core/state.js");
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  globalThis.fetch = async (path) => {
    const body = path.includes("/environments") ? [] : {};
    return { ok: true, status: 200, text: async () => JSON.stringify(body) };
  };
}

test("settings are one form with tab panels", async () => {
  await admin();
  const { settingsTab, settingsTabAddress } = await load("features/settings.js");
  const router = await load("core/router.js");
  location.hash = "#/settings";
  await router.matchRoute("#/settings").handler();
  const app = document.querySelector("#app");
  assert.match(app.innerHTML, /<form class="card form" id="settings-form">/);
  for (const id of ["directory", "proxy", "jobs", "assistant", "database"]) {
    assert.ok(app.innerHTML.includes(`id="settings-panel-${id}"`), `the ${id} panel is missing`);
    assert.ok(app.innerHTML.includes(`aria-labelledby="settings-tab-${id}"`), `the ${id} tab is not linked to its panel`);
  }
  assert.ok(app.innerHTML.indexOf('id="settings-panel-jobs"') < app.innerHTML.indexOf('id="preflight-check"'));
  assert.ok(app.innerHTML.indexOf('id="preflight-check"') < app.innerHTML.indexOf('id="settings-reset"'));
  assert.match(app.innerHTML, /role="tablist"/);
  assert.match(app.innerHTML, /data-settings-tab/);

  location.hash = "#/settings?tab=proxy";
  assert.equal(settingsTab(), "proxy");
  assert.equal(settingsTabAddress("proxy"), "#/settings?tab=proxy");
  assert.equal(settingsTabAddress("directory"), "#/settings");

  const tab = document.querySelector('[data-settings-tab="jobs"]');
  tab.focus();
  tab.dispatchEvent({ type: "keydown", key: "ArrowRight", preventDefault() {} });
  assert.equal(document.activeElement.dataset.settingsTab, "assistant", "ArrowRight did not move the settings tab");
  assert.equal(location.hash, "#/settings?tab=assistant", "the selected tab is not kept in the address");
  assert.equal(document.querySelector("#settings-panel-assistant").hidden, false);
  assert.equal(document.querySelector("#settings-panel-jobs").hidden, true);
});

test("an invalid field in a hidden settings tab reveals and marks the tab", async () => {
  await admin();
  const router = await load("core/router.js");
  location.hash = "#/settings";
  await router.matchRoute("#/settings").handler();
  const form = document.querySelector("#settings-form");
  const control = document.querySelector('[name="job_timeout_secs"]');
  document.querySelector('[data-settings-tab="proxy"]').dispatchEvent({ type: "click" });
  assert.equal(document.querySelector("#settings-panel-jobs").hidden, true);
  form.dispatchEvent({ type: "invalid", target: control });
  const tab = document.querySelector("#settings-tab-jobs");
  assert.equal(tab.getAttribute("aria-selected"), "true", "the invalid tab is not selected");
  assert.equal(tab.getAttribute("aria-invalid"), "true", "the invalid tab is not marked");
  assert.ok(tab.classList.contains("has-error"), "the invalid tab has no error mark");
  assert.equal(document.querySelector("#settings-panel-jobs").hidden, false, "the invalid panel stays hidden");
  assert.equal(document.activeElement, control, "the invalid field did not receive focus");
  assert.equal(document.querySelector("#settings-error").hidden, false, "the error message is hidden");
});

test("the settings route only shows a banner after a save", async () => {
  await admin();
  const router = await load("core/router.js");
  location.hash = "#/settings";
  const route = router.matchRoute("#/settings");
  await route.handler(route.params);
  const app = document.querySelector("#app");
  assert.equal(app.querySelector(".banner.good"), null, "a plain visit shows a success banner");
  document.querySelector("#settings-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((resolve) => setImmediate(resolve));
  const banner = document.querySelector("#app").querySelector(".banner.good");
  assert.ok(banner, "a saved settings page has no banner");
  assert.match(banner.innerHTML, /settings_saved/);
  assert.doesNotMatch(document.querySelector("#app").innerHTML, /\[object Object\]/);
});

test("settings tab labels and panel styles are present", () => {
  for (const id of ["de", "en"]) {
    const values = catalog(id);
    for (const key of ["directory", "proxy", "jobs"]) {
      assert.ok(typeof values[key] === "string" && values[key].trim(), `${key} is missing from ${id}.json`);
    }
  }
  assert.ok(stylesheet().includes(".settings-panel[hidden]"), "hidden settings panels still show");
  assert.ok(stylesheet().includes("[data-settings-tab].has-error::after"), "a marked settings tab has no error sign");
});

test("a rejected directory filter marks the user filter field", async () => {
  await admin();
  const app = await load("core/app.js");
  const router = await load("core/router.js");
  location.hash = "#/settings";
  await router.matchRoute("#/settings").handler();
  const control = document.querySelector('[name="ldap_user_filter"]');
  assert.ok(control, "the user filter field is missing");
  app.handle(Object.assign(new Error("the_ldap_filter_is_invalid"), {
    status: 400,
    vars: { field: "ldap_user_filter" },
  }));
  assert.equal(control.getAttribute("aria-invalid"), "true", "the rejected filter is not marked invalid");
  const note = control.closest(".field").querySelector(".field-error");
  assert.ok(note, "the rejected filter has no error text");
  assert.match(note.textContent, /the_ldap_filter_is_invalid/);
});

test("editing any settings tab registers the leave guard", async () => {
  await admin();
  const state = await load("core/state.js");
  const router = await load("core/router.js");
  state.setLeaveGuard(null);
  location.hash = "#/settings";
  await router.matchRoute("#/settings").handler();
  assert.equal(state.leaveGuard(), false, "an untouched settings page reports unsaved changes");

  const form = document.querySelector("#settings-form");
  const directory = document.querySelector('[name="ldap_url"]');
  directory.value = "ldap://changed.example.com";
  form.dispatchEvent({ type: "input", target: directory });
  assert.equal(state.leaveGuard(), true, "editing the directory tab does not register the leave guard");

  document.querySelector('[data-settings-tab="assistant"]').dispatchEvent({ type: "click" });
  const assistant = document.querySelector('[name="llm_model"]');
  assistant.value = "changed-model";
  form.dispatchEvent({ type: "input", target: assistant });
  assert.equal(state.leaveGuard(), true, "editing the assistant tab does not keep the leave guard");

  document.querySelector("#settings-form").dispatchEvent({ type: "submit", preventDefault() {} });
  for (let index = 0; index < 5; index += 1) await new Promise((resolve) => setImmediate(resolve));
  assert.equal(state.leaveGuard(), false, "saving the settings keeps the leave guard");
});

test("enter in a database migration field does not submit the settings", async () => {
  await admin();
  const state = await load("core/state.js");
  const router = await load("core/router.js");
  state.setLeaveGuard(null);
  location.hash = "#/settings?tab=database";
  await router.matchRoute("#/settings").handler();
  const form = document.querySelector("#settings-form");
  let prevented = false;
  form.dispatchEvent({
    type: "keydown",
    key: "Enter",
    target: document.querySelector('[name="db_host"]'),
    preventDefault() { prevented = true; },
  });
  assert.equal(prevented, true, "Enter in the database host still submits the settings form");

  prevented = false;
  form.dispatchEvent({
    type: "keydown",
    key: "Enter",
    target: document.querySelector('[name="ldap_url"]'),
    preventDefault() { prevented = true; },
  });
  assert.equal(prevented, false, "Enter in a settings field no longer works");
});
