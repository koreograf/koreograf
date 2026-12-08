"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

async function mountLog(tool) {
  const { appendLog } = await load("features/jobs.js");
  document.body.replaceChildren();
  const log = document.createElement("div");
  log.id = "log";
  document.body.appendChild(log);
  appendLog({ stream: "stdout", line: "KOREOGRAF job 1 started" });
  log.koreografLog.tool = tool;
  return { log, appendLog };
}

function runText(runs) {
  return runs.map((run) => run.text).join("");
}

function textOf(element) {
  return element.children.map((child) => child.textContent).join("");
}

function runClass(runs, text) {
  const run = runs.find((item) => item.text === text);
  return run ? run.classes : null;
}

test("ansible headings, status lines, and quiet lines get pattern classes", async () => {
  const { patternRuns } = await load("features/jobs.js");
  assert.deepEqual(runClass(patternRuns("PLAY [all] ***", "ansible"), "PLAY [all] ***"), ["log-head"]);
  assert.deepEqual(runClass(patternRuns("TASK [Gathering Facts] ***", "ansible"), "TASK [Gathering Facts] ***"), ["log-head"]);
  assert.deepEqual(runClass(patternRuns("RUNNING HANDLER [restart] ***", "ansible"), "RUNNING HANDLER [restart] ***"), ["log-head"]);
  assert.deepEqual(runClass(patternRuns("PLAY RECAP ***", "ansible"), "PLAY RECAP ***"), ["log-head"]);
  assert.deepEqual(runClass(patternRuns("ok: [web-1]", "ansible"), "ok: [web-1]"), ["log-ok"]);
  assert.deepEqual(runClass(patternRuns("changed: [web-1]", "ansible"), "changed: [web-1]"), ["log-changed"]);
  assert.deepEqual(runClass(patternRuns("skipping: [web-2]", "ansible"), "skipping: [web-2]"), ["log-quiet"]);
  assert.deepEqual(runClass(patternRuns("included: /tmp/tasks.yml for web-1", "ansible"), "included: /tmp/tasks.yml for web-1"), ["log-quiet"]);
});

test("recap counters colour only non-zero values", async () => {
  const { patternRuns } = await load("features/jobs.js");
  const recap = "web-1 : ok=2 changed=1 unreachable=0 failed=0 skipped=0 rescued=0 ignored=0";
  const runs = patternRuns(recap, "ansible");
  assert.equal(runText(runs), recap);
  assert.deepEqual(runClass(runs, "ok=2"), ["log-ok"]);
  assert.deepEqual(runClass(runs, "changed=1"), ["log-changed"]);
  assert.deepEqual(runClass(runs, "unreachable=0"), []);
  assert.deepEqual(runClass(runs, "failed=0"), []);

  const zero = "web-1 : ok=0 changed=0 unreachable=0 failed=0 skipped=0 rescued=0 ignored=0";
  assert.ok(patternRuns(zero, "ansible").every((run) => run.classes.length === 0));

  const failed = "web-1 : ok=0 changed=0 unreachable=1 failed=1 skipped=0 rescued=0 ignored=0";
  assert.deepEqual(runClass(patternRuns(failed, "ansible"), "failed=1"), ["log-error"]);
  assert.deepEqual(runClass(patternRuns(failed, "ansible"), "unreachable=1"), ["log-error"]);
});

test("opentofu errors and summaries get pattern classes", async () => {
  const { patternRuns } = await load("features/jobs.js");
  assert.deepEqual(runClass(patternRuns("Error: Invalid reference", "opentofu"), "Error: Invalid reference"), ["log-error"]);
  assert.deepEqual(runClass(patternRuns("│ Error: Invalid reference", "opentofu"), "│ Error: Invalid reference"), ["log-error"]);
  assert.deepEqual(runClass(patternRuns("Plan: 1 to add, 0 to change, 0 to destroy.", "opentofu"), "Plan: 1 to add, 0 to change, 0 to destroy."), ["log-head"]);
  assert.deepEqual(runClass(patternRuns("Apply complete! Resources: 1 added, 0 changed, 0 destroyed.", "opentofu"), "Apply complete! Resources: 1 added, 0 changed, 0 destroyed."), ["log-head"]);
});

test("shell output keeps no pattern class", async () => {
  const { patternRuns } = await load("features/jobs.js");
  assert.deepEqual(patternRuns("ok: [web-1]", "shell"), [{ text: "ok: [web-1]", classes: [] }]);
});

test("a coloured line keeps the plain text", async () => {
  const { patternRuns } = await load("features/jobs.js");
  for (const text of ["PLAY [all] ***", "ok: [web-1]", "changed: [web-1]", "Error: boom", "plain output"]) {
    assert.equal(runText(patternRuns(text, "ansible")), text);
  }
});

test("a failure line keeps its class instead of a pattern class", async () => {
  const { log, appendLog } = await mountLog("ansible");
  appendLog({ stream: "stdout", line: "fatal: [web-1]: FAILED! => {}" });
  const line = log.children.at(-1);
  assert.equal(line.className, "fail");
  assert.equal(line.querySelectorAll(".log-error").length, 0);
  assert.equal(textOf(line), "fatal: [web-1]: FAILED! => {}");
});

test("a line with ansi colours keeps the ansi classes", async () => {
  const { log, appendLog } = await mountLog("ansible");
  appendLog({ stream: "stdout", line: "\u001b[32mok: [web-1]\u001b[0m" });
  const line = log.children.at(-1);
  assert.equal(line.className, "");
  assert.equal(line.querySelectorAll(".log-ok").length, 0);
  assert.match(line.querySelector(".ansi-fg-green").className, /ansi-fg-green/);
  assert.equal(textOf(line), "ok: [web-1]");
});

test("galaxy install output keeps its current classification", async () => {
  const { log, appendLog } = await mountLog("ansible");
  appendLog({ stream: "stdout", line: "ansible-galaxy collection install community.general" });
  assert.equal(log.children.at(-1).className, "");
  appendLog({ stream: "stdout", line: "ok: [web-1]" });
  assert.equal(log.children.at(-1).querySelectorAll(".log-ok").length, 0);
  appendLog({ stream: "system", line: "KOREOGRAF galaxy done" });
  appendLog({ stream: "stdout", line: "ok: [web-1]" });
  assert.equal(log.children.at(-1).querySelectorAll(".log-ok").length, 1);
});

test("search highlighting keeps the pattern class and the plain text", async () => {
  const { log, appendLog } = await mountLog("ansible");
  log.koreografLog.query = "web-1";
  appendLog({ stream: "stdout", line: "ok: [web-1]" });
  const line = log.children.at(-1);
  const marks = line.querySelectorAll("mark.log-hit");
  assert.deepEqual(marks.map((mark) => mark.textContent), ["web-1"]);
  assert.match(marks[0].className, /log-ok/);
  assert.equal(textOf(line), "ok: [web-1]");
  assert.equal(line.koreografRaw, "ok: [web-1]");
});

test("a 4000 character line stays fast", async () => {
  const { patternRuns } = await load("features/jobs.js");
  const lines = ["x".repeat(4000), `host${" ".repeat(3990)} : ok=1`];
  const start = process.hrtime.bigint();
  for (let index = 0; index < 100; index += 1) {
    for (const line of lines) patternRuns(line, "ansible");
  }
  const elapsed = Number(process.hrtime.bigint() - start) / 1e6;
  assert.ok(elapsed < 2000, `pattern matching took ${elapsed.toFixed(1)} ms`);
});
