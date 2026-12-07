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

async function teamHeaders(page) {
  return { "X-Team-Id": await teamId(page) };
}

async function expectFormRules(page, label, selector = ".overlay") {
  const result = await new AxeBuilder({ page })
    .include(selector)
    .withRules(["select-name", "label", "target-size"])
    .analyze();
  expect(result.violations, `${label}\n${JSON.stringify(result.violations, null, 2)}`).toEqual([]);
}

async function expectInvalidFields(page, scope, label) {
  const invalid = page.locator(`${scope} .field [aria-invalid="true"]`);
  const count = await invalid.count();
  expect(count, `${label} has no invalid field`).toBeGreaterThan(0);
  for (let index = 0; index < count; index += 1) {
    const control = invalid.nth(index);
    const described = await control.getAttribute("aria-describedby");
    expect(described, `${label} field ${index} has no description`).toBeTruthy();
    const text = (await page.locator(`#${described.split(/\s+/)[0]}`).textContent()) || "";
    expect(text.trim(), `${label} field ${index} has an empty description`).not.toEqual("");
    expect(text, `${label} field ${index} keeps the generic message`).not.toMatch(/valid value|gültigen Wert/i);
  }
}

async function closeOverlay(page) {
  const overlay = page.locator(".overlay").first();
  if (!(await overlay.count())) return;
  await overlay.locator(".dialog-close").click();
  const discard = page.locator("#confirm-dialog");
  if (await discard.count()) {
    await discard.getByRole("button", { name: "Discard", exact: true }).click();
  }
  await expect(page.locator(".overlay")).toHaveCount(0);
}

function relativeLuminance(colour) {
  const match = /rgba?\(([^)]+)\)/.exec(colour);
  if (!match) throw new Error(`unexpected colour ${colour}`);
  const channels = match[1]
    .split(",")
    .slice(0, 3)
    .map((part) => Number(part.trim()) / 255)
    .map((channel) => (channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4));
  return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
}

function contrastRatio(first, second) {
  const a = relativeLuminance(first);
  const b = relativeLuminance(second);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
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

test("template field borders meet the non-text contrast rule in both themes", async ({ page }) => {
  await signIn(page);
  await page.goto("/#/templates?new=1");
  for (const theme of ["light", "dark"]) {
    await page.evaluate((mode) => localStorage.setItem("koreograf.theme", mode), theme);
    await page.reload();
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("heading", { name: "New template" })).toBeVisible();
    const fields = await dialog.evaluate((root) => {
      function backgroundOf(element) {
        let node = element.parentElement;
        while (node) {
          const colour = getComputedStyle(node).backgroundColor;
          if (colour && colour !== "rgba(0, 0, 0, 0)" && colour !== "transparent") return colour;
          node = node.parentElement;
        }
        return getComputedStyle(document.body).backgroundColor;
      }
      return [...root.querySelectorAll('input:not([type="checkbox"]):not([type="radio"]), select, textarea')]
        .filter((element) => element.offsetParent !== null)
        .map((element) => ({
          name: element.name,
          border: getComputedStyle(element).borderTopColor,
          background: backgroundOf(element),
        }));
    });
    expect(fields.length).toBeGreaterThan(0);
    expect(fields.map((field) => field.name)).toContain("name");
    for (const field of fields) {
      expect(contrastRatio(field.border, field.background), `${theme} ${field.name}`).toBeGreaterThanOrEqual(3);
    }
  }
});

test("the inventory, credential, schedule, webhook and user overlays name and size their controls", async ({ page }) => {
  test.setTimeout(180000);
  await signIn(page);
  const headers = await teamHeaders(page);

  await page.goto("/#/inventories?new=1");
  const inventory = page.locator("#inventory-dialog");
  await expect(inventory.getByRole("heading", { name: "New inventory" })).toBeVisible();
  await inventory.getByRole("button", { name: "+ NetBox" }).click();
  const filters = inventory.locator('[data-kind="netbox"]');
  await expect(filters.locator("[data-filter-key]")).toBeVisible();
  await expectFormRules(page, "inventory source");
  const names = await filters.locator("[data-filter-row] [aria-label]").evaluateAll((nodes) =>
    nodes.map((node) => node.getAttribute("aria-label")),
  );
  expect(names.length).toBeGreaterThan(0);
  expect(new Set(names).size, "the filter controls share an accessible name").toBe(names.length);
  await closeOverlay(page);

  const credential = await post(page.request, "/api/v1/credentials", {
    headers,
    data: {
      name: `A11y vault ${Date.now().toString(36)}`,
      kind: "vault",
      secret: { password: "a11y-vault-pass", vault_id: "a11y" },
    },
  });
  expect(credential.status()).toBe(201);
  const vault = await credential.json();
  await page.goto(`/#/credentials?edit=${vault.id}`);
  await expect(page.locator("#credential-dialog")).toBeVisible();
  await expectFormRules(page, "credential");
  await closeOverlay(page);

  await page.goto("/#/schedules?new=1");
  const schedule = page.locator("#schedule-form");
  await expect(schedule.getByRole("heading", { name: "New schedule" })).toBeVisible();
  await schedule.locator('select[name="frequency"]').selectOption("weekly");
  await expect(schedule.locator('input[name="weekday"]').first()).toBeVisible();
  await expectFormRules(page, "schedule");
  await closeOverlay(page);

  await page.goto("/#/hooks?new=1");
  await expect(page.locator("#hook-dialog")).toBeVisible();
  await expectFormRules(page, "webhook");
  await expectFormRules(page, "hooks search", "#hook-search");
  await closeOverlay(page);

  const suffix = Date.now().toString(36);
  const member = await post(page.request, "/api/v1/users", {
    data: {
      username: `a11y-user-${suffix}`,
      display_name: `A11y User ${suffix}`,
      password: "a11y-user-pass",
      is_admin: false,
    },
  });
  expect(member.status()).toBe(201);
  const user = await member.json();
  const added = await post(page.request, `/api/v1/teams/${headers["X-Team-Id"]}/members`, {
    headers,
    data: { username: user.username, role: "viewer" },
  });
  expect(added.status()).toBe(201);

  await page.goto(`/#/users?edit=${user.id}`);
  await expect(page.locator("#user-dialog")).toBeVisible();
  await expectFormRules(page, "user account");
  await closeOverlay(page);
  await page.goto(`/#/users?edit=${user.id}&tab=memberships`);
  await expect(page.locator("#user-dialog [data-role]")).toBeVisible();
  await expectFormRules(page, "user memberships");
  await closeOverlay(page);
});

test("a new account token is announced and moves focus to Copy", async ({ page }) => {
  await signIn(page);
  await page.goto("/#/account");
  const form = page.locator("#token-form");
  await form.locator('input[name="name"]').fill(`Focus token ${Date.now().toString(36)}`);
  await form.getByRole("button", { name: "Create token", exact: true }).click();

  const banner = page.locator('.banner[role="status"]');
  await expect(banner).toBeVisible();
  await expect(banner.locator("code")).not.toHaveText("");
  await expect(banner.locator("[data-copy]")).toBeFocused();
});

test("every invalid form field names its rule and links its message", async ({ page }) => {
  test.setTimeout(120000);
  await signIn(page);
  const suffix = Date.now().toString(36);
  const created = await post(page.request, "/api/v1/users", {
    data: {
      username: `rule-user-${suffix}`,
      display_name: `Rule User ${suffix}`,
      password: "rule-user-pass",
      is_admin: false,
    },
  });
  expect(created.status()).toBe(201);
  const user = await created.json();

  await page.goto(`/#/users?edit=${user.id}`);
  const userDialog = page.locator("#user-dialog");
  await userDialog.locator('input[name="password"]').fill("12345");
  await userDialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(userDialog.locator('input[name="password"]')).toHaveAttribute("aria-invalid", "true");
  await expect(userDialog.locator('input[name="password"]')).toBeFocused();
  await expectInvalidFields(page, "#user-dialog", "user password");
  await closeOverlay(page);

  await page.goto("/#/account");
  const account = page.locator("#account-form");
  await account.locator('input[name="email"]').fill("x@");
  await account.getByRole("button", { name: "Save", exact: true }).click();
  await expect(account.locator('input[name="email"]')).toHaveAttribute("aria-invalid", "true");
  await expect(account.locator('input[name="email"]')).toBeFocused();
  await expectInvalidFields(page, "#account-form", "account email");

  await page.goto("/#/settings?tab=jobs");
  const timeout = page.locator('[name="job_timeout_secs"]');
  await timeout.fill("99999999999");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(timeout).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator("#settings-panel-jobs .field-error")).toHaveText("The value must be at most 86400.");
  await expect(page.locator("#settings-error")).toHaveAttribute("role", "alert");
  await expectInvalidFields(page, "#settings-panel-jobs", "settings timeout");
  await page.reload();

  await page.goto("/#/team?new=member");
  const memberDialog = page.locator("#member-dialog");
  await memberDialog.locator('input[name="username"]').fill(`missing-${suffix}`);
  await memberDialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(memberDialog.locator('.banner.bad[role="alert"]')).toBeVisible();
  await expectInvalidFields(page, "#member-dialog", "team member");
  await closeOverlay(page);

  await page.goto("/#/account");
  await page.locator("#account-form").getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator('.banner.good[role="status"]')).toContainText("Saved.");
});

test("a failed template save focuses the first invalid field", async ({ page }) => {
  await signIn(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name: `A11y template ${Date.now().toString(36)}`,
      tool: "shell",
      spec: { script: "#!/bin/sh\ntrue\n" },
    },
  });
  expect(created.status()).toBe(201);
  const template = await created.json();

  await page.goto(`/#/templates?edit=${template.id}&tab=variables`);
  const dialog = page.locator("#template-dialog");
  const variables = dialog.locator('textarea[name="extra_vars"]');
  await expect(variables).toBeVisible();
  await variables.fill("{");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog.getByRole("tab", { name: /Variables/ })).toHaveAttribute("aria-selected", "true");
  await expect(variables).toBeFocused();
});

test("the backup page and a service-account dialog fit a 320 px viewport", async ({ page }) => {
  test.setTimeout(90000);
  await signIn(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/service-accounts", {
    headers,
    data: {
      username: `viewport-bot-${Date.now().toString(36)}`,
      display_name: "Viewport bot",
      teams: [{ team_id: headers["X-Team-Id"], role: "operator" }],
    },
  });
  expect(created.status()).toBe(201);
  const account = await created.json();

  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto("/#/backup");
  await expect(page.getByRole("heading", { level: 1, name: "Backup" })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth), "backup overflows").toBeLessThanOrEqual(320);

  await page.goto(`/#/service-accounts?edit=${account.id}&tab=tokens`);
  await expect(page.getByRole("dialog").getByRole("heading", { name: "Viewport bot" })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth), "service account overflows").toBeLessThanOrEqual(320);
});
