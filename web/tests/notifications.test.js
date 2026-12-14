"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { catalog } = require("./catalog.js");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);
const tick = () => new Promise((resolve) => setImmediate(resolve));

test("notification helpers split recipients and keep the failed default", async () => {
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", catalog("de"));
  i18n.setCatalog("en", catalog("en"));
  const { parseRecipients, notificationPayload, notificationFields, recipientsText } = await load("core/notifications.js");
  assert.deepEqual(parseRecipients(" a@example.test \n\nb@example.test\r\n"), ["a@example.test", "b@example.test"]);
  assert.equal(recipientsText(["a@example.test", "b@example.test"]), "a@example.test\nb@example.test");
  assert.deepEqual(notificationPayload({
    notify_recipients: { value: "ops@example.test" },
    notify_events: { value: "both" },
  }), { notify_recipients: ["ops@example.test"], notify_events: "both" });
  assert.deepEqual(notificationPayload({
    notify_recipients: { value: "" },
    notify_events: { value: "unknown" },
  }), { notify_recipients: [], notify_events: "failed" });
  const hint = catalog("de").smtp_not_configured_hint;
  assert.ok(notificationFields({ notify_recipients: [], notify_events: "failed" }, false).includes(hint));
  assert.ok(!notificationFields({ notify_recipients: [], notify_events: "failed" }, true).includes(hint));
});

test("the settings email tab sends a test mail and shows the SMTP result", async () => {
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", catalog("de"));
  i18n.setCatalog("en", catalog("en"));
  const state = await load("core/state.js");
  state.setMe({ is_admin: true, display_name: "Admin", teams: [{ id: "t1", name: "Team", role: "owner" }] });
  state.setTeamId("t1");
  const reply = (body) => ({ ok: true, status: 200, text: async () => JSON.stringify(body) });
  let posted = null;
  globalThis.fetch = async (path, init = {}) => {
    if (path === "/api/v1/mail/status") return reply({ configured: true });
    if (path === "/api/v1/settings") {
      return reply({
        ldap: {}, proxy: {}, llm: {}, runner: "auto", job_timeout_secs: 1800, job_output_lines: 8000,
      });
    }
    if (path === "/api/v1/environments") return reply([]);
    if (path === "/api/v1/mail/test") {
      posted = JSON.parse(init.body);
      return reply({ id: "mail-1", status: "pending" });
    }
    if (path.startsWith("/api/v1/mail/deliveries")) {
      return reply([{ id: "mail-1", status: "sent", error: "" }]);
    }
    return reply({});
  };
  const router = await load("core/router.js");
  const { settingsTab } = await load("features/settings.js");
  location.hash = "#/settings?tab=email";
  assert.equal(settingsTab(), "email");
  await router.matchRoute("#/settings").handler();
  assert.ok(document.querySelector("#settings-panel-email"), "the email panel is missing");
  assert.equal(document.querySelector("#mail-not-configured").hidden, true);
  const form = document.querySelector("#settings-form");
  form.test_mail_recipient.value = "admin@example.test";
  document.querySelector("#send-test-mail").dispatchEvent({ type: "click" });
  for (let index = 0; index < 8; index += 1) await tick();
  assert.deepEqual(posted, { recipient: "admin@example.test" });
  assert.equal(document.querySelector("#test-mail-result").textContent, catalog("de").email_test_sent);
});
