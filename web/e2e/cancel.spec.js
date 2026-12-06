"use strict";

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

async function teamHeaders(page) {
  const profile = await page.evaluate(async () => (await fetch("/api/v1/me")).json());
  return { "X-Team-Id": profile.teams[0].id };
}

test("confirms before canceling a running job", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signIn(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name: `Cancel confirm ${suffix}`,
      tool: "shell",
      spec: { script: "#!/bin/sh\necho \"cancel confirm start\"\nsleep 30\n" },
      extra_vars: {},
    },
  });
  expect(created.status()).toBe(201);
  const template = await created.json();
  const launched = await post(page.request, `/api/v1/templates/${template.id}/launch`, {
    headers,
    data: { extra_vars: {} },
  });
  expect(launched.status()).toBe(202);
  const job = await launched.json();
  await expect.poll(async () => {
    const response = await page.request.get(`/api/v1/jobs/${job.id}`, { headers });
    return (await response.json()).status;
  }, { timeout: 30000 }).toBe("running");

  await page.goto(`/#/jobs/${job.id}`);
  await page.getByRole("button", { name: "Cancel job", exact: true }).click();
  const dialog = page.locator("#confirm-dialog");
  await expect(dialog).toContainText(template.name);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  const running = await page.request.get(`/api/v1/jobs/${job.id}`, { headers });
  expect((await running.json()).status).toBe("running");

  await page.getByRole("button", { name: "Cancel job", exact: true }).click();
  await page.locator("#confirm-dialog").getByRole("button", { name: "Cancel job", exact: true }).click();
  await expect(page.locator(".main .pill").first()).toHaveText("Canceled", { timeout: 30000 });
  await expect.poll(async () => {
    const response = await page.request.get(`/api/v1/jobs/${job.id}`, { headers });
    return (await response.json()).status;
  }, { timeout: 30000 }).toBe("canceled");
});
