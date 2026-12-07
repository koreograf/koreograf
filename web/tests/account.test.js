"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = () => import(pathToFileURL(join(__dirname, "..", "js", "features", "account.js")).href);

function form(password = "", currentPassword = "") {
  return {
    display_name: { value: "Ada" },
    email: { value: "ada@example.com" },
    password: { value: password },
    current_password: { value: currentPassword },
  };
}

test("the account payload sends name and email", async () => {
  const { accountPayload } = await load();
  assert.deepEqual(accountPayload(form()), { display_name: "Ada", email: "ada@example.com" });
});

test("the account payload sends both passwords only when a new one is filled", async () => {
  const { accountPayload } = await load();
  assert.deepEqual(accountPayload(form("secret123", "old-secret")), {
    display_name: "Ada",
    email: "ada@example.com",
    password: "secret123",
    current_password: "old-secret",
  });
});

test("the local account form asks for the current password", async () => {
  const { localAccountForm } = await load();
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", { current_password: "Aktuelles Passwort" });
  const html = localAccountForm({ username: "ada", display_name: "Ada", email: null, auth_source: "local" });
  assert.match(html, /name="current_password"/);
  assert.match(html, /autocomplete="current-password"/);
  assert.match(html, /Aktuelles Passwort/);
});

test("the local account form shows the display-name and password rules", async () => {
  const { localAccountForm } = await load();
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", {
    display_name: "Anzeigename",
    display_name_at_most_characters: "Höchstens {count} Zeichen.",
    password_at_least_characters: "Mindestens {count} Zeichen.",
  });
  const html = localAccountForm({ username: "ada", display_name: "Ada", email: null, auth_source: "local" });
  assert.match(html, /name="display_name"[^>]*maxlength="100"/);
  assert.match(html, /Höchstens 100 Zeichen\./);
  assert.match(html, /name="password"[^>]*minlength="8"/);
  assert.match(html, /Mindestens 8 Zeichen\./);
});

test("the session list marks the current session and only offers End session for the others", async () => {
  const { sessionRows } = await load();
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", {
    current_session: "Diese Sitzung",
    end_session: "Sitzung beenden",
    never: "Nie",
    unknown_device: "Unbekanntes Gerät",
  });
  const rows = sessionRows([
    {
      id: "current-session",
      current: true,
      created_at: "2026-01-01T00:00:00Z",
      last_seen_at: "2026-01-02T00:00:00Z",
      expires_at: "2026-01-08T00:00:00Z",
      user_agent: "Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/128.0",
      source: "192.0.2.10",
    },
    {
      id: "other-session",
      current: false,
      created_at: "2026-01-01T00:00:00Z",
      last_seen_at: null,
      expires_at: "2026-01-08T00:00:00Z",
      user_agent: null,
      source: null,
    },
  ]);
  assert.match(rows[0], /Diese Sitzung/);
  assert.match(rows[0], /Firefox · Linux/);
  assert.match(rows[0], /192\.0\.2\.10/);
  assert.doesNotMatch(rows[0], /data-end-session/);
  assert.match(rows[1], /data-end-session="other-session"/);
  assert.match(rows[1], /Sitzung beenden/);
  assert.match(rows[1], /Unbekanntes Gerät/);
  assert.match(rows[1], /Nie/);
});

test("the device label names a known browser and system and shortens the rest", async () => {
  const { deviceLabel } = await load();
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", { unknown_device: "Unbekanntes Gerät" });
  assert.equal(
    deviceLabel("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/605.1.15 Safari/605.1.15"),
    "Safari · macOS"
  );
  assert.equal(deviceLabel(null), "Unbekanntes Gerät");
  const long = "x".repeat(80);
  assert.equal(deviceLabel(long).length, 49);
});

test("the token expiry cell shows the date and marks an expired token", async () => {
  const { tokenExpiryCell } = await load();
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", {
    token_is_expired: "Abgelaufen",
    token_never_expires: "Läuft nie ab",
  });
  const live = tokenExpiryCell(
    { expires_at: "2026-01-01T00:00:00Z", expired: false },
    Date.parse("2025-12-31T00:00:00Z")
  );
  assert.doesNotMatch(live, /pill failed/);
  assert.match(live, /2026/);
  const expired = tokenExpiryCell({ expires_at: "2020-01-01T00:00:00Z", expired: true });
  assert.match(expired, /class="pill failed"/);
  assert.match(expired, /Abgelaufen/);
  const past = tokenExpiryCell(
    { expires_at: "2020-01-01T00:00:00Z", expired: false },
    Date.parse("2026-01-01T00:00:00Z")
  );
  assert.match(past, /class="pill failed"/);
  const never = tokenExpiryCell({ expires_at: null, expired: false });
  assert.match(never, /Läuft nie ab/);
  assert.doesNotMatch(never, /class="pill"/);
});

test("a read-only token is marked in the token list", async () => {
  const { tokenScopeCell } = await load();
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", {
    token_scope_read: "Nur lesen",
    token_scope_write: "Lesen und schreiben",
  });
  const read = tokenScopeCell({ scope: "read" });
  assert.match(read, /class="pill"/);
  assert.match(read, /Nur lesen/);
  const write = tokenScopeCell({ scope: "write" });
  assert.doesNotMatch(write, /class="pill"/);
  assert.match(write, /Lesen und schreiben/);
});
