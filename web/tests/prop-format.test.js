"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const fc = require("fast-check");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

fc.configureGlobal({ numRuns: 500, seed: 733 });

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

test("bytes always renders one non-negative value with a unit", async () => {
  const { bytes } = await load("core/format.js");
  fc.assert(fc.property(fc.nat({ max: 1000000000 }), (value) => {
    const text = bytes(value);
    assert.match(text, /^\d+(?:\.\d)? (?:B|KiB|MiB)$/);
    assert.ok(Number.parseFloat(text) >= 0);
  }));
});

test("spanText keeps the duration for finished phases and hides pending ones", async () => {
  const { spanText } = await load("core/format.js");
  const duration = fc.integer({ min: 0, max: 100000 });
  const start = fc.integer({ min: 0, max: 4000000000000 });
  fc.assert(fc.property(start, duration, fc.constantFrom("successful", "failed", "canceled"), (from, secs, phase) => {
    const end = from + secs * 1000;
    const text = spanText(new Date(from).toISOString(), new Date(end).toISOString(), phase);
    const mins = Math.floor(secs / 60);
    const rest = secs % 60;
    assert.equal(text, mins <= 0 ? `${secs}s` : `${mins}m ${String(rest).padStart(2, "0")}s`);
  }));
  fc.assert(fc.property(start, duration, fc.constantFrom("pending", "skipped"), (from, secs, phase) => {
    const end = from + secs * 1000;
    assert.equal(spanText(new Date(from).toISOString(), new Date(end).toISOString(), phase), "—");
  }));
});

test("an unparsable start or end leaves the span empty", async () => {
  const { spanText } = await load("core/format.js");
  const invalid = fc.string({ maxLength: 25 })
    .map((value) => `\u0000${value}`)
    .filter((value) => Number.isNaN(Date.parse(value)));
  fc.assert(fc.property(invalid, (value) => {
    assert.equal(spanText(value, new Date().toISOString(), "successful"), "—");
    assert.equal(spanText(new Date().toISOString(), value, "successful"), "—");
  }));
});
