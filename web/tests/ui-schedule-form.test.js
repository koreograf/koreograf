"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { catalog } = require("./catalog.js");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

async function operator() {
  const state = await load("core/state.js");
  state.setMe({ is_admin: false, teams: [{ id: "t1", role: "operator" }] });
  state.setTeamId("t1");
}

async function viewer() {
  const state = await load("core/state.js");
  state.setMe({ is_admin: false, teams: [{ id: "t1", role: "viewer" }] });
  state.setTeamId("t1");
}

function clearDialogs() {
  document.querySelectorAll(".overlay").forEach((node) => node.remove());
}

async function mountCard(fetchImpl) {
  globalThis.fetch = fetchImpl;
  const { mountSchedules } = await load("features/schedules.js");
  const card = document.createElement("section");
  card.dataset.kind = "all";
  document.body.appendChild(card);
  mountSchedules(card);
  await new Promise((resolve) => setImmediate(resolve));
}

test("the schedules page offers an operator-only empty state and add button", async () => {
  await operator();
  const { mountSchedules } = await load("features/schedules.js");
  globalThis.fetch = async () => ({ ok: true, status: 200, text: async () => "[]" });
  const card = document.createElement("section");
  card.dataset.kind = "all";
  document.body.appendChild(card);
  mountSchedules(card);
  await new Promise((resolve) => setImmediate(resolve));
  assert.match(card.innerHTML, /id="schedule-add"/);
  const host = card.querySelector(".schedule-table");
  assert.match(host.innerHTML, /data-schedule-new/);
  assert.match(host.innerHTML, /schedule_empty_hint/);
});

test("the schedule form can target a template or a workflow", async () => {
  await operator();
  const { openScheduleForm } = await load("features/schedules.js");
  openScheduleForm("", "", null, async () => {}, { targets: '<option value="template:t1">Healthcheck</option>' });
  const overlay = document.querySelector("#schedule-form");
  assert.match(overlay.innerHTML, /name="target_ref"/);
  assert.match(overlay.innerHTML, /choose_a_target/);
  assert.match(overlay.innerHTML, /schedule_target_hint/);
  assert.match(overlay.innerHTML, /Healthcheck/);
});

test("the short schedule selects use the shared fit control", async () => {
  await operator();
  const { openScheduleForm } = await load("features/schedules.js");
  openScheduleForm("", "", null, async () => {});
  const overlay = document.querySelector("#schedule-form");
  for (const name of ["timezone", "frequency", "end_kind"]) {
    const select = overlay.querySelector(`[name="${name}"]`);
    assert.ok(select, `the schedule form has no ${name} select`);
    assert.ok(select.classList.contains("fit"), `the ${name} select does not use the fit width`);
  }
});

test("a long schedule time zone keeps the fit select inside the column", async () => {
  await operator();
  const { openScheduleForm } = await load("features/schedules.js");
  const timezone = "America/Argentina/ComodRivadavia";
  openScheduleForm("template", "t1", {
    id: "s1",
    name: "Long zone",
    timezone,
    start_date: "2026-01-01",
    start_time: "08:00",
    frequency: "daily",
    weekdays: ["MO"],
    end_kind: "never",
    end_count: 5,
    end_date: "2026-01-01",
  }, async () => {});
  const select = document.querySelector('#schedule-form [name="timezone"]');
  assert.ok(select.classList.contains("fit"), "the long zone select does not use the fit width");
  assert.equal(select.value, timezone, "the long zone is not selected");
  const option = select.querySelector(`option[value="${timezone}"]`);
  assert.ok(option, "the long zone is not offered");
  assert.equal(option.innerHTML, timezone, "the long zone label is truncated");
});

test("the schedule strings are in both catalogs", () => {
  for (const id of ["de", "en"]) {
    const values = catalog(id);
    for (const key of ["choose_a_target", "read_only_schedule", "read_only_schedule_hint", "schedule_empty_hint", "schedule_needs_target", "schedule_target_hint", "template_or_workflow", "template_schedules_hint"]) {
      assert.equal(typeof values[key], "string", `${id}: ${key}`);
      assert.ok(values[key].trim().length > 0, `${id}: ${key}`);
    }
  }
});

test("a viewer deep link cannot open the schedule create dialog", async () => {
  await viewer();
  clearDialogs();
  globalThis.location.hash = "#/schedules?new=1";
  const calls = [];
  await mountCard(async (path) => {
    calls.push(path);
    return { ok: true, status: 200, text: async () => "[]" };
  });
  assert.equal(document.querySelector("#schedule-form"), null, "the viewer sees a create dialog");
  assert.doesNotMatch(globalThis.location.hash, /new=/, "the create deep link stays in the address");
  assert.deepEqual(calls.filter((path) => /templates|workflows/.test(path)), [], "the viewer fetches create targets");
});

test("a viewer edit deep link opens the schedule form read-only without a save button", async () => {
  await viewer();
  clearDialogs();
  globalThis.location.hash = "#/schedules?edit=s1";
  const item = {
    id: "s1",
    name: "Nightly",
    target_kind: "template",
    target_id: "t1",
    timezone: "UTC",
    start_date: "2026-01-01",
    start_time: "08:00",
    frequency: "daily",
    weekdays: ["MO"],
    end_kind: "never",
    end_count: 5,
    end_date: "2026-01-01",
    enabled: true,
  };
  await mountCard(async (path) => ({
    ok: true,
    status: 200,
    text: async () => (path === "/api/v1/schedules" ? JSON.stringify([item]) : "[]"),
  }));
  const overlay = document.querySelector("#schedule-form");
  assert.ok(overlay, "the viewer sees no edit dialog");
  assert.equal(overlay.querySelector('button[type="submit"]'), null, "the viewer sees an enabled save button");
  const controls = overlay.querySelectorAll("input, select, textarea");
  assert.ok(controls.length > 0, "the read-only form has no fields");
  controls.forEach((control) => assert.equal(control.disabled, true, `the ${control.tagName} control stays editable`));
  assert.match(overlay.innerHTML, /read_only_schedule_hint/);
});

test("an operator deep link still opens the schedule create form", async () => {
  await operator();
  clearDialogs();
  globalThis.location.hash = "#/schedules?new=1";
  await mountCard(async (path) => ({
    ok: true,
    status: 200,
    text: async () => JSON.stringify(path === "/api/v1/templates" ? [{ id: "t1", name: "Deploy" }] : []),
  }));
  const overlay = document.querySelector("#schedule-form");
  assert.ok(overlay, "the operator sees no create dialog");
  const submit = overlay.querySelector('button[type="submit"]');
  assert.ok(submit, "the operator has no save button");
  assert.equal(submit.disabled, false);
  assert.ok(overlay.querySelector('[name="target_ref"]'), "the operator cannot choose a target");
});
