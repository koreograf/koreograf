"use strict";

const { expect, test } = require("@playwright/test");
const { password, username } = require("./env");
const { post } = require("./api");

async function signInEnglish(page) {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Sprache" })).toBeVisible();
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Operations" })).toBeVisible();
}

async function profile(page) {
  return page.evaluate(async () => (await fetch("/api/v1/me")).json());
}

async function createMember(page, teamId, prefix, role) {
  const suffix = `${test.info().project.name}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`.replace(/\s+/g, "-");
  const slug = prefix.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
  const member = `${slug}-${suffix}`;
  const displayName = `${prefix} ${suffix}`;
  const created = await post(page.request, "/api/v1/users", {
    data: {
      username: member,
      display_name: displayName,
      password: "team-member-pass",
      is_admin: false,
    },
  });
  expect(created.status()).toBe(201);
  const headers = { "X-Team-Id": teamId };
  const added = await post(page.request, `/api/v1/teams/${teamId}/members`, {
    headers,
    data: { username: member, role },
  });
  expect(added.status()).toBe(201);
  return { member, displayName, headers };
}

async function members(page, teamId, headers) {
  const response = await page.request.get(`/api/v1/teams/${teamId}/members`, { headers });
  expect(response.status()).toBe(200);
  return response.json();
}

test("removing a member asks first and Escape keeps the member", async ({ page }) => {
  await signInEnglish(page);
  const me = await profile(page);
  const teamId = me.teams[0].id;
  const { member, displayName, headers } = await createMember(page, teamId, "Remove member", "viewer");

  await page.goto("/#/team");
  const row = page.getByRole("row").filter({ hasText: member });
  await expect(row).toBeVisible();

  await row.getByRole("button", { name: "Remove", exact: true }).click();
  const dialog = page.locator("#confirm-dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText(displayName);

  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(row).toBeVisible();
  expect((await members(page, teamId, headers)).some((item) => item.username === member)).toBe(true);

  await row.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(row).toHaveCount(0);
  expect((await members(page, teamId, headers)).some((item) => item.username === member)).toBe(false);
});

test("changing a member role announces the result", async ({ page }) => {
  await signInEnglish(page);
  const me = await profile(page);
  const teamId = me.teams[0].id;
  const { member, displayName, headers } = await createMember(page, teamId, "Role member", "viewer");

  await page.goto("/#/team");
  const select = page.locator(`select[data-member-role="${member}"]`);
  await expect(select).toHaveValue("viewer");
  await select.selectOption("operator");

  const status = page.locator('#team-member-status[role="status"]');
  await expect(status).toHaveText(`Role of ${displayName} is now Operator.`);
  const stored = await members(page, teamId, headers);
  expect(stored.find((item) => item.username === member).role).toBe("operator");
});

test("an administrator is not offered the removal of their own membership", async ({ page }) => {
  await signInEnglish(page);
  const me = await profile(page);
  await page.goto("/#/team");
  const row = page.getByRole("row").filter({ has: page.getByText(me.username, { exact: true }) });
  await expect(row).toBeVisible();
  await expect(row.locator("[data-member-role]")).toBeVisible();
  await expect(row.getByRole("button", { name: "Remove", exact: true })).toHaveCount(0);
});
