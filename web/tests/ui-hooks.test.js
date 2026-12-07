"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

test("the deliveries table lists every webhook of the team", async () => {
  const state = await load("core/state.js");
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  const router = await load("core/router.js");
  await load("features/hooks.js");

  const requested = [];
  globalThis.fetch = async (path) => {
    requested.push(path);
    let body = [];
    if (path === "/api/v1/hooks") {
      body = [
        { id: "hook-a", name: "Alert hook A", token: "", match_alertname: "DiskSpaceLow", match_status: "firing" },
        { id: "hook-b", name: "Alert hook B", token: "", match_alertname: "CpuHigh", match_status: "any" },
      ];
    } else if (path === "/api/v1/hooks/deliveries") {
      body = [
        { id: "delivery-a", hook_id: "hook-a", hook_name: "Alert hook A", status: "successful", summary: "A started", created_at: "2026-12-06T10:00:00Z" },
        { id: "delivery-b", hook_id: "hook-b", hook_name: "Alert hook B", status: "rejected", summary: "B rejected", created_at: "2026-12-06T09:00:00Z" },
      ];
    }
    return { ok: true, status: 200, text: async () => JSON.stringify(body) };
  };

  location.hash = "#/hooks";
  await router.matchRoute("#/hooks").handler();

  assert.ok(requested.includes("/api/v1/hooks/deliveries"), "the page does not read the team delivery list");
  assert.ok(!requested.some((path) => /^\/api\/v1\/hooks\/[^/]+\/deliveries$/.test(path)), "the page still reads one hook");
  const table = document.querySelector("#delivery-table");
  assert.ok(table, "the deliveries table is missing");
  assert.match(table.innerHTML, /Alert hook A/);
  assert.match(table.innerHTML, /Alert hook B/);
});
