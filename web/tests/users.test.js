"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = () => import(pathToFileURL(join(__dirname, "..", "js", "features", "users.js")).href);

function accountForm(options = {}) {
  return {
    display_name: { value: options.display_name || "Ada" },
    is_admin: { checked: Boolean(options.is_admin) },
    account_disabled: { checked: Boolean(options.disabled) },
    password: { value: options.password || "" },
  };
}

test("the user list filter matches name, username, email and source", async () => {
  const { userMatches } = await load();
  const item = { display_name: "Ada Lovelace", username: "ada", email: "ada@example.com", auth_source: "local" };
  assert.equal(userMatches(item, ""), true);
  assert.equal(userMatches(item, "lovelace"), true);
  assert.equal(userMatches(item, "ada@"), true);
  assert.equal(userMatches(item, "local"), true);
  assert.equal(userMatches(item, "ldap"), false);
});

test("a new user payload carries the first password", async () => {
  const { userCreatePayload } = await load();
  const form = {
    username: { value: "ada" },
    display_name: { value: "Ada" },
    password: { value: "secret123" },
    is_admin: { checked: true },
  };
  assert.deepEqual(userCreatePayload(form), {
    username: "ada",
    display_name: "Ada",
    password: "secret123",
    is_admin: true,
  });
});

test("a user update sends a password only when it is filled", async () => {
  const { userPayload } = await load();
  assert.deepEqual(userPayload(accountForm()), { display_name: "Ada", is_admin: false, disabled: false });
  assert.deepEqual(userPayload(accountForm({ password: "newpass12", disabled: true })), {
    display_name: "Ada",
    is_admin: false,
    disabled: true,
    password: "newpass12",
  });
});

test("a display name has a documented maximum", async () => {
  const { displayNameError, DISPLAY_NAME_MAX_LENGTH } = await import(
    pathToFileURL(join(__dirname, "..", "js", "core", "forms.js")).href
  );
  assert.equal(DISPLAY_NAME_MAX_LENGTH, 100);
  assert.equal(displayNameError("Ada Lovelace"), "");
  assert.equal(displayNameError("   "), "display_name_is_missing");
  assert.equal(displayNameError("x".repeat(100)), "");
  assert.equal(displayNameError("x".repeat(101)), "display_name_needs_at_most_100_characters");
});

test("the new user form shows the display-name and password rules", async () => {
  const { userCreateFields } = await load();
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", {
    display_name_at_most_characters: "Höchstens {count} Zeichen.",
    password_at_least_characters: "Mindestens {count} Zeichen.",
  });
  const html = userCreateFields();
  assert.match(html, /name="display_name" maxlength="100"/);
  assert.match(html, /Höchstens 100 Zeichen\./);
  assert.match(html, /name="password" type="password" required minlength="8"/);
  assert.match(html, /Mindestens 8 Zeichen\./);
});

test("a long display name stays inside the user list card", async () => {
  const { userRow } = await load();
  const name = "x".repeat(100);
  const html = userRow({
    id: "user-1",
    display_name: name,
    username: "ada",
    auth_source: "local",
    team_count: 1,
    created_at: null,
  });
  assert.match(html, /class="cell-name"/);
  assert.ok(html.includes(`title="${name}"`));
  assert.ok(html.includes(`<a href="#/users?edit=user-1" title="${name}">${name}</a>`));
});
