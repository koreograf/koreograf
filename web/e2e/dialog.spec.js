"use strict";

const { expect, test } = require("@playwright/test");
const { password, username } = require("./env");
const { post } = require("./api");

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
  return { headers, template: await created.json() };
}

test("the delete confirmation focuses Cancel and Enter keeps the template", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const { headers, template } = await createTemplate(page, `Focus delete ${suffix}`);
  await page.goto(`/#/templates?edit=${template.id}`);
  const editor = page.locator("#template-dialog");
  await expect(editor.getByRole("heading", { name: "Edit template" })).toBeVisible();

  await editor.locator("#delete-template").click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm).toBeVisible();
  const cancel = confirm.locator("[data-dialog-cancel]");
  await expect(cancel).toHaveText("Cancel");
  await expect(cancel).toBeFocused();

  await page.keyboard.press("Enter");
  await expect(confirm).toHaveCount(0);
  await expect(editor).toBeVisible();
  const stored = await (await page.request.get("/api/v1/templates", { headers })).json();
  expect(stored.some((item) => item.id === template.id)).toBe(true);
});

test("the discard dialog labels the safe action and focuses it", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const { template } = await createTemplate(page, `Focus discard ${suffix}`);
  await page.goto(`/#/templates?edit=${template.id}`);
  const editor = page.locator("#template-dialog");
  await expect(editor.getByRole("heading", { name: "Edit template" })).toBeVisible();
  await editor.locator('input[name="name"]').fill(`Edited ${suffix}`);

  await page.keyboard.press("Escape");
  const discard = page.locator("#confirm-dialog");
  await expect(discard.getByRole("heading", { name: "Discard unsaved changes?" })).toBeVisible();
  await expect(discard.locator("[data-dialog-cancel]")).toHaveText("Keep editing");
  await expect(discard.locator('button[type="submit"]')).toHaveText("Discard");
  await expect(discard.locator("[data-dialog-cancel]")).toBeFocused();

  await page.keyboard.press("Enter");
  await expect(discard).toHaveCount(0);
  await expect(editor).toBeVisible();
});
