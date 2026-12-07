"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

async function english() {
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", {
    this_field_is_required: "This field is required.",
    this_field_needs_at_least_characters: "At least {count} characters.",
    this_field_needs_at_most_value: "The value must be at most {max}.",
    this_field_needs_a_valid_email: "Enter an email address such as name@example.com.",
    this_field_needs_a_whole_number: "Enter a whole number.",
    unknown_user_create_the_account_first: "Unknown user. Create the account first.",
  });
}

function field(attrs = "", tag = "input") {
  return `<label class="field"><span>Value</span><${tag} name="value" ${attrs}></${tag}></label>`;
}

test("an invalid field states the rule that failed", async () => {
  await english();
  const { fieldRuleMessage } = await load("core/forms.js");
  document.body.innerHTML = `<form>${field('minlength="8"')}</form>`;
  const short = document.querySelector('[name="value"]');
  short.value = "12345";
  assert.equal(fieldRuleMessage(short), "At least 8 characters.");

  document.body.innerHTML = `<form>${field('type="number" max="86400"')}</form>`;
  const large = document.querySelector('[name="value"]');
  large.value = "99999999999";
  assert.equal(fieldRuleMessage(large), "The value must be at most 86400.");

  document.body.innerHTML = `<form>${field('type="email"')}</form>`;
  const email = document.querySelector('[name="value"]');
  email.value = "x@";
  assert.equal(fieldRuleMessage(email), "Enter an email address such as name@example.com.");

  document.body.innerHTML = `<form>${field("required")}</form>`;
  const required = document.querySelector('[name="value"]');
  assert.equal(fieldRuleMessage(required), "This field is required.");
});

test("showFieldError links the message and clearControlError drops the link", async () => {
  await english();
  const { showFieldError, clearControlError } = await load("core/forms.js");
  document.body.innerHTML = `<form>${field('minlength="8"')}</form>`;
  const control = document.querySelector('[name="value"]');
  showFieldError(control, "At least 8 characters.");
  assert.equal(control.getAttribute("aria-invalid"), "true");
  const id = control.getAttribute("aria-describedby");
  assert.ok(id, "the invalid field has no description");
  const note = document.querySelector(`#${id}`);
  assert.ok(note, "the description points at nothing");
  assert.equal(note.textContent, "At least 8 characters.");
  clearControlError(control);
  assert.equal(control.getAttribute("aria-invalid"), null);
  assert.equal(control.getAttribute("aria-describedby"), null, "the cleared field keeps its description");
});

test("a server field error lands on the field and the banner is an alert", async () => {
  await english();
  document.body.innerHTML = `
    <div class="main">
      <form>
        <label class="field"><span>Username</span><input name="username"></label>
      </form>
    </div>`;
  const { handle } = await load("core/app.js");
  const error = new Error("unknown_user_create_the_account_first");
  error.status = 400;
  handle(error);
  const control = document.querySelector('[name="username"]');
  assert.equal(control.getAttribute("aria-invalid"), "true");
  const id = control.getAttribute("aria-describedby");
  assert.ok(id, "the server error is not linked to the field");
  assert.equal(document.querySelector(`#${id}`).textContent, "Unknown user. Create the account first.");
  const banner = document.querySelector(".banner.bad");
  assert.equal(banner.getAttribute("role"), "alert");
});

test("the first invalid control of each form gets focus", async () => {
  await english();
  await load("core/forms.js");
  document.body.innerHTML = `
    <form id="first"><label class="field"><span>First</span><input name="first" required></label></form>
    <form id="second"><label class="field"><span>Second</span><input name="second" required></label></form>`;
  const first = document.querySelector('[name="first"]');
  const second = document.querySelector('[name="second"]');
  document.dispatchEvent({ type: "invalid", target: first });
  assert.equal(document.activeElement, first);
  document.dispatchEvent({ type: "invalid", target: second });
  assert.equal(document.activeElement, second, "the second form did not get focus");
});

test("a saved banner is announced as a status", async () => {
  await english();
  const state = await load("core/state.js");
  const app = await load("core/app.js");
  state.setFlashKey("saved");
  const markup = app.savedBanner();
  assert.match(markup, /class="banner good" role="status"/);
});
