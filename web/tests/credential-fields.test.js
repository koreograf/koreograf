"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const root = join(__dirname, "..");
const load = (path) => import(pathToFileURL(join(root, "js", path)).href);
const read = (feature, language = "de") => JSON.parse(readFileSync(join(root, "i18n", feature, `${language}.json`), "utf8"));
const rawKey = /[a-z]+_[a-z]+/;

async function prepare() {
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", { ...read("core"), ...read("credentials"), ...read("api") });
  return {
    credentials: await load("core/credentials.js"),
    feature: await load("features/credentials.js"),
    forms: await load("core/forms.js"),
  };
}

test("every credential kind marks its required fields", async () => {
  const { credentials, feature } = await prepare();
  for (const [kind] of credentials.CREDENTIAL_KINDS) {
    const required = credentials.credentialRequiredFields(kind);
    feature.openCredentialCreator(kind, () => {});
    const form = document.getElementById("quick-credential-form");
    for (const name of required) {
      const control = form.elements[name];
      assert.ok(control, `${kind} has no ${name} field`);
      assert.equal(control.getAttribute("aria-required"), "true", `${kind} ${name} is not marked required`);
      assert.ok(control.closest(".field").classList.contains("required"), `${kind} ${name} has no required class`);
      if (credentials.credentialRequirement(kind, name) === "all") {
        assert.ok(control.hasAttribute("required"), `${kind} ${name} has no required attribute`);
      }
    }
    document.querySelector("#quick-credential").remove();
  }
});

test("a credential with only a name reports every missing field by its label", async () => {
  const { credentials, feature } = await prepare();
  for (const [kind] of credentials.CREDENTIAL_KINDS) {
    const required = credentials.credentialRequiredFields(kind);
    let created = false;
    feature.openCredentialCreator(kind, () => { created = true; });
    const form = document.getElementById("quick-credential-form");
    form.elements.name.value = "Only a name";
    form.dispatchEvent({ type: "submit" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    if (!required.length) {
      assert.equal(created, true, `${kind} should save without other fields`);
      continue;
    }
    assert.equal(created, false, `${kind} saved without its required fields`);
    const invalid = [...form.querySelectorAll("[aria-invalid]")];
    assert.deepEqual(invalid.map((control) => control.getAttribute("name")).sort(), required.slice().sort(), `${kind} marked the wrong fields`);
    for (const control of invalid) {
      const note = control.closest(".field").querySelector(".field-error");
      assert.ok(note, `${kind} ${control.getAttribute("name")} has no field error`);
      assert.ok(note.textContent.trim(), `${kind} ${control.getAttribute("name")} has an empty field error`);
      assert.doesNotMatch(note.textContent, rawKey, `${kind} ${control.getAttribute("name")} shows a raw key`);
    }
    assert.equal(form.querySelector(".banner"), null, `${kind} shows a banner instead of field errors`);
    document.querySelector("#quick-credential")?.remove();
  }
});

test("the server credential errors map to their fields", async () => {
  const { forms } = await prepare();
  const expected = {
    ssh_needs_a_key_or_a_password: "private_key",
    source_control_needs_a_key_or_a_password: "private_key",
    network_needs_a_username_or_a_password: "username",
    aws_needs_access_key: "access_key",
    aws_needs_secret_key: "secret_key",
    azure_needs_subscription_id: "subscription_id",
    azure_needs_client_id: "client_id",
    azure_needs_secret: "secret",
    azure_needs_tenant: "tenant",
    the_service_account_is_missing: "service_account",
    vmware_needs_a_host: "host",
    openstack_needs_auth_url: "auth_url",
    openstack_needs_project: "project",
    the_registry_needs_a_host: "host",
    kubernetes_needs_a_host: "host",
    token_is_missing: "token",
    username_is_missing: "username",
    password_is_missing: "password",
    vault_needs_a_password: "password",
    the_vault_id_is_invalid: "vault_id",
    netbox_needs_a_token: "token",
    netbox_needs_an_address: "url",
  };
  for (const [error, field] of Object.entries(expected)) {
    assert.equal(forms.ERROR_FIELD[error], field, error);
  }
  for (const language of ["de", "en"]) {
    const api = read("api", language);
    for (const error of Object.keys(expected)) {
      assert.doesNotMatch(api[error] || "", rawKey, `${language} ${error} names a raw key`);
    }
  }
});
