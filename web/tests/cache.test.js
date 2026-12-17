"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

async function signIn(role, isAdmin = false) {
  const state = await load("core/state.js");
  state.setMe({
    is_admin: isAdmin,
    display_name: "Cache User",
    teams: [{ id: "t1", name: "Team", role }],
  });
  state.setTeamId("t1");
  return state;
}

test("the cache entries show names, versions, commits, sizes, and times", async () => {
  const { cacheEntriesHtml, cacheEntryUrl, cacheVersion } = await load("features/cache.js");
  const html = cacheEntriesHtml({
    note: "the_cache_holds_dependencies_and_keeps_the_opentofu_state",
    refreshing: false,
    entries: [
      {
        kind: "collection",
        name: "acme.tools",
        version: "1.2.3",
        commit: "",
        path: "collections/ansible_collections/acme/tools",
        size: 2048,
        modified_at: "2026-11-05T10:00:00Z",
      },
      {
        kind: "role",
        name: "demo",
        version: "",
        commit: "abc1234",
        path: "roles/sets/set-b/demo",
        size: 1024,
        modified_at: "2026-11-05T09:00:00Z",
      },
      {
        kind: "provider",
        name: "registry.opentofu.org/hashicorp/null",
        version: "3.2.1",
        commit: "",
        path: "tofu/registry.opentofu.org/hashicorp/null/3.2.1",
        size: 16,
        modified_at: "2026-11-05T08:00:00Z",
      },
    ],
  });
  assert.match(html, /data-cache-clear/);
  assert.match(html, /data-cache-delete="collections\/ansible_collections\/acme\/tools"/);
  assert.match(html, /data-cache-delete="roles\/sets\/set-b\/demo"/);
  assert.match(html, /data-cache-delete="tofu\/registry\.opentofu\.org\/hashicorp\/null\/3\.2\.1"/);
  assert.match(html, /acme\.tools/);
  assert.match(html, /1\.2\.3/);
  assert.match(html, /abc1234/);
  assert.match(html, /2\.0 KiB/);
  assert.match(html, /3\.2\.1/);
  assert.doesNotMatch(html, /data-cache-refreshing/);
  assert.equal(cacheVersion({ version: "1.0", commit: "abc" }), "1.0 · abc");
  assert.equal(cacheVersion({}), "—");
  assert.equal(
    cacheEntryUrl("collections/ansible_collections/acme/tools"),
    "/api/v1/cache/entries/collections/ansible_collections/acme/tools",
  );
});

test("the cache page renders the entries and confirms destructive actions", async () => {
  await signIn("owner");
  const router = await load("core/router.js");
  globalThis.fetch = async (path) => {
    const body = path === "/api/v1/cache/entries"
      ? {
          note: "the_cache_holds_dependencies_and_keeps_the_opentofu_state",
          refreshing: false,
          entries: [{
            kind: "collection",
            name: "acme.tools",
            version: "1.2.3",
            commit: "",
            path: "collections/ansible_collections/acme/tools",
            size: 2048,
            modified_at: "2026-11-05T10:00:00Z",
          }],
        }
      : {};
    return {
      ok: true,
      status: 200,
      text: async () => JSON.stringify(body),
    };
  };
  location.hash = "#/cache";
  const route = router.matchRoute("#/cache");
  assert.ok(route, "the cache route is missing");
  await route.handler();
  const app = document.querySelector("#app");
  assert.match(app.innerHTML, /data-cache-page/);
  assert.match(app.innerHTML, /data-cache-clear/);
  assert.match(app.innerHTML, /acme\.tools/);
  assert.match(app.innerHTML, /data-cache-delete/);

  const { confirmClearCache, confirmDeleteCacheEntry } = await load("features/cache.js");
  const clear = confirmClearCache();
  let dialog = document.querySelector("#confirm-dialog");
  assert.match(dialog.innerHTML, /clear_cache/);
  assert.equal(document.activeElement.hasAttribute("data-dialog-cancel"), true);
  dialog.querySelector("[data-dialog-cancel]").dispatchEvent({ type: "click" });
  assert.equal(await clear, false);
  await new Promise((resolve) => setImmediate(resolve));

  const remove = confirmDeleteCacheEntry({
    name: "acme.tools",
    version: "1.2.3",
    path: "collections/ansible_collections/acme/tools",
  });
  dialog = document.querySelector("#confirm-dialog");
  assert.match(dialog.innerHTML, /delete_this_cache_entry/);
  dialog.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  assert.equal(await remove, false);
  await new Promise((resolve) => setImmediate(resolve));
});

test("the cache nav entry shows for owners and administrators", async () => {
  const app = await load("core/app.js");
  await signIn("owner");
  let groups = app.navGroups();
  let admin = groups.find(([label]) => label === "nav.administration");
  assert.ok(admin, "a team owner has no Administration group");
  assert.deepEqual(admin[1], [["#/cache", "dependency_cache"]]);

  await signIn("operator");
  groups = app.navGroups();
  assert.equal(groups.some(([label]) => label === "nav.administration"), false);

  await signIn("viewer");
  groups = app.navGroups();
  assert.equal(groups.some(([label]) => label === "nav.administration"), false);

  await signIn("owner", true);
  groups = app.navGroups();
  admin = groups.find(([label]) => label === "nav.administration");
  assert.ok(admin, "an administrator has no Administration group");
  assert.deepEqual(admin[1].map(([href]) => href), [
    "#/cache",
    "#/settings",
    "#/users",
    "#/backup",
  ]);
});
