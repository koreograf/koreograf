"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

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
