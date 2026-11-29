"use strict";

require("./dom-stub.js");
const assert = require("node:assert/strict");
const fc = require("fast-check");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

fc.configureGlobal({ numRuns: 500, seed: 733 });

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

test("a non-zero day count never renders as a zero-height bar", async () => {
  const { chartBarHeight } = await load("features/dashboard.js");
  fc.assert(fc.property(
    fc.array(fc.nat({ max: 100000 }), { minLength: 1, maxLength: 20 }),
    (counts) => {
      const max = Math.max(1, ...counts);
      for (const count of counts) {
        const height = chartBarHeight(count, max);
        if (count > 0) assert.ok(height >= 4, `count ${count} rendered at ${height}`);
        assert.ok(Number.isFinite(height));
      }
    },
  ));
});

test("bar heights keep the order of the counts", async () => {
  const { chartBarHeight } = await load("features/dashboard.js");
  fc.assert(fc.property(
    fc.array(fc.nat({ max: 100000 }), { minLength: 2, maxLength: 20 }),
    (counts) => {
      const max = Math.max(1, ...counts);
      const heights = counts.map((count) => chartBarHeight(count, max));
      for (let left = 0; left < counts.length; left += 1) {
        for (let right = 0; right < counts.length; right += 1) {
          if (counts[left] <= counts[right]) {
            assert.ok(heights[left] <= heights[right], `${counts[left]} vs ${counts[right]}`);
          }
        }
      }
    },
  ));
});

test("a day with jobs renders a chart pair and an empty day does not", async () => {
  const { dashboardChart } = await load("features/dashboard.js");
  fc.assert(fc.property(fc.array(fc.nat({ max: 50 }), { minLength: 1, maxLength: 10 }), (counts) => {
    const series = counts.map((count, index) => ({
      date: `2026-11-${String(index + 1).padStart(2, "0")}`,
      started: count,
    }));
    const html = dashboardChart(series, "jobs_per_day");
    const pairs = (html.match(/class="chart-pair" style="height:(\d+)%"/g) || [])
      .map((pair) => Number(pair.match(/height:(\d+)%/)[1]));
    assert.equal(pairs.length, counts.filter((count) => count > 0).length);
    assert.ok(pairs.every((height) => height >= 4));
  }));
});
