"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const fc = require("fast-check");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

fc.configureGlobal({ numRuns: 3000, seed: 733 });

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

const ESCAPES = [
  "\u001b[0m",
  "\u001b[1m",
  "\u001b[22m",
  "\u001b[31m",
  "\u001b[42m",
  "\u001b[1;4;91m",
  "\u001b[38;5;196m",
  "\u001b[48;2;1;2;3m",
  "\u001b[999m",
  "\u001b[?25l",
  "\u001b[2K",
  "\u001b[",
  "\u001b[31",
  "\u001b[38;2;1;1",
  "\u001b]0;window title\u0007",
  "\u001b]8;;https://example.invalid\u001b\\",
  "\u001bPdevice control\u001b\\",
  "\u001b[99999999m",
];

const ALLOWED_CLASS = /^(?:ansi-(?:bold|dim|italic|underline)|ansi-(?:fg|bg)-(?:bright-)?(?:black|red|green|yellow|blue|magenta|cyan|white))$/;

const parts = fc.array(fc.oneof(fc.string({ unit: "binary" }), fc.constantFrom(...ESCAPES)), { maxLength: 10 });

test("ansiRuns never emits a control character or a class outside the allowlist", async () => {
  const { ansiRuns } = await load("features/jobs.js");
  fc.assert(fc.property(parts, (chunks) => {
    const runs = ansiRuns(chunks.join(""));
    for (const run of runs) {
      assert.ok(!run.text.includes("\u001b"));
      assert.ok(!/[\u0000-\u0008\u000a-\u001f\u007f-\u009f]/.test(run.text));
      for (const name of run.classes) assert.match(name, ALLOWED_CLASS);
    }
  }));
});

test("incomplete and oversized escape sequences are dropped instead of printed", async () => {
  const { ansiRuns } = await load("features/jobs.js");
  assert.deepEqual(ansiRuns("tail\u001b[31"), [{ text: "tail", classes: [] }]);
  assert.deepEqual(ansiRuns(`\u001b[${"9".repeat(10000)}m`), []);
  assert.deepEqual(ansiRuns("\u001b[0mvisible"), [{ text: "visible", classes: [] }]);
});
