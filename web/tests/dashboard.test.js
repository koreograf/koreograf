"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = () => import(pathToFileURL(join(__dirname, "..", "js", "features", "dashboard.js")).href);

test("the dashboard range keeps the known values and falls back to today", async () => {
  const { dashboardRange } = await load();
  location.hash = "#/?tab=dashboard&days=7";
  assert.equal(dashboardRange(), "7");
  location.hash = "#/?tab=dashboard&days=14";
  assert.equal(dashboardRange(), "14");
  location.hash = "#/?tab=dashboard&days=30";
  assert.equal(dashboardRange(), "1");
});

test("the dashboard address omits the default range", async () => {
  const { dashboardAddress } = await load();
  assert.equal(dashboardAddress("dashboard", "1"), "#/?tab=dashboard");
  assert.equal(dashboardAddress("dashboard", "14"), "#/?tab=dashboard&days=14");
  assert.equal(dashboardAddress("overview", "7"), "#/");
});

test("overview name cells keep the full value in a title", async () => {
  const { recentActivityCard } = await load();
  const name = "x".repeat(60);
  const html = recentActivityCard([{ id: "job-1", name, status: "successful", created_at: new Date().toISOString() }]);
  assert.match(html, /class="cell-name"/);
  assert.match(html, new RegExp(`title="${name}"`));
});

test("the dashboard keeps a cache link without a clear-cache button", async () => {
  const { dashboardBody } = await load();
  const state = await import(pathToFileURL(join(__dirname, "..", "js", "core", "state.js")).href);
  state.setMe({ is_admin: false, display_name: "Owner", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  const html = dashboardBody(
    { series: [], cache: { collections: 2, roles: 4, tofu_bytes: 2048 } },
    "1",
  );
  assert.doesNotMatch(html, /data-cache-clear/);
  assert.doesNotMatch(html, /clear_cache/);
  assert.match(html, /href="#\/cache"/);
  state.setMe(null);
  state.setTeamId("");
});
