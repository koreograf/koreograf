"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const fc = require("fast-check");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

fc.configureGlobal({ numRuns: 500, seed: 733 });

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

test("the settings banner only shows a non-empty string notice", async () => {
  const { savedBanner } = await load("features/settings.js");
  const { esc } = await load("core/dom.js");
  fc.assert(fc.property(fc.anything(), (notice) => {
    const html = savedBanner(notice);
    if (typeof notice === "string") {
      assert.equal(html, notice ? `<p class="banner good" role="status">${esc(notice)}</p>` : "");
    } else {
      assert.equal(html, "");
    }
    if (typeof notice !== "string") assert.ok(!html.includes("[object Object]"));
  }));
});
