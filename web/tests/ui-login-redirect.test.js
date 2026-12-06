"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");
const { catalog } = require("./catalog.js");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);
const tick = () => new Promise((resolve) => setImmediate(resolve));

function response(body) {
  return { ok: true, status: 200, text: async () => JSON.stringify(body), json: async () => body };
}

function signInFetch() {
  globalThis.fetch = async (path) => {
    if (path === "/api/v1/login") {
      return response({ is_admin: false, teams: [{ id: "t1", role: "owner" }] });
    }
    if (path === "/api/v1/assistant") return response({ enabled: false, model: "" });
    return response({});
  };
}

async function submitLogin() {
  const form = document.querySelector("#login-form");
  assert.ok(form, "the sign-in form is missing");
  form.username.value = "ada";
  form.password.value = "secret";
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  for (let index = 0; index < 5; index += 1) await tick();
}

function rejection() {
  return {
    ok: false,
    status: 401,
    text: async () => JSON.stringify({ error: "invalid_username_or_password" }),
    json: async () => ({ error: "invalid_username_or_password" }),
  };
}

test("a rejected sign in announces the error and marks the password", async () => {
  const app = await load("core/app.js");
  const state = await load("core/state.js");
  sessionStorage.clear();
  state.setMe(null);
  state.setTeamId("");
  globalThis.fetch = async (path) => (path === "/api/v1/login" ? rejection() : response({}));
  location.hash = "#/login";
  await app.route();
  await submitLogin();
  const alert = document.querySelector('[role="alert"]');
  assert.ok(alert, "the sign-in error is not announced");
  assert.match(alert.innerHTML, /invalid_username_or_password/);
  assert.ok(alert.id, "the error element has no id");
  const password = document.querySelector("#login-form [name=password]");
  assert.ok(password, "the password field is missing");
  assert.equal(password.getAttribute("aria-invalid"), "true");
  assert.equal(password.getAttribute("aria-describedby"), alert.id);
  assert.equal(document.activeElement, password, "focus did not return to the password field");
});

test("a successful sign in clears the invalid password state", async () => {
  const app = await load("core/app.js");
  const state = await load("core/state.js");
  sessionStorage.clear();
  state.setMe(null);
  state.setTeamId("");
  location.hash = "#/login";
  let attempts = 0;
  globalThis.fetch = async (path) => {
    if (path !== "/api/v1/login") return response({ enabled: false, model: "" });
    attempts += 1;
    return attempts === 1
      ? rejection()
      : response({ is_admin: false, teams: [{ id: "t1", role: "owner" }] });
  };
  await app.route();
  await submitLogin();
  const password = document.querySelector("#login-form [name=password]");
  assert.equal(password.getAttribute("aria-invalid"), "true");
  assert.ok(password.getAttribute("aria-describedby"));
  await submitLogin();
  assert.equal(password.getAttribute("aria-invalid"), null, "the invalid state survived the sign in");
  assert.equal(password.getAttribute("aria-describedby"), null, "the error link survived the sign in");
});

test("a signed-out deep link returns after sign-in", async () => {
  const app = await load("core/app.js");
  const state = await load("core/state.js");
  sessionStorage.clear();
  state.setMe(null);
  state.setTeamId("");
  signInFetch();
  location.hash = "#/jobs/job-42";
  await app.route();
  assert.match(state.app.innerHTML, /id="login-form"/, "the signed-out route did not show the login page");
  await submitLogin();
  assert.equal(location.hash, "#/jobs/job-42", "the deep link was dropped after sign-in");
});

test("only in-app hash routes are restored", async () => {
  const app = await load("core/app.js");
  sessionStorage.clear();
  app.rememberPostLoginHash("https://evil.example/");
  app.rememberPostLoginHash("#/login");
  app.rememberPostLoginHash("#//evil.example");
  app.rememberPostLoginHash("//evil.example");
  assert.equal(app.postLoginHash(), "#/", "a non-hash target was restored");
  app.rememberPostLoginHash("#/settings");
  assert.equal(app.postLoginHash(), "#/settings", "an in-app hash route was not restored");
  assert.equal(app.postLoginHash(), "#/", "the deep link was not consumed");
});

test("a non-hash sign-in target falls back to the overview", async () => {
  const app = await load("core/app.js");
  const state = await load("core/state.js");
  sessionStorage.clear();
  state.setMe(null);
  state.setTeamId("");
  signInFetch();
  location.hash = "https://evil.example/";
  await app.route();
  await submitLogin();
  assert.equal(location.hash, "#/", "a non-hash target replaced the overview");
});

test("a rate-limited sign in shows the retry hint", async () => {
  const app = await load("core/app.js");
  const state = await load("core/state.js");
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", catalog("de"));
  sessionStorage.clear();
  state.setMe(null);
  state.setTeamId("");
  globalThis.fetch = async (path) => {
    if (path === "/api/v1/login") {
      return {
        ok: false,
        status: 429,
        text: async () => JSON.stringify({
          error: "too_many_sign_in_attempts",
          vars: { seconds: "42" },
        }),
      };
    }
    return response({});
  };
  location.hash = "#/login";
  await app.route();
  await submitLogin();
  const alert = document.querySelector('[role="alert"]');
  assert.ok(alert, "the retry hint is not announced");
  assert.match(alert.innerHTML, /Zu viele Anmeldeversuche/);
  assert.match(alert.innerHTML, /42/);
  const password = document.querySelector("#login-form [name=password]");
  assert.equal(password.getAttribute("aria-invalid"), null, "the rate limit marks the password invalid");
});
