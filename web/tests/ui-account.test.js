"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

function reply(body) {
  return { ok: true, status: 200, text: async () => JSON.stringify(body) };
}

test("the account page shows ten sessions per page and keeps every page reachable", async () => {
  const state = await load("core/state.js");
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", {
    next_page: "Nächste Seite",
    page_of_pages: "Seite {page} von {pages}",
    previous_page: "Vorherige Seite",
  });
  const profile = {
    id: "user-1",
    username: "ada",
    display_name: "Ada",
    email: null,
    auth_source: "local",
    is_admin: false,
    teams: [{ id: "team-1", name: "Team", role: "owner" }],
    memberships: [],
  };
  state.setMe(profile);
  state.setTeamId("team-1");
  location.hash = "#/account";
  const sessions = Array.from({ length: 60 }, (_, index) => ({
    id: `session-${index}`,
    current: index === 0,
    created_at: "2026-01-01T00:00:00Z",
    last_seen_at: "2026-01-02T00:00:00Z",
    expires_at: "2099-01-01T00:00:00Z",
    user_agent: "Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/128.0",
    source: null,
  }));
  const calls = [];
  globalThis.fetch = async (path, init = {}) => {
    calls.push(`${init.method || "GET"} ${path}`);
    const url = new URL(path, "http://example.test");
    if (url.pathname === "/api/v1/me") return reply(profile);
    if (url.pathname === "/api/v1/me/tokens") return reply([]);
    if (url.pathname === "/api/v1/me/sessions") {
      const limit = Number(url.searchParams.get("limit") || 10);
      const offset = Number(url.searchParams.get("offset") || 0);
      return reply({ sessions: sessions.slice(offset, offset + limit), total: sessions.length });
    }
    return reply({});
  };
  const router = await load("core/router.js");
  await load("features/account.js");

  await router.matchRoute("#/account").handler();
  const first = document.querySelector("[data-end-other-sessions]").closest(".card");
  assert.ok(first, "End all other sessions is missing");
  assert.equal(first.querySelectorAll("tbody tr").length, 10, "the first page lists more than ten sessions");
  assert.match(document.querySelector("#session-pager").innerHTML, /Seite 1 von 6/);
  assert.equal(document.querySelector('[data-session-page="0"]').disabled, true);

  document.querySelector('[data-session-page="2"]').dispatchEvent({ type: "click" });
  assert.equal(location.hash, "#/account?page=2");
  await router.matchRoute("#/account").handler();
  const second = document.querySelector("[data-end-other-sessions]").closest(".card");
  assert.equal(second.querySelectorAll("tbody tr").length, 10, "the second page lists more than ten sessions");
  assert.match(document.querySelector("#session-pager").innerHTML, /Seite 2 von 6/);
  assert.ok(calls.includes("GET /api/v1/me/sessions?limit=10&offset=10"));
  assert.match(second.innerHTML, /data-end-session="session-11"/);
});

test("a double submit on the token form creates one token and keeps the button busy", async () => {
  const state = await load("core/state.js");
  const profile = {
    id: "user-1",
    username: "ada",
    display_name: "Ada",
    email: null,
    auth_source: "local",
    is_admin: false,
    teams: [{ id: "team-1", name: "Team", role: "owner" }],
    memberships: [],
  };
  state.setMe(profile);
  state.setTeamId("team-1");
  location.hash = "#/account";
  let posts = 0;
  const pending = [];
  globalThis.fetch = async (path, init = {}) => {
    if ((init.method || "GET") === "POST" && path === "/api/v1/me/tokens") {
      posts += 1;
      return new Promise((resolve) => pending.push(() => resolve(reply({ secret: `secret-${posts}` }))));
    }
    const url = new URL(path, "http://example.test");
    if (url.pathname === "/api/v1/me") return reply(profile);
    if (url.pathname === "/api/v1/me/tokens") return reply([]);
    if (url.pathname === "/api/v1/me/sessions") return reply({ sessions: [], total: 0 });
    return reply({});
  };
  const router = await load("core/router.js");
  await load("features/account.js");

  await router.matchRoute("#/account").handler();
  const form = document.querySelector("#token-form");
  const button = form.querySelector('button[type="submit"]');
  form.name.value = "once";
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  assert.equal(posts, 1, "a double submit posts the token twice");
  assert.equal(button.disabled, true, "the token submit stays enabled in flight");
  assert.equal(button.getAttribute("aria-busy"), "true", "the token submit has no busy state");
  pending.forEach((resolve) => resolve());
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(posts, 1, "a double submit creates more than one token");
  assert.match(document.querySelector(".banner.good").innerHTML, /secret-1/);
});
