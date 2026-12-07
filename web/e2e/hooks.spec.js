"use strict";

const { expect, test } = require("@playwright/test");
const { password, username } = require("./env");
const { origin, post } = require("./api");

async function signInEnglish(page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
}

async function teamHeaders(page) {
  const profile = await page.evaluate(async () => (await fetch("/api/v1/me")).json());
  return { "X-Team-Id": profile.teams[0].id };
}

async function createTemplate(page, name) {
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name,
      tool: "shell",
      spec: { script: "#!/bin/sh\ntrue\n" },
      extra_vars: {},
    },
  });
  expect(created.status()).toBe(201);
  return created.json();
}

async function createHook(page, name, templateId) {
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/hooks", {
    headers,
    data: {
      name,
      match_alertname: "DiskSpaceLow",
      match_status: "firing",
      template_id: templateId,
      extra_vars: {},
    },
  });
  expect(created.status()).toBe(201);
  return created.json();
}

async function jobCount(page) {
  const headers = await teamHeaders(page);
  const response = await page.request.get("/api/v1/jobs?limit=1", { headers });
  return (await response.json()).total;
}

async function openHook(page, name) {
  await page.goto("/#/hooks");
  const row = page.locator("#hook-table tbody tr").filter({ hasText: name }).first();
  await expect(row).toBeVisible();
  return row;
}

test("the trigger confirmation names the target and Escape starts no job", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const template = await createTemplate(page, `Hook target ${suffix}`);
  const hook = await createHook(page, `Hook trigger ${suffix}`, template.id);
  const row = await openHook(page, hook.name);

  const before = await jobCount(page);
  await row.locator("[data-test]").click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm.getByRole("heading", { name: "Trigger now", exact: true })).toBeVisible();
  await expect(confirm).toContainText(template.name);
  await expect(confirm.locator("[data-dialog-cancel]")).toHaveText("Cancel");
  await expect(confirm.locator("[data-dialog-cancel]")).toBeFocused();

  await page.keyboard.press("Escape");
  await expect(confirm).toHaveCount(0);
  expect(await jobCount(page)).toBe(before);
});

test("the trigger confirmation starts exactly one job", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const template = await createTemplate(page, `Hook target ${suffix}`);
  const hook = await createHook(page, `Hook trigger ${suffix}`, template.id);
  const row = await openHook(page, hook.name);

  const before = await jobCount(page);
  await row.locator("[data-test]").click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm).toContainText(template.name);
  await confirm.locator('button[type="submit"]').click();

  await expect(page).toHaveURL(/#\/jobs\/[0-9a-f-]+$/);
  await expect.poll(() => jobCount(page)).toBe(before + 1);
  expect(await jobCount(page)).toBe(before + 1);
});

test("the deliveries table lists every webhook of the team", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const template = await createTemplate(page, `Hook delivery target ${suffix}`);
  const first = await createHook(page, `Hook delivery A ${suffix}`, template.id);
  const second = await createHook(page, `Hook delivery B ${suffix}`, template.id);

  for (const hook of [first, second]) {
    const response = await page.request.post(`${origin}/hooks/${hook.id}/${hook.token}`, {
      data: {
        status: "firing",
        alerts: [{
          status: "firing",
          labels: { alertname: "DiskSpaceLow", instance: "web-1" },
        }],
      },
    });
    expect(response.ok()).toBeTruthy();
  }

  await page.goto("/#/hooks");
  const rows = page.locator("#delivery-table tbody tr");
  await expect(rows.filter({ hasText: first.name })).toBeVisible();
  await expect(rows.filter({ hasText: second.name })).toBeVisible();
});
