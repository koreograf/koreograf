"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = () => import(pathToFileURL(join(__dirname, "..", "js", "features", "assistant.js")).href);

test("the assistant history keeps the twenty turns before the new message", async () => {
  const { assistantHistory } = await load();
  const turns = Array.from({ length: 25 }, (_, index) => ({ role: "user", content: String(index) }));
  const history = assistantHistory(turns);
  assert.equal(history.length, 20);
  assert.equal(history[0].content, "4");
  assert.equal(history[19].content, "23");
});

test("an assistant action maps to its confirmation copy", async () => {
  const { assistantActionKey } = await load();
  assert.equal(assistantActionKey("launch_template"), "assistant_confirm_launch_template");
  assert.equal(assistantActionKey("sync_inventory"), "assistant_confirm_sync_inventory");
  assert.equal(assistantActionKey("unknown"), "assistant_confirmation");
});

test("assistant answers render the safe markdown subset", async () => {
  const { assistantMarkdown } = await load();
  const html = assistantMarkdown("**Fett** und `kubectl get jobs`\n- eins\n- zwei\n[Logs](https://example.com/jobs)");
  assert.match(html, /<strong>Fett<\/strong>/);
  assert.match(html, /<code>kubectl get jobs<\/code>/);
  assert.match(html, /<ul><li>eins<\/li><li>zwei<\/li><\/ul>/);
  assert.match(html, /<a href="https:\/\/example\.com\/jobs" rel="noopener noreferrer" target="_blank">Logs<\/a>/);
});

test("assistant answers never execute HTML or unsafe links", async () => {
  const { assistantMarkdown } = await load();
  const html = assistantMarkdown('<img src=x onerror="window.__xss=1"> **Fett** [x](javascript:alert(1)) [y](https://example.com/?a="><script>)');
  assert.ok(!html.includes("<img"), "raw HTML reached the answer");
  assert.match(html, /&lt;img src=x onerror=&quot;window\.__xss=1&quot;&gt;/);
  assert.ok(!html.includes("<script"), "a URL injected markup");
  assert.ok(!html.includes('href="javascript:'), "an unsafe link scheme reached the answer");
  assert.match(html, /<strong>Fett<\/strong>/);
});

test("the German assistant copy says Vorlage and names the confirmation", () => {
  const de = JSON.parse(readFileSync(join(__dirname, "..", "i18n", "assistant", "de.json"), "utf8"));
  const en = JSON.parse(readFileSync(join(__dirname, "..", "i18n", "assistant", "en.json"), "utf8"));
  assert.equal(de.assistant_confirm_launch_template, "Vorlage {name} starten?");
  assert.ok(!JSON.stringify(de).includes("Template"), "the German copy still says Template");
  assert.match(de.assistant_hint, /Bestätigung/);
  assert.match(en.assistant_hint, /confirm/i);
});
