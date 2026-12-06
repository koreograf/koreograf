"use strict";

const AxeBuilder = require("@axe-core/playwright").default;
const { expect, test } = require("@playwright/test");
const { password, username } = require("./env");
const { post } = require("./api");

async function signIn(page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Operations" })).toBeVisible();
}

async function teamId(page) {
  return page.evaluate(async () => {
    const response = await fetch("/api/v1/me");
    return (await response.json()).teams[0].id;
  });
}

test("the language button keeps its visible code in the accessible name", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: /Sprache/ })).toBeVisible();
  const login = await new AxeBuilder({ page }).withRules(["label-content-name-mismatch"]).analyze();
  expect(login.violations).toEqual([]);

  await signIn(page);
  const overview = await new AxeBuilder({ page }).withRules(["label-content-name-mismatch"]).analyze();
  expect(overview.violations).toEqual([]);
});

test("every member role select has an accessible name", async ({ page }) => {
  await signIn(page);
  const id = await teamId(page);
  const suffix = Date.now().toString(36);
  const member = `a11y-member-${suffix}`;
  const created = await post(page.request, "/api/v1/users", {
    data: {
      username: member,
      display_name: `A11y Member ${suffix}`,
      password: "a11y-member-pass",
      is_admin: false,
    },
  });
  expect(created.status()).toBe(201);
  const headers = { "X-Team-Id": id };
  const added = await post(page.request, `/api/v1/teams/${id}/members`, {
    headers,
    data: { username: member, role: "viewer" },
  });
  expect(added.status()).toBe(201);

  await page.goto("/#/team");
  await expect(page.getByRole("heading", { level: 1, name: "Team", exact: true })).toBeVisible();
  await expect(page.locator("[data-member-role]").first()).toBeVisible();
  const result = await new AxeBuilder({ page }).withRules(["select-name"]).analyze();
  expect(result.violations).toEqual([]);
});

test("the workflow add ports meet the target size rule at 1440 by 900", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await signIn(page);
  const id = await teamId(page);
  const headers = { "X-Team-Id": id };
  const suffix = Date.now().toString(36);
  const template = await post(page.request, "/api/v1/templates", {
    headers,
    data: { name: `A11y port ${suffix}`, tool: "shell", spec: { script: "echo a11y\n" } },
  });
  expect(template.status()).toBe(201);
  const target = await template.json();
  const workflow = await post(page.request, "/api/v1/workflows", {
    headers,
    data: {
      name: `A11y ports ${suffix}`,
      graph: {
        nodes: [
          { id: "start", template_id: target.id, name: "Start", x: 100, y: 100 },
          { id: "finish", template_id: target.id, name: "Finish", x: 440, y: 220 },
        ],
        edges: [],
      },
    },
  });
  expect(workflow.status()).toBe(201);
  const flow = await workflow.json();

  await page.goto(`/#/workflows/${flow.id}`);
  await expect(page.locator("[data-add-port]").first()).toBeVisible();
  await expect(page.locator("#board")).toHaveAttribute("data-view-scale", "1");
  const sizes = await page.locator("[data-add-port]").evaluateAll((elements) =>
    elements.map((element) => {
      const box = element.getBoundingClientRect();
      return { width: box.width, height: box.height };
    }),
  );
  expect(sizes.length).toBeGreaterThan(0);
  for (const size of sizes) {
    expect(size.width).toBeGreaterThanOrEqual(24);
    expect(size.height).toBeGreaterThanOrEqual(24);
  }
  const result = await new AxeBuilder({ page }).withRules(["target-size"]).analyze();
  expect(result.violations).toEqual([]);
});
