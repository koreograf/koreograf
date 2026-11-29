"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const fc = require("fast-check");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

fc.configureGlobal({ numRuns: 400, seed: 733 });

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

const GALAXY_LINES = [
  "ansible-galaxy collection install community.general",
  "ansible-galaxy role install geerlingguy.docker",
  "ERROR! Collection community.general was not found",
  "Galaxy install failed. The existing cache is used anyway.",
  "Role install failed. The existing cache is used anyway.",
];

const FAILURE_LINES = [
  'fatal: [web-1]: FAILED! => {"msg": "boom"}',
  'web-1 | UNREACHABLE! => {"msg": "unreachable"}',
  "web-1 : ok=1 changed=0 failed=1 unreachable=0 skipped=0",
  "web-1 : ok=0 changed=0 failed=0 unreachable=2 skipped=0",
  "PLAY RECAP failed=2 unreachable=0",
];

const PLAIN_LINES = [
  "PLAY [all] ***",
  "TASK [Gathering Facts] ***",
  "ok: [web-1]",
  "changed: [web-1]",
  "skipping: [web-2]",
  "KOREOGRAF job 1 started",
  "included: /tmp/tasks.yml for web-1",
  "PLAY RECAP ok=3 changed=1 failed=0 unreachable=0",
];

const event = fc.tuple(
  fc.constantFrom(
    ...GALAXY_LINES.map((line) => ({ kind: "galaxy", line })),
    ...FAILURE_LINES.map((line) => ({ kind: "failure", line })),
    ...PLAIN_LINES.map((line) => ({ kind: "plain", line })),
  ),
  fc.constantFrom("stdout", "stderr", "system"),
).map(([item, stream]) => ({ ...item, stream }));

const host = fc.record({
  host: fc.string({ minLength: 1, maxLength: 12 }),
  ok: fc.nat({ max: 3 }),
  failed: fc.nat({ max: 2 }),
  unreachable: fc.nat({ max: 2 }),
});

test("a failure line stays a failure whatever Galaxy lines come before it", async () => {
  const { classifyLogLine } = await load("features/jobs.js");
  fc.assert(fc.property(fc.array(event, { maxLength: 12 }), (events) => {
    const log = { dataset: {} };
    for (const item of events) {
      const kind = classifyLogLine(log, { stream: item.stream, line: item.line });
      if (item.kind === "failure") assert.equal(kind, "fail", item.line);
      if (item.kind === "plain") assert.notEqual(kind, "fail", item.line);
    }
  }));
});

test("the default host filter never hides a failing host", async () => {
  const { defaultHostListStatus, recapFailed, recapMatches } = await load("features/jobs.js");
  const status = fc.option(fc.constantFrom("successful", "failed", "running", "canceled", "pending"), { nil: null });
  fc.assert(fc.property(status, fc.array(host, { maxLength: 10 }), (jobStatus, rows) => {
    const job = jobStatus ? { status: jobStatus } : null;
    const listStatus = defaultHostListStatus(job);
    assert.equal(listStatus, jobStatus === "successful" ? "all" : "problems");
    for (const row of rows) {
      if (recapFailed(row)) assert.equal(recapMatches(row, listStatus), true, row.host);
    }
  }));
});

test("the gap notice names the omitted line count and keeps earlier lines", async () => {
  const { appendLog, logGapText } = await load("features/jobs.js");
  const i18n = await load("core/i18n.js");
  i18n.setCatalog("de", { log_gap: "{count} lines in the middle are not shown." });
  fc.assert(fc.property(fc.integer({ min: 0, max: 100000 }), (count) => {
    assert.match(logGapText(count), new RegExp(`(^|\\D)${count}(\\D|$)`));
  }));

  document.body.replaceChildren();
  const log = document.createElement("div");
  log.id = "log";
  document.body.appendChild(log);
  appendLog({ stream: "stdout", line: "first line" });
  const first = log.children[0];
  appendLog({ stream: "gap", line: 42 });
  assert.equal(log.children[0], first);
  assert.equal(first.children.map((child) => child.textContent).join(""), "first line");
  assert.match(log.children[1].textContent, /42/);
});
