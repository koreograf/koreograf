"use strict";

const { expect, test } = require("@playwright/test");
const AxeBuilder = require("@axe-core/playwright").default;
const { password, username } = require("./env");
const { post } = require("./api");

async function noHorizontalScroll(page) {
  await expect.poll(
    () => page.evaluate(() => document.scrollingElement.scrollWidth <= window.innerWidth),
    { message: "the page scrolls sideways" },
  ).toBe(true);
}

async function expectNoOverflow(locator, message) {
  await expect.poll(
    () => locator.evaluate((element) => element.scrollWidth <= element.clientWidth + 1),
    { message },
  ).toBe(true);
}

async function expectInside(container, locator, message) {
  await expect.poll(async () => {
    const [outer, inner] = await Promise.all([container.boundingBox(), locator.boundingBox()]);
    if (!outer || !inner) return false;
    return inner.x >= outer.x - 1 && inner.x + inner.width <= outer.x + outer.width + 1;
  }, { message: `${message} stays inside its container` }).toBe(true);
}

async function expectInsideViewport(page, locator, message) {
  await expect.poll(async () => {
    const [box, width] = await Promise.all([
      locator.boundingBox(),
      page.evaluate(() => window.innerWidth),
    ]);
    return box !== null && box.x >= -1 && box.x + box.width <= width + 1;
  }, { message: `${message} stays inside the viewport` }).toBe(true);
}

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

async function teamHeaders(page) {
  const profile = await page.evaluate(async () => (await fetch("/api/v1/me")).json());
  return { "X-Team-Id": profile.teams[0].id };
}

async function createGroups(page, names) {
  const headers = await teamHeaders(page);
  for (const [index, name] of names.entries()) {
    const response = await post(page.request, "/api/v1/template-groups", {
      headers,
      data: { name, position: index },
    });
    expect(response.status()).toBe(201);
  }
}

function escapeRegex(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function section(page, name) {
  return page.locator(".template-group").filter({
    has: page.getByRole("button", { name: new RegExp(`^${escapeRegex(name)}`) }),
  });
}

test("groups templates into collapsible sections with a group filter", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  const patchday = `Patchday ${suffix}`;
  const kubernetes = `Kubernetes ${suffix}`;
  const templateName = `Grouped shell ${suffix}`;

  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name: templateName,
      tool: "shell",
      entrypoint: "",
      spec: { script: "true" },
      no_environment: true,
    },
  });
  expect(created.status()).toBe(201);

  await page.goto("/#/templates");
  await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();
  await noHorizontalScroll(page);

  await page.getByRole("button", { name: "Groups", exact: true }).click();
  const groupDialog = page.locator("#template-groups-dialog");
  await expect(groupDialog).toBeVisible();
  for (const name of [patchday, kubernetes]) {
    await groupDialog.locator('input[name="new_group_name"]').fill(name);
    await groupDialog.getByRole("button", { name: "Add group", exact: true }).click();
  }
  await groupDialog.getByRole("button", { name: "Save groups", exact: true }).click();
  await expect(groupDialog).toHaveCount(0);

  const patchdaySection = section(page, patchday);
  const kubernetesSection = section(page, kubernetes);
  await expect(patchdaySection).toBeVisible();
  await expect(kubernetesSection).toBeVisible();

  await page.getByRole("link", { name: templateName, exact: true }).click();
  const templateDialog = page.getByRole("dialog");
  await expect(templateDialog.getByRole("heading", { name: "Edit template" })).toBeVisible();
  await templateDialog.locator('select[name="group_id"]').selectOption({ label: patchday });
  await templateDialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(templateDialog).toHaveCount(0);

  await expect(patchdaySection.getByRole("link", { name: templateName, exact: true })).toBeVisible();
  await expect(kubernetesSection.getByRole("link", { name: templateName, exact: true })).toHaveCount(0);
  await expect(page.getByRole("link", { name: templateName, exact: true })).toHaveCount(1);
  const ungrouped = page.locator(".template-group").filter({
    has: page.getByRole("button", { name: /^Ungrouped/ }),
  });
  await expect(ungrouped.getByRole("link", { name: templateName, exact: true })).toHaveCount(0);
  await noHorizontalScroll(page);

  await page.getByRole("link", { name: templateName, exact: true }).click();
  await expect(templateDialog.getByRole("heading", { name: "Edit template" })).toBeVisible();
  await templateDialog.locator('select[name="group_id"]').selectOption({ label: kubernetes });
  await templateDialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(templateDialog).toHaveCount(0);

  await expect(kubernetesSection.getByRole("link", { name: templateName, exact: true })).toBeVisible();
  await expect(patchdaySection.getByRole("link", { name: templateName, exact: true })).toHaveCount(0);

  await page.getByRole("link", { name: templateName, exact: true }).click();
  await expect(templateDialog.getByRole("heading", { name: "Edit template" })).toBeVisible();
  await templateDialog.locator('select[name="group_id"]').selectOption({ label: patchday });
  await templateDialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(templateDialog).toHaveCount(0);

  await expect(patchdaySection.getByRole("link", { name: templateName, exact: true })).toBeVisible();
  await expect(kubernetesSection.getByRole("link", { name: templateName, exact: true })).toHaveCount(0);

  const toggle = patchdaySection.getByRole("button", { name: new RegExp(`^${escapeRegex(patchday)}`) });
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(patchdaySection.getByRole("link", { name: templateName, exact: true })).toBeHidden();

  await page.reload();
  await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();
  const reloadedPatchday = section(page, patchday);
  const reloadedToggle = reloadedPatchday.getByRole("button", { name: new RegExp(`^${escapeRegex(patchday)}`) });
  await expect(reloadedToggle).toHaveAttribute("aria-expanded", "false");
  await expect(reloadedPatchday.getByRole("link", { name: templateName, exact: true })).toBeHidden();
  await expect(section(page, kubernetes).getByRole("link", { name: templateName, exact: true })).toHaveCount(0);
  await noHorizontalScroll(page);

  await page.locator("#template-group-filter").selectOption({ label: patchday });
  await expect(reloadedToggle).toHaveAttribute("aria-expanded", "true");
  await expect(section(page, patchday)).toBeVisible();
  await expect(section(page, patchday).getByRole("link", { name: templateName, exact: true })).toBeVisible();
  await expect(section(page, kubernetes)).toHaveCount(0);
  await expect(page.getByRole("link", { name: templateName, exact: true })).toHaveCount(1);

  await page.locator("#template-group-filter").selectOption({ label: "All groups" });
  await expect(reloadedToggle).toHaveAttribute("aria-expanded", "false");
  await expect(reloadedPatchday.getByRole("link", { name: templateName, exact: true })).toBeHidden();

  await page.locator("#template-search").fill(templateName);
  await expect(page.locator(".template-group")).toHaveCount(1);
  await expect(section(page, patchday)).toBeVisible();
  await page.locator("#template-search").fill("");

  await page.locator("#template-group-filter").selectOption({ label: "Ungrouped" });
  await expect(page.getByRole("link", { name: templateName, exact: true })).toHaveCount(0);
  await noHorizontalScroll(page);
});

test("a blank group name shows an error and keeps the group and its template", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  const groupName = `Blank guard ${suffix}`;
  const templateName = `Blank guard shell ${suffix}`;

  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const groupResponse = await post(page.request, "/api/v1/template-groups", {
    headers,
    data: { name: groupName },
  });
  expect(groupResponse.status()).toBe(201);
  const group = await groupResponse.json();
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name: templateName,
      tool: "shell",
      entrypoint: "",
      spec: { script: "true" },
      no_environment: true,
      group_id: group.id,
    },
  });
  expect(created.status()).toBe(201);
  const template = await created.json();

  await page.goto("/#/templates");
  await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();
  await page.getByRole("button", { name: "Groups", exact: true }).click();
  const groupDialog = page.locator("#template-groups-dialog");
  await expect(groupDialog).toBeVisible();

  const row = groupDialog.locator(".group-row").filter({
    has: page.getByRole("button", { name: `Delete group ${groupName}`, exact: true }),
  });
  await row.getByRole("button", { name: `Delete group ${groupName}`, exact: true }).click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm).toContainText("1 template moves to Ungrouped");
  await confirm.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(confirm).toHaveCount(0);

  const nameInput = row.locator('input[name="group_name"]');
  await nameInput.fill("   ");
  await groupDialog.getByRole("button", { name: "Save groups", exact: true }).click();
  await expect(groupDialog).toBeVisible();
  await expect(nameInput).toHaveAttribute("aria-invalid", "true");
  await expect(row.locator(".field-error")).toHaveText("Name is missing or too long.");

  const groups = await (await page.request.get("/api/v1/template-groups", { headers })).json();
  expect(groups.some((item) => item.id === group.id)).toBe(true);
  const templates = await (await page.request.get("/api/v1/templates", { headers })).json();
  expect(templates.find((item) => item.id === template.id).group_id).toBe(group.id);
});

test("moving a group with the keyboard keeps focus in its row and announces the position", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  const names = [`Alpha ${suffix}`, `Beta ${suffix}`, `Gamma ${suffix}`];

  await signInEnglish(page);
  await createGroups(page, names);
  await page.goto("/#/templates");
  await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();
  await page.getByRole("button", { name: "Groups", exact: true }).click();
  const groupDialog = page.locator("#template-groups-dialog");
  await expect(groupDialog).toBeVisible();

  const movedRow = groupDialog.locator(".group-row").filter({
    has: page.getByRole("button", { name: `Delete group ${names[1]}`, exact: true }),
  });
  const up = movedRow.getByRole("button", { name: "Move group up", exact: true });
  await up.focus();
  await page.keyboard.press("Enter");

  await expect.poll(
    () => page.evaluate(() => {
      const active = document.activeElement;
      const row = active && active.closest ? active.closest("[data-group-row]") : null;
      const input = row ? row.querySelector('input[name="group_name"]') : null;
      return input ? input.value : null;
    }),
    { message: "focus stays inside the moved group row" },
  ).toBe(names[1]);
  await expect(groupDialog.locator("#template-group-status")).toHaveText(`Group ${names[1]} is now at position 1.`);
  await expect(groupDialog.locator(".group-row").first().locator('input[name="group_name"]')).toHaveValue(names[1]);
});

test("every group name input has a unique accessible name", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  const name = `Labelled ${suffix}`;

  await signInEnglish(page);
  await createGroups(page, [name]);
  await page.goto("/#/templates");
  await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();
  await page.getByRole("button", { name: "Groups", exact: true }).click();
  const groupDialog = page.locator("#template-groups-dialog");
  await expect(groupDialog).toBeVisible();

  const labels = await groupDialog.locator('input[name="group_name"]').evaluateAll(
    (inputs) => inputs.map((input) => input.getAttribute("aria-label")),
  );
  expect(new Set(labels).size).toBe(labels.length);
  const namedRow = groupDialog.locator(".group-row").filter({
    has: page.getByRole("button", { name: `Delete group ${name}`, exact: true }),
  });
  await expect(namedRow.locator('input[name="group_name"]')).toHaveAttribute("aria-label", /^Group \d+ name$/);

  const result = await new AxeBuilder({ page }).include("#template-groups-dialog").withRules(["label"]).analyze();
  expect(result.violations).toEqual([]);
});

test("duplicate group names are flagged before the dialog submits", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  const name = `Duplicate ${suffix}`;

  await signInEnglish(page);
  await createGroups(page, [name]);
  await page.goto("/#/templates");
  await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();
  await page.getByRole("button", { name: "Groups", exact: true }).click();
  const groupDialog = page.locator("#template-groups-dialog");
  await expect(groupDialog).toBeVisible();

  await groupDialog.locator('input[name="new_group_name"]').fill(name);
  await groupDialog.getByRole("button", { name: "Add group", exact: true }).click();
  const duplicateRow = groupDialog.locator(".group-row").last();
  await expect(duplicateRow.locator('input[name="group_name"]')).toHaveValue(name);

  let puts = 0;
  page.on("request", (request) => {
    if (request.method() === "PUT" && request.url().includes("/api/v1/template-groups")) puts += 1;
  });
  await groupDialog.getByRole("button", { name: "Save groups", exact: true }).click();
  await expect(groupDialog).toBeVisible();
  await expect(duplicateRow.locator('input[name="group_name"]')).toHaveAttribute("aria-invalid", "true");
  await expect(duplicateRow.locator(".field-error")).toHaveText("That name is already used in this team.");
  expect(puts).toBe(0);
});

test("keeps a long unspaced group name inside the phone header and form", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  const longGroup = `${suffix}-${"G".repeat(120)}`.slice(0, 120);
  const templateName = `Long group shell ${suffix}`;

  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const groupResponse = await post(page.request, "/api/v1/template-groups", {
    headers,
    data: { name: longGroup },
  });
  expect(groupResponse.status()).toBe(201);
  const group = await groupResponse.json();
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name: templateName,
      tool: "shell",
      entrypoint: "",
      spec: { script: "true" },
      no_environment: true,
      group_id: group.id,
    },
  });
  expect(created.status()).toBe(201);

  await page.goto("/#/templates");
  await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();

  const longSection = section(page, longGroup);
  const toggle = longSection.getByRole("button", {
    name: new RegExp(`^${escapeRegex(longGroup)}`),
  });
  await expect(toggle).toBeVisible();
  await expectNoOverflow(toggle, "the group header overflows");
  await expectInsideViewport(page, toggle, "the group header");
  expect(await toggle.evaluate((element) => getComputedStyle(element).textAlign)).toBe("left");
  const count = toggle.locator(".template-group-count");
  await expect(count).toBeVisible();
  await expectInside(toggle, count, "the group count");
  await expectInsideViewport(page, count, "the group count");
  await noHorizontalScroll(page);

  await page.getByRole("link", { name: templateName, exact: true }).click();
  const templateDialog = page.getByRole("dialog");
  await expect(templateDialog.getByRole("heading", { name: "Edit template" })).toBeVisible();
  const dialogBody = templateDialog.locator(".dialog-body");
  const groupSelect = templateDialog.locator('select[name="group_id"]');
  await expect(groupSelect).toHaveValue(group.id);
  await expectNoOverflow(dialogBody, "the template form scrolls sideways");
  await expectInside(dialogBody, groupSelect, "the group select");
  await expectInsideViewport(page, groupSelect, "the group select");
  await expectInsideViewport(page, templateDialog.locator('input[name="name"]'), "the name field");
  for (const tab of await templateDialog.locator(".dialog-tab").all()) {
    await expectInsideViewport(page, tab, "a template form tab");
  }
  await noHorizontalScroll(page);
});
