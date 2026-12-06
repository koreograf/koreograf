"use strict";

const { expect, test } = require("@playwright/test");
const {
  assistantPanelScenario,
  createShellTemplate,
  disableAssistant,
  enableAssistant,
  signIn,
  startFakeLlm,
  teamId,
} = require("./assistant-helpers");

test.describe("assistant panel", () => {
  let fake;

  test.beforeAll(async () => {
    fake = await startFakeLlm();
  });

  test.afterAll(async () => {
    if (fake) await fake.close();
  });

  test.afterEach(async ({ page }) => {
    await disableAssistant(page);
  });

  test("opens from a failed job and keeps the conversation across pages", async ({ page }) => {
    test.setTimeout(120000);
    await page.setViewportSize({ width: 1280, height: 900 });
    await assistantPanelScenario(page, fake);
  });

  test("the launcher never covers a focused template control", async ({ page }) => {
    test.setTimeout(90000);
    await page.setViewportSize({ width: 1440, height: 900 });
    await signIn(page);
    const team = await teamId(page);
    const suffix = Date.now();
    for (let index = 0; index < 14; index += 1) {
      await createShellTemplate(page, team, `Overlap ${suffix} ${index}`, "#!/bin/sh\ntrue\n");
    }
    await enableAssistant(page, fake.endpoint);
    await page.goto("/#/templates");
    await expect(page.locator("#assistant-toggle")).toBeVisible();
    const covered = await page.evaluate(() => {
      const toggle = document.querySelector("#assistant-toggle");
      const main = document.querySelector("main");
      const focusables = [...main.querySelectorAll('a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])')]
        .filter((element) => element.getClientRects().length > 0);
      for (const element of focusables) {
        element.focus();
        const target = element.getBoundingClientRect();
        const launcher = toggle.getBoundingClientRect();
        const overlaps = target.right > launcher.left
          && target.left < launcher.right
          && target.bottom > launcher.top
          && target.top < launcher.bottom;
        if (overlaps) return element.textContent || element.tagName;
      }
      return null;
    });
    expect(covered).toBeNull();
  });
});
