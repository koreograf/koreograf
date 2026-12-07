"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { catalog } = require("./catalog.js");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);
const tick = () => new Promise((resolve) => setImmediate(resolve));

async function setup() {
  const state = await load("core/state.js");
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", catalog("de"));
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  const router = await load("core/router.js");
  await load("features/backup.js");
  location.hash = "#/backup";
  await router.matchRoute("#/backup").handler();
  return document.querySelector("#backup-restore");
}

test("the backup address includes the OpenTofu state only when asked", async () => {
  const { backupDownloadUrl } = await load("features/backup.js");
  assert.equal(backupDownloadUrl(false), "/api/v1/admin/backup");
  assert.equal(backupDownloadUrl(true), "/api/v1/admin/backup?tofu_state=true");
});

test("the restore form names the size limit and keeps the checkbox in a field", async () => {
  const { MAX_BACKUP_BYTES, MAX_BACKUP_LABEL } = await load("features/backup.js");
  assert.equal(MAX_BACKUP_BYTES, 256 * 1024 * 1024);
  assert.equal(MAX_BACKUP_LABEL, "256 MiB");
  const form = await setup();
  assert.match(form.innerHTML, /256 MiB/);
  assert.equal(form.confirm.closest(".field").className, "field check");
});

test("submitting without the confirmation checkbox marks it invalid", async () => {
  const form = await setup();
  form.file.files = [{ size: 100 }];
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  assert.equal(form.confirm.checked, false);
  assert.equal(form.confirm.getAttribute("aria-invalid"), "true");
  const note = form.confirm.closest(".field").querySelector(".field-error");
  assert.ok(note, "the checkbox has no field error");
  assert.match(note.textContent, /Häkchen/);
  document.dispatchEvent({ type: "invalid", target: form.confirm });
  assert.equal(form.confirm.getAttribute("aria-invalid"), "true");
});

test("an oversized restore is refused before the upload with the limit", async () => {
  const { MAX_BACKUP_BYTES } = await load("features/backup.js");
  const form = await setup();
  let posts = 0;
  globalThis.fetch = async (_path, init) => {
    if (init && init.method === "POST") posts += 1;
    return { ok: true, status: 200, json: async () => ({}) };
  };
  form.file.files = [{ size: MAX_BACKUP_BYTES + 1 }];
  form.confirm.checked = true;
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  assert.equal(posts, 0, "the oversized file was uploaded");
  const banner = document.querySelector(".banner.bad");
  assert.ok(banner, "the oversized file has no message");
  assert.match(banner.innerHTML, /256 MiB/);
  assert.equal(form.file.getAttribute("aria-invalid"), "true");
});

test("a corrupt database shows the specific server message", async () => {
  const form = await setup();
  globalThis.fetch = async () => ({
    ok: false,
    status: 400,
    json: async () => ({ error: "the_database_in_the_backup_is_damaged" }),
  });
  form.file.files = [{ size: 100 }];
  form.confirm.checked = true;
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  await tick();
  await tick();
  const banner = document.querySelector(".banner.bad");
  assert.ok(banner, "the corrupt database has no message");
  assert.match(banner.innerHTML, /beschädigt/);
  assert.doesNotMatch(banner.innerHTML, /error\.internal|Die Anfrage ist fehlgeschlagen/);
});
