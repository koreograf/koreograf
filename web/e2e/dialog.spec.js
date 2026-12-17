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

async function createRunningJob(page, name) {
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name,
      tool: "shell",
      spec: { script: "#!/bin/sh\necho \"double click start\"\nsleep 30\n" },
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
  return { headers, job };
}

test("a double click on a confirmation does not click through to the page", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const { headers, job } = await createRunningJob(page, `Click through ${suffix}`);
  await page.goto(`/#/jobs/${job.id}`);
  await expect(page.getByRole("button", { name: "Cancel job", exact: true })).toBeVisible({ timeout: 30000 });

  await page.getByRole("button", { name: "Cancel job", exact: true }).click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm).toBeVisible();

  await page.evaluate(() => {
    window.clicksOutsideDialog = 0;
    document.addEventListener("click", (event) => {
      const target = event.target;
      if (!(target instanceof Element) || target.closest(".overlay")) return;
      if (target.closest(".main, a, button, input, select, textarea, [role=button]")) window.clicksOutsideDialog += 1;
    }, true);
  });

  const box = await confirm.locator('button[type="submit"]').boundingBox();
  await page.mouse.dblclick(box.x + box.width / 2, box.y + box.height / 2);

  await expect.poll(async () => {
    const response = await page.request.get(`/api/v1/jobs/${job.id}`, { headers });
    return (await response.json()).status;
  }, { timeout: 30000 }).toBe("canceled");
  expect(await page.evaluate(() => window.clicksOutsideDialog), "the second click reached the page").toBe(0);
});

test("an open editor and its confirmation close when the route changes", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const { headers, template } = await createTemplate(page, `Route close ${suffix}`);
  await page.goto(`/#/templates?edit=${template.id}`);
  const editor = page.locator("#template-dialog");
  await expect(editor.getByRole("heading", { name: "Edit template" })).toBeVisible();

  await editor.locator("#delete-template").click();
  await expect(page.locator("#confirm-dialog")).toBeVisible();
  await page.evaluate(() => { window.location.hash = "#/jobs"; });

  await expect(page.getByRole("heading", { level: 1, name: "Jobs" })).toBeVisible();
  await expect(page.locator(".overlay")).toHaveCount(0);
  const stored = await (await page.request.get("/api/v1/templates", { headers })).json();
  expect(stored.some((item) => item.id === template.id)).toBe(true);
});

test("the settings reset focuses Cancel, names the effect, and Enter keeps the settings", async ({ page }) => {
  await signInEnglish(page);
  const resets = [];
  page.on("request", (request) => {
    if (request.method() === "PUT" && new URL(request.url()).pathname === "/api/v1/settings") resets.push(request.url());
  });
  await page.goto("/#/settings");
  await page.getByRole("button", { name: "Use environment variables", exact: true }).click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm.getByRole("heading", { name: "Reset settings to the environment?", exact: true })).toBeVisible();
  await expect(confirm.getByText(/default execution environments/)).toBeVisible();
  await expect(confirm.locator("[data-dialog-cancel]")).toHaveText("Cancel");
  await expect(confirm.locator('button[type="submit"]')).toHaveText("Reset");
  await expect(confirm.locator("[data-dialog-cancel]")).toBeFocused();

  await page.keyboard.press("Enter");
  await expect(confirm).toHaveCount(0);
  expect(resets).toHaveLength(0);
});

test("clearing the cache focuses Cancel and Enter keeps the cache", async ({ page }) => {
  await signInEnglish(page);
  const clears = [];
  page.on("request", (request) => {
    if (request.method() === "DELETE" && new URL(request.url()).pathname === "/api/v1/cache") clears.push(request.url());
  });
  await page.goto("/#/cache");
  await expect(page.getByRole("heading", { level: 1, name: "Dependency cache", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Clear cache", exact: true }).click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm.getByRole("heading", { name: "Clear cache", exact: true })).toBeVisible();
  await expect(confirm.getByText(/OpenTofu state is kept/)).toBeVisible();
  await expect(confirm.locator("[data-dialog-cancel]")).toBeFocused();

  await page.keyboard.press("Enter");
  await expect(confirm).toHaveCount(0);
  expect(clears).toHaveLength(0);
});

test("removing an inventory source focuses Cancel and Enter keeps the source", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/inventories", {
    headers,
    data: {
      name: `Focus inventory ${suffix}`,
      sources: [{ kind: "ini", name: `Focus source ${suffix}`, body: "[all]\nlocalhost ansible_connection=local\n" }],
    },
  });
  expect(created.status()).toBe(201);
  const inventory = await created.json();
  const source = inventory.sources[0];
  await page.goto(`/#/inventories/${inventory.id}`);
  await page.locator(`[data-drop-source="${source.id}"]`).click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm.getByRole("heading", { name: "Remove", exact: true })).toBeVisible();
  await expect(confirm).toContainText(`Remove source "${source.name}"?`);
  await expect(confirm.locator("[data-dialog-cancel]")).toBeFocused();

  await page.keyboard.press("Enter");
  await expect(confirm).toHaveCount(0);
  const stored = await (await page.request.get(`/api/v1/inventories/${inventory.id}`, { headers })).json();
  expect(stored.sources.some((item) => item.id === source.id)).toBe(true);
});

test("deleting a workflow focuses Cancel and Enter keeps the workflow", async ({ page }) => {
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/workflows", {
    headers,
    data: { name: `Focus workflow ${suffix}`, graph: { nodes: [], edges: [] } },
  });
  expect(created.status()).toBe(201);
  const workflow = await created.json();
  await page.goto(`/#/workflows/${workflow.id}`);
  await page.getByRole("tab", { name: "Danger zone", exact: true }).click();
  await page.locator("#wf-delete").click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm.getByRole("heading", { name: "Delete", exact: true })).toBeVisible();
  await expect(confirm).toContainText(`Delete workflow "${workflow.name}"?`);
  await expect(confirm.locator("[data-dialog-cancel]")).toBeFocused();

  await page.keyboard.press("Enter");
  await expect(confirm).toHaveCount(0);
  const stored = await page.request.get(`/api/v1/workflows/${workflow.id}`, { headers });
  expect(stored.status()).toBe(200);
});
