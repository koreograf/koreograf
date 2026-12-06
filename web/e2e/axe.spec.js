"use strict";

const AxeBuilder = require("@axe-core/playwright").default;
const { expect, test } = require("@playwright/test");
const { password, username } = require("./env");

const tags = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

async function applyTheme(page, theme) {
  await page.evaluate((mode) => localStorage.setItem("koreograf.theme", mode), theme);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
}

async function signIn(page) {
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Operations" })).toBeVisible();
}

async function expectNoViolations(page, label) {
  const result = await new AxeBuilder({ page }).withTags(tags).analyze();
  expect(result.violations, `${label}\n${JSON.stringify(result.violations, null, 2)}`).toEqual([]);
}

test("the sign-in page passes the accessibility sweep in both themes", async ({ page }) => {
  test.setTimeout(60000);
  for (const theme of ["light", "dark"]) {
    await page.goto("/");
    await applyTheme(page, theme);
    await expect(page.getByRole("button", { name: /Sprache/ })).toBeVisible();
    await expectNoViolations(page, `sign-in ${theme}`);
  }
});

test("the main routes pass the accessibility sweep in both themes", async ({ page }) => {
  test.setTimeout(180000);
  await page.goto("/");
  await applyTheme(page, "light");
  await signIn(page);

  const routes = [
    { hash: "#/", heading: "Operations" },
    { hash: "#/jobs", heading: "Jobs" },
    { hash: "#/templates", heading: "Templates" },
    { hash: "#/schedules", heading: "Schedules" },
    { hash: "#/workflows", heading: "Workflows" },
    { hash: "#/inventories", heading: "Inventories" },
    { hash: "#/credentials", heading: "Credentials" },
    { hash: "#/team", heading: "Team" },
    { hash: "#/settings", heading: "Settings" },
  ];

  for (const theme of ["light", "dark"]) {
    await page.evaluate((mode) => localStorage.setItem("koreograf.theme", mode), theme);
    await page.reload();
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    for (const route of routes) {
      await page.goto(`/${route.hash}`);
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
      await expect(page.getByRole("heading", { level: 1, name: route.heading, exact: true })).toBeVisible();
      await expectNoViolations(page, `${route.hash} ${theme}`);
    }
  }
});
