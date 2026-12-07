"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = () => import(pathToFileURL(join(__dirname, "..", "js", "features", "team.js")).href);

function form(options = {}) {
  const fields = {
    name: { value: options.name || "Platform" },
    description: { value: options.description || "Shared services" },
    ldap_group: { value: options.ldap_group || "" },
  };
  if (options.organization_id !== undefined) fields.organization_id = { value: options.organization_id };
  return fields;
}

test("a new team payload omits an empty organization", async () => {
  const { teamPayload } = await load();
  assert.deepEqual(teamPayload(form({ organization_id: "" })), {
    name: "Platform",
    description: "Shared services",
    ldap_group: "",
  });
});

test("an edited team payload keeps the chosen organization", async () => {
  const { teamPayload } = await load();
  assert.deepEqual(teamPayload(form({ organization_id: "org-1", ldap_group: "cn=platform" })), {
    name: "Platform",
    description: "Shared services",
    ldap_group: "cn=platform",
    organization_id: "org-1",
  });
});

test("a member role select names the member it belongs to", async () => {
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", {
    role_of: "Rolle von {name}",
    viewer: "Betrachter",
    operator: "Operator",
    owner: "Besitzer",
  });
  const { roleSelect } = await load();
  const html = roleSelect({ username: "bob", display_name: "Bob", role: "viewer" });
  assert.match(html, /aria-label="Rolle von Bob"/);
  assert.match(html, /data-member-role="bob"/);
  assert.match(html, /data-member-name="Bob"/);
  assert.match(html, /data-current="viewer"/);
});

test("a self removal prompt warns about losing access", async () => {
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  const state = await import(pathToFileURL(join(__dirname, "..", "js", "core", "state.js")).href);
  i18n.setCatalog("de", {
    remove: "Entfernen",
    remove_member: "Mitglied entfernen",
    remove_member_body: "{name} aus dem Team entfernen?",
    remove_member_self: "{name} aus dem Team entfernen? Das ist deine eigene Mitgliedschaft.",
  });
  state.setMe({ id: "self-1" });
  try {
    const { memberRemoval } = await load();
    const other = memberRemoval({ user_id: "member-1", display_name: "Bob" });
    const self = memberRemoval({ user_id: "self-1", display_name: "Ada" });
    assert.equal(other.title, "Mitglied entfernen");
    assert.equal(other.body, "Bob aus dem Team entfernen?");
    assert.equal(other.confirmLabel, "Entfernen");
    assert.match(self.body, /eigene Mitgliedschaft/);
  } finally {
    state.setMe(null);
    i18n.setCatalog("de");
  }
});
