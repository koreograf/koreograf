"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const fc = require("fast-check");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

fc.configureGlobal({ numRuns: 200, seed: 733 });

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

function matches(item, tool, query, group) {
  const needle = String(query || "").trim().toLowerCase();
  const groupId = item.group_id || "";
  if (tool !== "all" && item.tool !== tool) return false;
  if (group === "ungrouped" && groupId) return false;
  if (group !== "all" && group !== "ungrouped" && groupId !== group) return false;
  if (!needle) return true;
  const spec = item.spec || {};
  return [item.name, item.description, item.tool, item.entrypoint, spec.tags, spec.skip_tags, spec.limit]
    .join(" ")
    .toLowerCase()
    .includes(needle);
}

const groupSpec = fc.record({
  name: fc.string({ maxLength: 20 }),
  position: fc.integer({ min: -5, max: 5 }),
});

const scenario = fc.array(groupSpec, { maxLength: 4 }).chain((groups) => {
  const withIds = groups.map((group, index) => ({ ...group, id: `group-${index}` }));
  const ids = withIds.map((group) => group.id);
  const template = fc.record({
    id: fc.string({ minLength: 1, maxLength: 10 }),
    name: fc.string({ maxLength: 20 }),
    description: fc.string({ maxLength: 20 }),
    tool: fc.constantFrom("ansible", "opentofu", "shell"),
    entrypoint: fc.string({ maxLength: 20 }),
    group_id: fc.constantFrom("", ...ids),
    spec: fc.record({
      tags: fc.string({ maxLength: 10 }),
      skip_tags: fc.string({ maxLength: 10 }),
      limit: fc.string({ maxLength: 10 }),
    }),
  });
  return fc.record({
    groups: fc.constant(withIds),
    items: fc.array(template, { maxLength: 10 }),
    tool: fc.constantFrom("all", "ansible", "opentofu", "shell"),
    query: fc.string({ maxLength: 10 }),
    group: fc.constantFrom("all", "ungrouped", ...ids),
  });
});

test("template filtering keeps exactly the matching templates", async () => {
  const { filterTemplates } = await load("features/templates.js");
  fc.assert(fc.property(scenario, ({ items, tool, query, group }) => {
    const shown = filterTemplates(items, tool, query, group);
    assert.deepEqual(
      shown.map((item) => item.id),
      items.filter((item) => matches(item, tool, query, group)).map((item) => item.id),
    );
  }));
});

test("grouped sections show every matching template once and no empty filtered header", async () => {
  const { filterTemplates, templateSections } = await load("features/templates.js");
  fc.assert(fc.property(scenario, ({ groups, items, tool, query, group }) => {
    const shown = filterTemplates(items, tool, query, group);
    const filtered = tool !== "all" || Boolean(query.trim());
    const sections = templateSections(shown, groups, group, filtered);
    if (!groups.length) {
      assert.deepEqual(sections, []);
      return;
    }
    const listed = sections.flatMap((section) => section.templates.map((item) => item.id));
    assert.deepEqual(listed.slice().sort(), shown.map((item) => item.id).sort());
    assert.equal(new Set(listed).size, listed.length);
    if (filtered) assert.ok(sections.every((section) => section.templates.length > 0));
  }));
});

test("an empty filter with no group selection shows every template", async () => {
  const { filterTemplates, templateSections } = await load("features/templates.js");
  fc.assert(fc.property(scenario, ({ groups, items }) => {
    assert.equal(filterTemplates(items, "all", "", "all").length, items.length);
    if (!groups.length) return;
    const sections = templateSections(items, groups, "all", false);
    const listed = sections.flatMap((section) => section.templates.map((item) => item.id));
    assert.deepEqual(listed.slice().sort(), items.map((item) => item.id).sort());
  }));
});
