"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const fc = require("fast-check");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

fc.configureGlobal({ numRuns: 5000, seed: 733 });

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

const ENTITIES = [
  ["&lt;", "<"],
  ["&gt;", ">"],
  ["&quot;", '"'],
  ["&#39;", "'"],
  ["&amp;", "&"],
];

function decode(text) {
  return ENTITIES.reduce((out, [entity, char]) => out.replaceAll(entity, char), text);
}

test("esc leaves no markup character and decodes back to the input", async () => {
  const { esc } = await load("core/dom.js");
  fc.assert(fc.property(fc.string({ unit: "binary" }), (text) => {
    const escaped = esc(text);
    assert.doesNotMatch(escaped, /[<>"']/);
    const raw = escaped.match(/&/g) || [];
    const encoded = escaped.match(/&(?:amp|lt|gt|quot|#39);/g) || [];
    assert.equal(raw.length, encoded.length);
    assert.equal(decode(escaped), text);
  }));
});
