"use strict";

const { expect, test } = require("@playwright/test");
const { execFileSync } = require("node:child_process");
const { mkdirSync, mkdtempSync, rmSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
const { password, username } = require("./env");
const { post, storeAssistantKey } = require("./api");

const catalog = {
  de: {
    language: "Sprache",
    signIn: "Anmelden",
    overview: "Übersicht",
    routeError: "Diese Seite konnte nicht geladen werden.",
    missingPage: "Diese Seite gibt es nicht.",
  },
  en: {
    language: "Language",
    signIn: "Sign in",
    overview: "Overview",
    routeError: "This page could not be loaded.",
    missingPage: "This page does not exist.",
  },
};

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

async function createPartialAnsibleTemplate(page, name, promptFields = ["limit"]) {
  const headers = await teamHeaders(page);
  const inventory = await post(page.request, "/api/v1/inventories", {
    headers,
    data: { name: `Partial hosts ${Date.now().toString(36)}`, body: "[web]\nweb-1\n" },
  });
  expect(inventory.status()).toBe(201);
  const row = await inventory.json();
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name,
      tool: "ansible",
      entrypoint: "site.yml",
      inventory_id: row.id,
      no_environment: true,
      prompt_fields: promptFields,
      prompt_on_launch: false,
      spec: { job_type: "run", tags: "ping", limit: "web" },
    },
  });
  expect(created.status()).toBe(201);
  return created.json();
}

async function signInInEnglish(page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
}

async function focusCanvas(page) {
  await page.locator("#canvas").focus();
  await expect(page.locator("#canvas")).toBeFocused();
}

async function addNodeWithKeyboard(page, name) {
  await focusCanvas(page);
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menuitem", { name: "Add node", exact: true })).toBeFocused();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Add node" })).toBeVisible();
  await expect(dialog.locator("#node-name")).toBeFocused();
  await page.keyboard.type(name);
  await page.keyboard.press("Enter");
  await expect(dialog).toHaveCount(0);
}

async function pressUntilFocused(page, key, predicate, attempts = 40) {
  for (let index = 0; index < attempts; index += 1) {
    if (await page.evaluate(predicate)) return;
    await page.keyboard.press(key);
  }
  throw new Error(`focus did not reach the expected control after ${attempts} ${key} presses`);
}

async function clickEdge(page, locator, offset = 5) {
  const point = await locator.evaluate((element) => {
    const middle = element.getPointAtLength(element.getTotalLength() / 2);
    const matrix = element.getScreenCTM();
    return {
      x: middle.x * matrix.a + middle.y * matrix.c + matrix.e,
      y: middle.x * matrix.b + middle.y * matrix.d + matrix.f,
    };
  });
  await page.mouse.click(point.x + offset, point.y + offset);
}

async function focusRing(locator) {
  return locator.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      focusVisible: element.matches(":focus-visible"),
      outlineStyle: style.outlineStyle,
      outlineWidth: style.outlineWidth,
    };
  });
}

async function expectSilentHeading(page, name) {
  const heading = page.getByRole("heading", { level: 1, name, exact: true });
  await expect(heading).toBeFocused();
  await expect(heading).toHaveAttribute("data-focus-silent", "");
  const ring = await focusRing(heading);
  expect(ring.focusVisible, `the ${name} heading is focus-visible`).toBe(false);
  expect(ring.outlineStyle, `the ${name} heading draws an outline`).toBe("none");
}

async function expectVisibleRing(locator, name) {
  await expect(locator).toBeFocused();
  const ring = await focusRing(locator);
  expect(ring.focusVisible, `${name} is not focus-visible`).toBe(true);
  expect(ring.outlineStyle, `${name} has no outline`).toBe("solid");
  expect(ring.outlineWidth, `${name} ring is too thin`).toBe("2px");
}

test("a signed-out deep link returns after sign-in", async ({ page }) => {
  await page.goto("/#/settings");
  await expect(page.getByRole("button", { name: "Sprache" })).toBeVisible();
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page).toHaveURL(/#\/settings$/);
  await expect(page.getByRole("heading", { level: 1, name: "Settings" })).toBeVisible();
});

test("an invalid field in a hidden settings tab reveals and marks the tab", async ({ page }) => {
  await signInEnglish(page);
  await page.goto("/#/settings?tab=jobs");
  await page.locator('[name="job_timeout_secs"]').fill("10");
  await page.getByRole("tab", { name: "Directory", exact: true }).click();
  await expect(page.locator("#settings-panel-directory")).toBeVisible();
  const puts = [];
  page.on("request", (request) => {
    if (request.method() === "PUT" && new URL(request.url()).pathname === "/api/v1/settings") puts.push(request.url());
  });
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator("#settings-tab-jobs")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator("#settings-tab-jobs")).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator("#settings-tab-jobs")).toHaveClass(/has-error/);
  await expect(page.locator("#settings-panel-jobs")).toBeVisible();
  await expect(page.locator('[name="job_timeout_secs"]')).toBeFocused();
  await expect(page.locator("#settings-panel-jobs .field-error")).toHaveText("The value must be at least 30.");
  await expect(page.locator("#settings-error")).toBeVisible();
  expect(puts).toEqual([]);
});

test("leaving settings with unsaved changes asks for confirmation", async ({ page }) => {
  await signInEnglish(page);
  await page.goto("/#/settings");
  const address = page.locator('[name="ldap_url"]');
  await address.fill("ldap://changed.example.com");

  await page.getByRole("navigation").getByRole("link", { name: "Jobs", exact: true }).click();
  const discard = page.getByRole("dialog").filter({ has: page.getByRole("heading", { name: "Discard unsaved changes?" }) });
  await expect(discard).toBeVisible();
  await discard.getByRole("button", { name: "Keep editing", exact: true }).click();
  await expect(discard).toHaveCount(0);
  expect(new URL(page.url()).hash).toBe("#/settings");
  await expect(address).toHaveValue("ldap://changed.example.com");

  await page.getByRole("navigation").getByRole("link", { name: "Jobs", exact: true }).click();
  await expect(discard).toBeVisible();
  await discard.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Jobs" })).toBeVisible();
});

test("enter in a database migration field does not save the settings", async ({ page }) => {
  await signInEnglish(page);
  await page.goto("/#/settings?tab=database");
  const host = page.locator('[name="db_host"]');
  await expect(host).toBeVisible();
  const puts = [];
  page.on("request", (request) => {
    if (request.method() === "PUT" && new URL(request.url()).pathname === "/api/v1/settings") puts.push(request.url());
  });
  await host.fill("db.example.com");
  await host.press("Enter");
  await page.waitForTimeout(500);
  expect(puts).toEqual([]);
  await expect(page.locator("#settings-form .banner.good")).toHaveCount(0);

  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator("#settings-form .banner.good")).toContainText("Settings saved");
  expect(puts.length).toBe(1);
});

test("an unknown hash route names the page and links to the overview", async ({ page }) => {
  await signInEnglish(page);
  await page.goto("/#/does-not-exist");
  await expect(page).toHaveTitle(/Page not found/);
  await expect(page.getByRole("heading", { level: 1, name: "Page not found" })).toBeVisible();
  await page.getByRole("link", { name: "Back to overview", exact: true }).click();
  await expect(page).toHaveURL(/#\/$/);
  await expect(page.getByRole("heading", { level: 1, name: "Operations" })).toBeVisible();
});

test("a rate-limited sign-in shows when to try again", async ({ page }) => {
  test.setTimeout(60000);
  const user = `locked-${Date.now().toString(36)}`;
  for (let attempt = 0; attempt < 5; attempt += 1) {
    const reply = await post(page.request, "/api/v1/login", {
      data: { username: user, password: "wrong-password" },
    });
    expect(reply.status()).toBe(401);
  }
  const limited = await post(page.request, "/api/v1/login", {
    data: { username: user, password: "wrong-password" },
  });
  expect(limited.status()).toBe(429);
  expect((await limited.json()).error).toBe("too_many_sign_in_attempts");
  expect(limited.headers()["retry-after"]).toMatch(/^\d+$/);

  await page.goto("/");
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill("wrong-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("Too many sign-in attempts.");
  await expect(alert).toContainText(/\d+ seconds/);
});

test("a failed sign-in announces the error and marks the password invalid", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Sprache" }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await page.getByLabel("Username").fill(username);
  const field = page.locator("#login-form [name=password]");
  await field.fill("not-the-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  const alert = page.getByRole("alert");
  await expect(alert).toContainText(/invalid/i);
  await expect(alert).toHaveAttribute("id", "login-error");
  await expect(field).toHaveAttribute("aria-invalid", "true");
  await expect(field).toHaveAttribute("aria-describedby", "login-error");
  await expect(field).toBeFocused();
  await field.fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
  await expect(page.locator('[aria-invalid="true"]')).toHaveCount(0);
});

test("an administrator navigates every route, launches the demo shell job and switches language", async ({ page }) => {
  test.setTimeout(120000);
  await page.goto("/");
  await expect(page.getByRole("button", { name: catalog.de.signIn })).toBeVisible();

  await page.getByRole("button", { name: catalog.de.language }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await expect(page.getByRole("button", { name: catalog.en.signIn })).toBeVisible();

  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: catalog.en.signIn }).click();
  const nav = page.getByRole("navigation");
  await expect(nav.getByRole("link", { name: catalog.en.overview, exact: true })).toBeVisible();

  await page.getByRole("button", { name: catalog.en.language }).click();
  await page.getByRole("option", { name: /Deutsch/ }).click();
  await expect(nav.getByRole("link", { name: catalog.de.overview, exact: true })).toBeVisible();
  await page.getByRole("button", { name: catalog.de.language }).click();
  await page.getByRole("option", { name: /English/ }).click();
  await expect(nav.getByRole("link", { name: catalog.en.overview, exact: true })).toBeVisible();

  const links = nav.getByRole("link");
  const labels = await links.allTextContents();
  expect(labels).toEqual(expect.arrayContaining([
    "Overview",
    "Jobs",
    "Schedules",
    "Templates",
    "Workflows",
    "Webhooks",
    "Projects",
    "Inventories",
    "Credentials",
    "Execution environments",
    "Team",
    "Organizations",
    "Settings",
    "Users",
    "Backup",
  ]));

  for (const label of labels) {
    await nav.getByRole("link", { name: label, exact: true }).click();
    const heading = label === "Overview" ? "Operations" : label;
    await expect(page.getByRole("heading", { level: 1, name: heading })).toBeVisible();
    await expect(page.getByRole("heading", { name: catalog.en.routeError })).toHaveCount(0);
    await expect(page.getByText(catalog.en.missingPage, { exact: true })).toHaveCount(0);
    expect(new URL(page.url()).hash).not.toBe("");
  }

  await nav.getByRole("link", { name: "Team", exact: true }).click();
  await page.evaluate(() => { window.location.hash = "#/team?new=1"; });
  const teamDialog = page.getByRole("dialog");
  await expect(teamDialog).toBeVisible();
  await expect(teamDialog.locator("select[name=organization_id]")).toBeVisible();
  await teamDialog.getByRole("button", { name: "Close" }).click();
  await expect(teamDialog).toHaveCount(0);

  await nav.getByRole("link", { name: "Templates", exact: true }).click();
  await page.getByRole("link", { name: "Healthcheck", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("heading", { name: "Edit template" })).toBeVisible();
  await expect(dialog.getByRole("textbox", { name: /^Name/ })).toHaveValue("Healthcheck");
  await expect(dialog.getByRole("textbox", { name: "Description" })).toHaveValue("A short shell check that runs without Ansible.");
  await dialog.getByRole("tab", { name: "Schedules", exact: true }).click();
  await expect(dialog.getByRole("button", { name: "+ Schedule", exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);

  await page.getByRole("row", { name: /Healthcheck/ }).getByRole("button", { name: "Launch", exact: true }).click();
  const launch = page.locator("#launch-prompt");
  await expect(launch).toBeVisible();
  await launch.getByRole("button", { name: "Launch", exact: true }).click();
  await expect(page).toHaveURL(/#\/jobs\/[0-9a-f-]+$/);
  await expect(page.getByText("healthcheck ok", { exact: true })).toBeVisible({ timeout: 30000 });
  await expect(page.getByText("alert=manual", { exact: true })).toBeVisible();
  await expect(page.getByText("Successful", { exact: true })).toBeVisible({ timeout: 30000 });

  await nav.getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  const source = page.locator('.wf-node[data-id="check"]');
  await source.scrollIntoViewIfNeeded();
  await expect(source).toBeVisible();
  await page.getByRole("button", { name: "Actions for Healthcheck", exact: true }).click();
  await page.getByRole("menuitem", { name: "Connect", exact: true }).click();
  const sourceBox = await source.boundingBox();
  const boardBox = await page.locator("#board").boundingBox();
  await page.mouse.move(sourceBox.x + sourceBox.width / 2, sourceBox.y + sourceBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(boardBox.x + boardBox.width - 80, boardBox.y + boardBox.height - 80, { steps: 5 });
  await page.mouse.up();
  await page.mouse.move(sourceBox.x + sourceBox.width / 2, sourceBox.y + sourceBox.height / 2);
  await expect(page.locator("#connect-preview")).toHaveCount(0);
  const dropped = page.getByRole("dialog");
  await expect(dropped.getByRole("heading", { name: "Add node" })).toBeVisible();
  await dropped.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await page.locator("#board").click({ button: "right", position: { x: boardBox.width - 80, y: boardBox.height - 80 } });
  await page.getByRole("menuitem", { name: "Add node", exact: true }).click();
  const addDialog = page.getByRole("dialog");
  await expect(addDialog.getByRole("heading", { name: "Add node" })).toBeVisible();
  await addDialog.locator("#node-name").fill("Extra check");
  await addDialog.locator("#node-template").selectOption({ label: "Healthcheck" });
  await addDialog.locator("#node-extra").fill('{"alert":"added"}');
  await addDialog.getByRole("button", { name: "Create", exact: true }).click();
  await expect(addDialog).toHaveCount(0);
  const added = page.locator(".wf-node", { hasText: "Extra check" });
  await expect(added).toBeVisible();
  await added.click();
  const inspector = page.locator("#inspector");
  await expect(inspector).toContainText("Extra check");
  await expect(inspector).toContainText("Healthcheck");
  await expect(inspector).toContainText("added");
  await expect(inspector.locator("#node-name")).toHaveCount(0);
  await expect(inspector.locator("#add-node")).toHaveCount(0);

  await page.getByRole("button", { name: "Actions for Healthcheck", exact: true }).click();
  await page.getByRole("menuitem", { name: "Connect", exact: true }).click();
  await added.click();
  const edgeType = page.getByRole("dialog");
  await expect(edgeType.getByRole("heading", { name: "Connect Healthcheck to Extra check" })).toBeVisible();
  await edgeType.getByRole("button", { name: "On success", exact: true }).click();
  await expect(page.locator("#edges path.success")).toHaveCount(2);

  await added.click();
  await page.getByRole("button", { name: "Actions for Extra check", exact: true }).click();
  await page.getByRole("menuitem", { name: "Edit", exact: true }).click();
  const editNode = page.getByRole("dialog");
  await expect(editNode.getByRole("heading", { name: "Edit node" })).toBeVisible();
  await editNode.locator("#node-name").fill("Extra check edited");
  await editNode.getByRole("button", { name: "Save", exact: true }).click();
  await expect(editNode).toHaveCount(0);
  await expect(page.locator(".wf-node", { hasText: "Extra check edited" })).toBeVisible();
  await expect(page.locator("#wf-status")).toHaveText("Unsaved changes");

  await nav.getByRole("link", { name: "Jobs", exact: true }).click();
  const discard = page.getByRole("dialog");
  await expect(discard.getByRole("heading", { name: "Discard unsaved changes?" })).toBeVisible();
  await discard.getByRole("button", { name: "Keep editing", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(new URL(page.url()).hash).toMatch(/^#\/workflows\/[^?]+$/);

  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator("#wf-status")).toHaveText("All changes saved");
  await expect(page.getByRole("button", { name: "Launch", exact: true })).toHaveClass(/primary/);

  await nav.getByRole("link", { name: "Jobs", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Jobs" })).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await nav.getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  const saved = page.locator(".wf-node", { hasText: "Extra check edited" });
  await expect(saved).toBeVisible();
  await saved.click();
  await page.getByRole("button", { name: "Actions for Extra check edited", exact: true }).click();
  await page.getByRole("menuitem", { name: "Edit", exact: true }).click();
  const unsavedEdit = page.getByRole("dialog");
  await expect(unsavedEdit.getByRole("heading", { name: "Edit node" })).toBeVisible();
  await unsavedEdit.locator("#node-name").fill("Unsaved check");
  await unsavedEdit.getByRole("button", { name: "Save", exact: true }).click();
  await expect(unsavedEdit).toHaveCount(0);
  await expect(page.locator("#wf-status")).toHaveText("Unsaved changes");

  await page.getByRole("button", { name: "Launch", exact: true }).click();
  const launchChoice = page.getByRole("dialog");
  await expect(launchChoice.getByRole("heading", { name: "Unsaved changes" })).toBeVisible();
  await expect(launchChoice.getByRole("button", { name: "Save and launch", exact: true })).toBeVisible();
  await expect(launchChoice.getByRole("button", { name: "Launch last saved version", exact: true })).toBeVisible();
  await launchChoice.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator("#wf-status")).toHaveText("Unsaved changes");
  expect(new URL(page.url()).hash).toMatch(/^#\/workflows\/[^?]+$/);
});

test("a route change focuses the heading without a ring and keeps keyboard rings", async ({ page }) => {
  await signInInEnglish(page);
  await expectSilentHeading(page, "Operations");

  await page.reload();
  await expectSilentHeading(page, "Operations");

  const nav = page.getByRole("navigation");
  await nav.getByRole("link", { name: "Templates", exact: true }).click();
  await expectSilentHeading(page, "Templates");
  await nav.getByRole("link", { name: "Overview", exact: true }).click();
  await expectSilentHeading(page, "Operations");

  await page.keyboard.press("Shift+Tab");
  await expectVisibleRing(page.getByRole("button", { name: "Sign out", exact: true }), "the sidebar button");
  const skip = page.getByRole("link", { name: "Skip to content", exact: true });
  await pressUntilFocused(page, "Shift+Tab", () => document.activeElement === document.querySelector(".skip-link"));
  await expectVisibleRing(skip, "the skip link");
  await page.keyboard.press("Tab");
  await expectVisibleRing(page.locator("#team-select"), "the team select");
  await page.keyboard.press("Tab");
  const sidebar = nav.getByRole("link", { name: "Overview", exact: true });
  await expectVisibleRing(sidebar, "the sidebar link");
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Shift+Tab");
  await expectVisibleRing(skip, "the skip link");

  await page.keyboard.press("Enter");
  await expectVisibleRing(page.locator("#main"), "the main landmark");
  await page.keyboard.press("Tab");
  await expectVisibleRing(page.getByRole("button", { name: "Launch template", exact: true }), "the header action");
  await page.keyboard.press("Tab");
  await expectVisibleRing(page.getByRole("tab", { name: "Overview", exact: true }), "the in-page tab");
});

test("an owner clears the dashboard cache and a viewer has no button", async ({ page }) => {
  await signInInEnglish(page);
  const team = await page.evaluate(async () => (await (await fetch("/api/v1/me")).json()).teams[0].id);
  await page.getByRole("tab", { name: "Dashboard", exact: true }).click();
  const clear = page.getByRole("button", { name: "Clear cache", exact: true });
  await expect(clear).toBeVisible();
  await clear.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toHaveClass(/overlay-card/);
  await expect(dialog.getByRole("heading", { name: "Clear cache", exact: true })).toBeVisible();
  await expect(dialog.getByText(/OpenTofu state is kept/)).toBeVisible();
  await dialog.getByRole("button", { name: "Clear cache", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText("Saved.", { exact: true })).toBeVisible();
  const card = page.locator("section").filter({ has: page.getByRole("heading", { name: "Dependency cache", exact: true }) });
  await expect(card.locator(".stat strong").nth(0)).toHaveText("0");
  await expect(card.locator(".stat strong").nth(1)).toHaveText("0");
  await expect(card.locator(".stat strong").nth(2)).toHaveText("0 B");

  const suffix = Date.now();
  const username = `cache-viewer-${suffix}`;
  const headers = { "X-Team-Id": team };
  const created = await post(page.request, "/api/v1/users", {
    headers,
    data: { username, display_name: "Cache Viewer", password: "cache-viewer-pass" },
  });
  expect(created.status()).toBe(201);
  const member = await post(page.request, `/api/v1/teams/${team}/members`, {
    headers,
    data: { username, role: "viewer" },
  });
  expect(member.status()).toBe(201);

  await page.getByRole("button", { name: "Sign out", exact: true }).click();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill("cache-viewer-pass");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
  await page.getByRole("tab", { name: "Dashboard", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Dependency cache", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Clear cache", exact: true })).toHaveCount(0);
});

test("a long template entry stays on one line at 1440 px and hides at 375 px", async ({ page }) => {
  await signInInEnglish(page);
  const teamId = await page.evaluate(async () => {
    const response = await fetch("/api/v1/me");
    const profile = await response.json();
    return profile.teams[0].id;
  });
  const entrypoint = "playbooks/production/webservers/health_check.yml";
  const created = await post(page.request, "/api/v1/templates", {
    headers: { "X-Team-Id": teamId },
    data: { name: "Long entry", tool: "ansible", entrypoint },
  });
  expect(created.status()).toBe(201);

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("navigation").getByRole("link", { name: "Templates", exact: true }).click();
  const row = page.getByRole("row", { name: /Long entry/ });
  const entry = row.locator("td.entry .entry-path");
  await expect(entry).toHaveText(entrypoint);
  await expect(entry).toHaveAttribute("title", entrypoint);
  const box = await entry.boundingBox();
  expect(box.height).toBeLessThan(24);
  const clipped = await entry.evaluate((element) => element.scrollWidth > element.clientWidth);
  expect(clipped).toBe(true);
  const tool = await row.locator("td.tool").evaluate((element) => getComputedStyle(element).whiteSpace);
  expect(tool).toBe("nowrap");
  const run = row.locator("td.small");
  await expect(run).toHaveText("Run");
  expect(await run.evaluate((element) => getComputedStyle(element).wordBreak)).toBe("normal");
  const pageWidth = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(pageWidth).toBeLessThanOrEqual(1440);

  await page.setViewportSize({ width: 375, height: 812 });
  await expect(entry).toBeHidden();
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(width).toBeLessThanOrEqual(375);
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(entry).toBeVisible();
});

test("a long workflow description stays complete in the editor header at 1440 px", async ({ page }) => {
  await signInInEnglish(page);
  const teamId = await page.evaluate(async () => {
    const response = await fetch("/api/v1/me");
    const profile = await response.json();
    return profile.teams[0].id;
  });
  const description = "Health check, deploy the web stack and verify the database replica before the traffic switch";
  const created = await post(page.request, "/api/v1/workflows", {
    headers: { "X-Team-Id": teamId },
    data: { name: "Long description", description, graph: { nodes: [], edges: [] } },
  });
  expect(created.status()).toBe(201);

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await page.getByRole("link", { name: "Long description", exact: true }).click();
  const field = page.locator("#wf-description");
  await expect(field).toHaveValue(description);
  await expect(field).toHaveAttribute("title", description);
  const shape = await field.evaluate((element) => ({
    width: element.getBoundingClientRect().width,
    clipped: element.scrollWidth > element.clientWidth + 1,
    overflow: getComputedStyle(element).textOverflow,
  }));
  expect(shape.width).toBeGreaterThan(256);
  if (shape.clipped) expect(shape.overflow).toBe("ellipsis");
  const name = page.locator("#wf-name");
  await expect(name).toBeVisible();
  expect((await name.boundingBox()).width).toBeGreaterThan(100);
  await name.fill("Renamed workflow");
  await expect(page.locator("#wf-status")).toHaveText("Unsaved changes");
  const pageWidth = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(pageWidth).toBeLessThanOrEqual(1440);
});

test("the launch dialog keeps the limit visible and tags under Advanced at 1440 px", async ({ page }) => {
  await signInInEnglish(page);
  const teamId = await page.evaluate(async () => {
    const response = await fetch("/api/v1/me");
    const profile = await response.json();
    return profile.teams[0].id;
  });
  const headers = { "X-Team-Id": teamId };
  const suffix = Date.now();
  const ssh = await post(page.request, "/api/v1/credentials", {
    headers,
    data: { name: `Deploy SSH ${suffix}`, kind: "ssh", secret: { username: "deploy", password: "probe-pass" } },
  });
  expect(ssh.status()).toBe(201);
  const vaults = [];
  for (const vaultId of ["production", "staging", "development", "sandbox"]) {
    const vault = await post(page.request, "/api/v1/credentials", {
      headers,
      data: { name: `Vault ${vaultId} ${suffix}`, kind: "vault", secret: { password: "vault-pass", vault_id: vaultId } },
    });
    expect(vault.status()).toBe(201);
    vaults.push((await vault.json()).id);
  }
  const inventory = await post(page.request, "/api/v1/inventories", {
    headers,
    data: { name: `Production hosts ${suffix}`, body: "[web]\nweb01 ansible_host=10.0.0.1\n" },
  });
  expect(inventory.status()).toBe(201);
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name: `Layout probe ${suffix}`,
      tool: "ansible",
      entrypoint: "playbooks/demo.yml",
      inventory_id: (await inventory.json()).id,
      credential_ids: [(await ssh.json()).id, ...vaults],
      spec: { job_type: "run", verbosity: 1, tags: "web", skip_tags: "slow", limit: "web:&db" },
    },
  });
  expect(created.status()).toBe(201);

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("navigation").getByRole("link", { name: "Templates", exact: true }).click();
  const row = page.getByRole("row", { name: new RegExp(`Layout probe ${suffix}`) });
  await row.getByRole("button", { name: "Launch options", exact: true }).click();
  await row.getByRole("button", { name: "Launch with options", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading")).toContainText(`Layout probe ${suffix}`);
  await expect(dialog).toHaveClass(/overlay-card/);
  const body = dialog.locator(".dialog-body");
  const tags = body.locator('[data-chips="tags"]');
  const limit = body.locator('input[name="limit"]');
  await expect(limit).toBeVisible();
  await expect(body.locator("#launch-advanced")).toBeVisible();
  await body.locator("#launch-advanced summary").click();
  await expect(tags).toBeVisible();

  const layout = await dialog.evaluate((node) => {
    const bodyNode = node.querySelector(".dialog-body");
    const box = (element) => {
      const rect = element.getBoundingClientRect();
      return { top: Math.round(rect.top), bottom: Math.round(rect.bottom) };
    };
    const button = (label) => [...node.querySelectorAll("button")].find((item) => item.textContent.trim() === label);
    return {
      body: {
        ...box(bodyNode),
        scrollTop: bodyNode.scrollTop,
        clientHeight: bodyNode.clientHeight,
        scrollHeight: bodyNode.scrollHeight,
      },
      tags: box(node.querySelector('[data-chips="tags"]')),
      limit: box(node.querySelector('input[name="limit"]')),
      cancel: box(button("Cancel")),
      launch: box(node.querySelector('button[type="submit"]')),
      viewportHeight: window.innerHeight,
    };
  });
  expect(layout.body.scrollTop).toBe(0);
  expect(layout.tags.top).toBeGreaterThanOrEqual(layout.body.top);
  expect(layout.tags.bottom).toBeLessThanOrEqual(layout.body.bottom);
  expect(layout.limit.top).toBeGreaterThanOrEqual(layout.body.top);
  expect(layout.limit.bottom).toBeLessThanOrEqual(layout.body.bottom);
  expect(layout.launch.top).toBeGreaterThanOrEqual(layout.body.bottom);
  expect(layout.cancel.bottom).toBeLessThanOrEqual(layout.viewportHeight);
  expect(layout.launch.bottom).toBeLessThanOrEqual(layout.viewportHeight);

  await page.setViewportSize({ width: 1024, height: 700 });
  const scroller = await body.evaluate((node) => ({ clientHeight: node.clientHeight, scrollHeight: node.scrollHeight }));
  expect(scroller.scrollHeight).toBeGreaterThan(scroller.clientHeight);
  await tags.evaluate((element) => element.scrollIntoView({ block: "nearest" }));
  const tagView = await body.evaluate((node) => {
    const box = (element) => {
      const rect = element.getBoundingClientRect();
      return { top: Math.round(rect.top), bottom: Math.round(rect.bottom) };
    };
    return { ...box(node), tags: box(node.querySelector('[data-chips="tags"]')) };
  });
  expect(tagView.tags.top).toBeGreaterThanOrEqual(tagView.top);
  expect(tagView.tags.bottom).toBeLessThanOrEqual(tagView.bottom);
  await limit.evaluate((element) => element.scrollIntoView({ block: "nearest" }));
  const limitView = await body.evaluate((node) => {
    const box = (element) => {
      const rect = element.getBoundingClientRect();
      return { top: Math.round(rect.top), bottom: Math.round(rect.bottom) };
    };
    return {
      ...box(node),
      scrollTop: node.scrollTop,
      limit: box(node.querySelector('input[name="limit"]')),
    };
  });
  expect(limitView.scrollTop).toBeGreaterThan(0);
  expect(limitView.limit.top).toBeGreaterThanOrEqual(limitView.top);
  expect(limitView.limit.bottom).toBeLessThanOrEqual(limitView.bottom);
});

test("a node card shows its template and limit override", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();

  await focusCanvas(page);
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menuitem", { name: "Add node", exact: true })).toBeFocused();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Add node" })).toBeVisible();
  await dialog.locator("#node-name").fill("Limited deploy");
  await dialog.locator("#node-template").selectOption({ label: "Self-Heal" });
  await dialog.locator("#node-limit").fill("web");
  await dialog.locator('[data-chips="tags"] .chip-entry').fill("web,");
  await expect(dialog.locator('[data-chips="tags"] .chip-text')).toHaveText("web");
  await dialog.getByRole("button", { name: "Create", exact: true }).click();
  await expect(dialog).toHaveCount(0);

  const card = page.locator(".wf-node", { hasText: "Limited deploy" });
  await expect(card).toBeVisible();
  await expect(card.locator(".wf-node-template")).toHaveText("Self-Heal");
  await expect(card.locator(".wf-node-tool")).toHaveAttribute("aria-label", "Ansible");
  await expect(card.locator('[data-chip="limit"]')).toHaveText("Limit: web");
  await expect(card.locator('[data-chip="tags"]')).toHaveText("Tags: web");
});

test("the workflow editor connects, retypes and removes an edge with the keyboard", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  await expect(page).toHaveTitle(/Self-Heal Ablauf/);
  await expect(page).toHaveTitle(/Workflow/);

  const edgeCount = await page.locator("#edges path").count();
  await addNodeWithKeyboard(page, "Keyboard Alpha");
  await addNodeWithKeyboard(page, "Keyboard Beta");
  await expect(page.locator(".wf-node", { hasText: "Keyboard Beta" })).toBeVisible();

  await page.locator(".wf-node", { hasText: "Keyboard Beta" }).focus();
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menuitem", { name: "Edit", exact: true })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("menuitem", { name: "Connect", exact: true })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("#wf-hint")).toContainText("Connecting from Keyboard Beta");

  await pressUntilFocused(page, "Shift+Tab", () => {
    const active = document.activeElement;
    return Boolean(active && active.classList.contains("wf-node") && active.textContent.includes("Keyboard Alpha"));
  });
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator("#wf-hint")).toContainText("added");

  await focusCanvas(page);
  await pressUntilFocused(page, "Tab", () => {
    const active = document.activeElement;
    const label = active && active.getAttribute("aria-label");
    return Boolean(active && active.closest("#edges") && label && label.includes("Keyboard Beta") && label.includes("Keyboard Alpha"));
  });
  await page.keyboard.press("Enter");
  await pressUntilFocused(page, "Tab", () => document.activeElement && document.activeElement.id === "edge-edit");
  await page.keyboard.press("Enter");
  const edgeDialog = page.getByRole("dialog");
  await expect(edgeDialog.getByRole("heading", { name: "Edit edge" })).toBeVisible();
  await edgeDialog.locator("#edge-when").selectOption("failure");
  await edgeDialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator("#wf-hint")).toHaveText("Edge changed.");

  await focusCanvas(page);
  await pressUntilFocused(page, "Tab", () => {
    const active = document.activeElement;
    const label = active && active.getAttribute("aria-label");
    return Boolean(active && active.closest("#edges") && label && label.includes("Keyboard Beta") && label.includes("Keyboard Alpha"));
  });
  await page.keyboard.press("Enter");
  await pressUntilFocused(page, "Tab", () => document.activeElement && document.activeElement.id === "edge-edit");
  await page.keyboard.press("Enter");
  const removeDialog = page.getByRole("dialog");
  await expect(removeDialog.getByRole("heading", { name: "Edit edge" })).toBeVisible();
  await removeDialog.getByRole("button", { name: "Delete edge", exact: true }).click();
  await expect(page.locator("#wf-hint")).toHaveText("Edge removed.");
  await expect(page.locator("#edges path")).toHaveCount(edgeCount);
});

test("keeps the workflow inspector key/value pairs in two columns on a desktop", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  await page.locator('.wf-node[data-id="check"]').click();
  const list = page.locator("#inspector .readonly-kv").first();
  await expect(list).toContainText("Convergence");
  for (const viewport of [{ width: 1440, height: 900 }, { width: 1024, height: 700 }]) {
    await page.setViewportSize(viewport);
    const pairs = await list.evaluate((element) => [...element.querySelectorAll("dt")].map((term) => {
      const label = term.getBoundingClientRect();
      const value = term.nextElementSibling.getBoundingClientRect();
      return { text: term.textContent, label: label.toJSON(), value: value.toJSON() };
    }));
    expect(pairs.length).toBeGreaterThanOrEqual(4);
    for (const pair of pairs) {
      expect(pair.value.left, `${pair.text} leaves the two-column layout at ${viewport.width}px`).toBeGreaterThan(pair.label.left);
      expect(pair.value.top, `${pair.text} is not on the label row at ${viewport.width}px`).toBeLessThan(pair.label.bottom);
    }
  }
});

test("the workflow edge hit area selects a failure edge and names its nodes", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  await page.locator('.wf-node[data-id="check"]').click();
  const inspector = page.locator("#inspector");
  const outgoing = inspector.locator('[data-direction="outgoing"] .edge-row');
  await expect(outgoing.first()).toBeVisible();
  await expect(outgoing.locator(".pill.failure")).toHaveText("On failure");
  expect(await outgoing.locator(".pill.success").count()).toBeGreaterThanOrEqual(1);
  const failure = page.locator("#edges path.failure");
  await expect(failure).toHaveCount(1);
  await clickEdge(page, failure);
  await expect(page.locator("#edge-when")).toHaveCount(0);
  await expect(inspector).toContainText("On failure");
  await expect(inspector).toContainText("Healthcheck");
  await expect(inspector).toContainText("Eskalation");
  await expect(inspector).not.toContainText("Error");
  await page.locator("#edge-edit").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Edit edge" })).toBeVisible();
  await expect(dialog.locator("#edge-when")).toHaveValue("failure");
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(dialog).toHaveCount(0);
});

test("the workflow canvas fits, zooms and pans", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  const canvas = page.locator("#canvas");
  await expect(canvas).toBeVisible();

  await page.locator("[data-canvas-fit]").click();
  const box = await canvas.boundingBox();
  const nodes = page.locator(".wf-node");
  const count = await nodes.count();
  expect(count).toBeGreaterThan(1);
  for (let index = 0; index < count; index += 1) {
    const nodeBox = await nodes.nth(index).boundingBox();
    expect(nodeBox.x).toBeGreaterThanOrEqual(box.x - 1);
    expect(nodeBox.y).toBeGreaterThanOrEqual(box.y - 1);
    expect(nodeBox.x + nodeBox.width).toBeLessThanOrEqual(box.x + box.width + 1);
    expect(nodeBox.y + nodeBox.height).toBeLessThanOrEqual(box.y + box.height + 1);
  }

  const zoom = async () => Number(await canvas.getAttribute("data-zoom"));
  const fitted = await zoom();
  await page.locator("[data-canvas-zoom-in]").click();
  await expect.poll(zoom).toBeGreaterThan(fitted);

  const wheelBefore = await zoom();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -120);
  await page.keyboard.up("Control");
  await expect.poll(zoom).toBeGreaterThan(wheelBefore);

  const viewBefore = Number(await page.locator("#board").getAttribute("data-view-x"));
  await page.mouse.move(box.x + 30, box.y + 30);
  await page.mouse.down();
  await page.mouse.move(box.x + 90, box.y + 50, { steps: 5 });
  await page.mouse.up();
  await expect.poll(async () => Number(await page.locator("#board").getAttribute("data-view-x"))).toBeGreaterThan(viewBefore);
});

test("a left click shows a read-only summary and right-click Edit opens the overlay", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 900 });
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();

  const node = page.locator('.wf-node[data-id="check"]');
  await node.click();
  const inspector = page.locator("#inspector");
  await expect(inspector).toContainText("Healthcheck");
  await expect(inspector.locator("#node-name")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Edit node" })).toHaveCount(0);
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await node.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Edit node" })).toBeVisible();
  await expect(dialog.locator("#node-name")).toHaveValue("Healthcheck");
  const overflow = await dialog.evaluate((element) => element.scrollWidth - element.clientWidth);
  expect(overflow).toBeLessThanOrEqual(1);
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator("#wf-status")).toHaveText("All changes saved");
});

test("the workflow editor reflows at 375 px and opens the inspector on selection", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await page.setViewportSize({ width: 375, height: 812 });
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  await expect(page.locator("#canvas")).toBeVisible();

  const pageWidth = async () => page.evaluate(() => ({
    content: document.documentElement.scrollWidth,
    viewport: window.innerWidth,
  }));
  await expect.poll(async () => (await pageWidth()).content).toBeLessThanOrEqual(375);

  const toggle = page.locator("#inspector-toggle");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  const node = page.locator('.wf-node[data-id="check"]');
  await node.scrollIntoViewIfNeeded();
  await node.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(page.locator("#inspector .node-panel")).toBeVisible();
  await expect(page.locator("#inspector #node-name")).toHaveCount(0);
  const after = await pageWidth();
  expect(after.content).toBeLessThanOrEqual(after.viewport);
  const inspector = await page.locator("#inspector").boundingBox();
  expect(inspector.y).toBeLessThan(812);

  await page.setViewportSize({ width: 1024, height: 900 });
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(page.locator("#inspector")).toBeVisible();
  await page.setViewportSize({ width: 375, height: 812 });
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator("#inspector")).toBeHidden();
});

test("an empty workflow builds a success chain without the context menu", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await page.getByRole("link", { name: "+ Workflow", exact: true }).click();
  const create = page.getByRole("dialog");
  await expect(create.getByRole("heading", { name: "New workflow" })).toBeVisible();
  await create.getByRole("textbox", { name: /^Name/ }).fill("Handle chain");
  await create.getByRole("button", { name: "Create and open", exact: true }).click();
  await expect(create).toHaveCount(0);

  await expect(page.locator("#wf-add-first")).toBeVisible();
  await expect(page.locator("[data-add-port]")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Launch", exact: true })).toBeDisabled();
  await expect(page.locator("#wf-validation")).toHaveText("The workflow has no nodes yet.");

  await page.locator("#wf-add-first").focus();
  await page.keyboard.press("Enter");
  const first = page.getByRole("dialog");
  await expect(first.getByRole("heading", { name: "Add node" })).toBeVisible();
  await first.locator("#node-name").fill("First step");
  await first.getByRole("button", { name: "Create", exact: true }).click();
  await expect(first).toHaveCount(0);
  await expect(page.locator(".wf-node")).toHaveCount(1);
  await expect(page.locator("#wf-add-first")).toBeHidden();

  const firstNode = page.locator(".wf-node", { hasText: "First step" });
  await firstNode.locator('[data-add-port="success"]').click();
  const second = page.getByRole("dialog");
  await expect(second.getByRole("heading", { name: "Add node" })).toBeVisible();
  await second.locator("#node-name").fill("Second step");
  await second.getByRole("button", { name: "Create", exact: true }).click();
  await expect(second).toHaveCount(0);

  await expect(page.locator(".wf-node")).toHaveCount(2);
  await expect(page.locator("#edges path.success")).toHaveCount(1);

  await page.locator(".wf-node", { hasText: "Second step" }).click();
  await page.getByRole("button", { name: "Actions for Second step", exact: true }).click();
  await page.getByRole("menuitem", { name: "Connect", exact: true }).click();
  const sourceBox = await page.locator(".wf-node", { hasText: "Second step" }).boundingBox();
  const targetBox = await page.locator(".wf-node", { hasText: "First step" }).boundingBox();
  await page.mouse.move(sourceBox.x + sourceBox.width / 2, sourceBox.y + sourceBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(targetBox.x + targetBox.width / 2, targetBox.y + targetBox.height / 2, { steps: 5 });
  await page.mouse.up();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator("#wf-hint")).toHaveText("This connection would create a cycle.");
  await expect(page.locator("#edges path.edge-line")).toHaveCount(1);
});

test("Delete removes a connected node and Ctrl+Z restores it with its edge", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  const source = page.locator('.wf-node[data-id="check"]');
  await expect(source).toBeVisible();
  await expect(page.locator("#edges path.edge-line").first()).toBeVisible();
  const edgeCount = await page.locator("#edges path.edge-line").count();
  await source.locator('[data-add-port="success"]').click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Add node" })).toBeVisible();
  await dialog.locator("#node-name").fill("Undo target");
  await dialog.getByRole("button", { name: "Create", exact: true }).click();
  await expect(dialog).toHaveCount(0);

  const added = page.locator(".wf-node", { hasText: "Undo target" });
  await expect(added).toBeVisible();
  await expect(page.locator("#edges path.edge-line")).toHaveCount(edgeCount + 1);

  await added.focus();
  await page.keyboard.press("Delete");
  await expect(page.locator(".wf-node", { hasText: "Undo target" })).toHaveCount(0);
  await expect(page.locator("#edges path.edge-line")).toHaveCount(edgeCount);
  await expect(page.locator("#wf-toast")).toContainText("Node deleted.");

  await page.keyboard.press("Control+z");
  await expect(page.locator(".wf-node", { hasText: "Undo target" })).toBeVisible();
  await expect(page.locator("#edges path.edge-line")).toHaveCount(edgeCount + 1);
});

test("a finished workflow run shows its path, closes output on Escape and is reachable from the Runs tab", async ({ page }) => {
  test.setTimeout(120000);
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  await page.locator("#wf-launch").click();
  await expect(page).toHaveURL(/#\/runs\/[0-9a-f-]+$/);

  const state = page.locator("#run-state");
  await expect(state).toHaveText(/Successful|Failed/, { timeout: 90000 });
  const node = page.locator('.wf-node[data-id="check"]');
  await expect(node.locator(".wf-node-status-text")).toHaveText(/Successful|Failed/);
  await expect(page.getByRole("link", { name: "Back to the workflow", exact: true })).toHaveCount(1);

  await node.focus();
  await expect(node).toBeFocused();
  await page.keyboard.press("Enter");
  const overlay = page.locator("#node-output");
  await expect(overlay).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(overlay).toHaveCount(0);
  await expect(node).toBeFocused();

  const runHash = new URL(page.url()).hash;
  await page.getByRole("link", { name: "Back to the workflow", exact: true }).click();
  await page.getByRole("tab", { name: "Runs", exact: true }).click();
  const runLink = page.locator(`#wf-panel-runs a[href="${runHash}"]`).first();
  await expect(runLink).toBeVisible();
  await runLink.click();
  await expect(page).toHaveURL(new RegExp(`${runHash.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`));

  await page.setViewportSize({ width: 375, height: 812 });
  const topStatus = page.locator("#run-state-top");
  await expect(topStatus).toBeVisible();
  const statusBox = await topStatus.boundingBox();
  expect(statusBox.y).toBeLessThan(812);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
});

test("the workflow editor turns view-only when the window becomes a phone", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 900 });
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeVisible();

  await page.setViewportSize({ width: 844, height: 390 });
  await expect(page.locator("#wf-desktop-note")).toBeVisible();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Launch", exact: true })).toHaveCount(0);
  await expect(page.locator("#wf-tab-danger")).toHaveCount(0);

  await page.setViewportSize({ width: 1024, height: 900 });
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeVisible();
  await expect(page.locator("#wf-desktop-note")).toHaveCount(0);
});

test("a viewer inspects a workflow node without edit controls", async ({ page }) => {  await signInInEnglish(page);
  const teams = await (await page.request.get("/api/v1/teams")).json();
  const team = teams.find((item) => item.name === "Plattform") || teams[0];
  const users = await (await page.request.get("/api/v1/users")).json();
  if (!users.some((user) => user.username === "carol")) {
    const created = await post(page.request, "/api/v1/users", {
      data: { username: "carol", password: "carol-viewer-pass", display_name: "Carol Viewer" },
    });
    expect(created.status()).toBe(201);
  }
  const member = await post(page.request, `/api/v1/teams/${team.id}/members`, {
    data: { username: "carol", role: "viewer" },
  });
  expect(member.status()).toBe(201);

  await page.getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeVisible();
  await page.getByLabel("Username").fill("carol");
  await page.getByLabel("Password").fill("carol-viewer-pass");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
  await page.locator("#team-select").selectOption(team.id);

  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();
  await expect(page.locator(".top .pill.read-only")).toHaveText("Read-only");
  await expect(page.locator("#wf-hint")).toHaveText(`Read-only. Operators of team ${team.name} can edit.`);
  await expect(page.getByRole("button", { name: "Save", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Launch", exact: true })).toHaveCount(0);
  await expect(page.locator("#wf-add-first")).toHaveCount(0);

  const node = page.locator('.wf-node[data-id="heal"]');
  await node.click();
  const inspector = page.locator("#inspector");
  await expect(inspector).toContainText("Self-Heal");
  await expect(inspector).toContainText("Inventory");
  await expect(inspector).toContainText("Limit");
  await expect(inspector).toContainText("Tags");
  await expect(inspector).toContainText("Extra variables");
  await expect(inspector).toContainText("Connections");
  await expect(inspector).toContainText("Outgoing");
  await expect(inspector).toContainText("Incoming");
  await expect(page.locator("#node-name")).toHaveCount(0);
  await expect(page.locator("#node-delete")).toHaveCount(0);
  await expect(page.locator("#node-connect")).toHaveCount(0);
  await expect(page.locator("#node-edit-dialog")).toHaveCount(0);
  await expect(page.locator("#edge-edit-dialog")).toHaveCount(0);
  await expect(page.locator("[data-node-menu]")).toHaveCount(0);
  await expect(page.locator("[data-add-port]")).toHaveCount(0);

  const failure = page.locator("#edges path.failure");
  const point = await failure.evaluate((element) => {
    const middle = element.getPointAtLength(element.getTotalLength() / 2);
    const matrix = element.getScreenCTM();
    return {
      x: middle.x * matrix.a + middle.y * matrix.c + matrix.e,
      y: middle.x * matrix.b + middle.y * matrix.d + matrix.f,
    };
  });
  await page.mouse.click(point.x + 5, point.y + 5);
  await expect(inspector).toContainText("On failure");
  await expect(page.locator("#edge-when")).toHaveCount(0);
  await expect(page.locator("#edge-delete")).toHaveCount(0);

  await page.locator("#board").click({ button: "right", position: { x: 40, y: 40 } });
  await expect(page.getByRole("menuitem", { name: "Add node", exact: true })).toHaveCount(0);
});

test("a dragged workflow node snaps to the grid and tidy up avoids overlaps", async ({ page }) => {
  await signInInEnglish(page);
  await page.getByRole("navigation").getByRole("link", { name: "Workflows", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  await page.getByRole("link", { name: "Self-Heal Ablauf", exact: true }).click();

  const node = page.locator('.wf-node[data-id="check"]');
  await node.scrollIntoViewIfNeeded();
  const box = await node.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + 37, box.y + box.height / 2 + 23, { steps: 5 });
  await page.mouse.up();

  const dragged = await node.evaluate((element) => ({
    x: Number.parseFloat(element.style.left),
    y: Number.parseFloat(element.style.top),
  }));
  expect(dragged.x % 22).toBe(0);
  expect(dragged.y % 22).toBe(0);

  await page.locator("#wf-auto-layout").click();
  await expect(page.locator("#wf-status")).toHaveText("Unsaved changes");
  const positions = await page.locator(".wf-node").evaluateAll((elements) => elements.map((element) => ({
    x: Number.parseFloat(element.style.left),
    y: Number.parseFloat(element.style.top),
    width: element.offsetWidth,
    height: element.offsetHeight,
  })));
  for (let left = 0; left < positions.length; left += 1) {
    for (let right = left + 1; right < positions.length; right += 1) {
      const first = positions[left];
      const second = positions[right];
      const overlap = first.x < second.x + second.width
        && first.x + first.width > second.x
        && first.y < second.y + second.height
        && first.y + first.height > second.y;
      expect(overlap).toBe(false);
    }
  }
});

function rgbLuminance(value) {
  const channels = (String(value).match(/[\d.]+/g) || []).slice(0, 3).map(Number);
  const linear = channels.map((channel) => {
    const unit = channel / 255;
    return unit <= 0.04045 ? unit / 12.92 : ((unit + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
}

function rgbContrast(first, second) {
  const a = rgbLuminance(first);
  const b = rgbLuminance(second);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

async function computedColors(locator) {
  return locator.first().evaluate((element) => {
    const style = getComputedStyle(element);
    return { color: style.color, background: style.backgroundColor, border: style.borderColor };
  });
}

async function themeAttribute(page) {
  return page.evaluate(() => document.documentElement.dataset.theme);
}

test("the activity page lists a sync and a launch and the filters narrow it", async ({ page }) => {
  await signInInEnglish(page);
  const teamId = await page.evaluate(async () => {
    const response = await fetch("/api/v1/me");
    const profile = await response.json();
    return profile.teams[0].id;
  });
  const headers = { "X-Team-Id": teamId };
  const suffix = Date.now();
  const projects = await (await page.request.get("/api/v1/projects", { headers })).json();
  const synced = await post(page.request, `/api/v1/projects/${projects[0].id}/sync`, { headers, data: {} });
  expect(synced.status()).toBe(200);
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: { name: `Activity probe ${suffix}`, tool: "shell", spec: { script: "#!/bin/sh\ntrue\n" } },
  });
  expect(created.status()).toBe(201);
  const template = await created.json();
  const launched = await post(page.request, `/api/v1/templates/${template.id}/launch`, { headers, data: { extra_vars: {} } });
  expect(launched.status()).toBe(202);

  const nav = page.getByRole("navigation");
  await nav.getByRole("link", { name: "Activity", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Activity" })).toBeVisible();
  const rows = page.locator("#activity-table tbody tr");
  const probe = rows.filter({ hasText: `Activity probe ${suffix}` });
  await expect(probe).toHaveCount(2);
  await expect(probe.filter({ hasText: "Created" })).toHaveCount(1);
  await expect(probe.filter({ hasText: "Launched" })).toHaveCount(1);
  await expect(rows.filter({ hasText: "Synced" }).filter({ hasText: projects[0].name }).first()).toBeVisible();

  await page.locator("#activity-action").selectOption("create");
  await expect(page).toHaveURL(/action=create/);
  await expect(probe).toHaveCount(1);
  await expect(probe.first()).toContainText("Created");
  await expect(probe.first().locator(".pill.successful")).toHaveText("Successful");

  await page.locator("#activity-object").selectOption("job");
  await expect(probe).toHaveCount(0);

  await page.getByRole("button", { name: "Clear filter", exact: true }).click();
  await expect(probe.filter({ hasText: "Launched" })).toHaveCount(1);
  await expect(page.locator("#activity-action")).toHaveValue("");
  await expect(page.locator("#activity-object")).toHaveValue("");
});

test.describe("dark theme", () => {
  test.use({ colorScheme: "dark" });

  test("the sign-in page, a list page, the template overlay and a job log follow the system preference", async ({ page }) => {
    test.setTimeout(120000);
    await page.goto("/");
    await expect(page.locator(".login-card")).toBeVisible();
    expect(await themeAttribute(page)).toBe("dark");

    const login = await computedColors(page.locator(".login-card"));
    expect(rgbLuminance(login.background)).toBeLessThan(0.1);
    expect(rgbContrast(login.color, login.background)).toBeGreaterThanOrEqual(4.5);
    const loginField = await computedColors(page.locator('.login-card input[name="username"]'));
    expect(rgbLuminance(loginField.background)).toBeLessThan(0.3);

    await page.getByRole("button", { name: "Sprache" }).click();
    await page.getByRole("option", { name: /English/ }).click();
    await page.getByLabel("Username").fill(username);
    await page.getByLabel("Password").fill(password);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByRole("navigation")).toBeVisible();

    const body = await computedColors(page.locator("body"));
    expect(rgbLuminance(body.background)).toBeLessThan(0.1);
    const side = await computedColors(page.locator(".side"));
    expect(rgbLuminance(side.background)).toBeLessThan(0.1);
    const navLink = await computedColors(page.locator(".nav a").first());
    expect(rgbContrast(navLink.color, side.background)).toBeGreaterThanOrEqual(4.5);

    await page.getByRole("navigation").getByRole("link", { name: "Templates", exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Templates" })).toBeVisible();
    const list = await computedColors(page.locator("#template-table .table tbody tr").first());
    const card = await computedColors(page.locator("#template-table").locator("xpath=ancestor::section[contains(@class,'card')]"));
    expect(rgbLuminance(card.background)).toBeLessThan(0.2);
    expect(rgbContrast(list.color, card.background)).toBeGreaterThanOrEqual(4.5);

    await page.getByRole("link", { name: "Healthcheck", exact: true }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("heading", { name: "Edit template" })).toBeVisible();
    const overlay = await computedColors(dialog);
    expect(rgbLuminance(overlay.background)).toBeLessThan(0.2);
    const field = await computedColors(dialog.getByRole("textbox", { name: /^Name/ }));
    expect(rgbLuminance(field.background)).toBeLessThan(0.3);
    expect(rgbContrast(field.color, field.background)).toBeGreaterThanOrEqual(4.5);
    const tab = await computedColors(dialog.getByRole("tab", { name: "Schedules", exact: true }));
    expect(rgbContrast(tab.color, overlay.background)).toBeGreaterThanOrEqual(4.5);
    await dialog.getByRole("button", { name: "Close" }).click();
    await expect(dialog).toHaveCount(0);

    await page.getByRole("row", { name: /Healthcheck/ }).getByRole("button", { name: "Launch", exact: true }).click();
    const launchPrompt = page.locator("#launch-prompt");
    await expect(launchPrompt).toBeVisible();
    await launchPrompt.getByRole("button", { name: "Launch", exact: true }).click();
    await expect(page).toHaveURL(/#\/jobs\/[0-9a-f-]+$/);
    await expect(page.getByText("healthcheck ok", { exact: true })).toBeVisible({ timeout: 30000 });
    const log = await computedColors(page.locator(".log"));
    expect(rgbLuminance(log.background)).toBeLessThan(0.1);
    expect(rgbContrast(log.color, log.background)).toBeGreaterThanOrEqual(4.5);
    const status = await computedColors(page.locator(".pill.successful").first());
    expect(rgbContrast(status.color, status.background)).toBeGreaterThanOrEqual(4.5);
    expect(status.background).not.toBe(log.background);
  });

  test("the theme control persists an explicit choice and returns to the system preference", async ({ page }) => {
    await page.goto("/");
    await signInInEnglish(page);
    const select = page.locator("[data-theme-select]").first();
    await expect(select).toHaveValue("system");
    expect(await themeAttribute(page)).toBe("dark");

    await select.selectOption("light");
    expect(await themeAttribute(page)).toBe("light");
    expect(await page.evaluate(() => localStorage.getItem("koreograf.theme"))).toBe("light");
    await expect.poll(async () => rgbLuminance(await page.evaluate(() => getComputedStyle(document.body).backgroundColor))).toBeGreaterThan(0.8);

    await page.reload();
    await expect(page.getByRole("navigation")).toBeVisible();
    expect(await themeAttribute(page)).toBe("light");
    await expect(page.locator("[data-theme-select]").first()).toHaveValue("light");

    await page.locator("[data-theme-select]").first().selectOption("system");
    expect(await themeAttribute(page)).toBe("dark");
    expect(await page.evaluate(() => localStorage.getItem("koreograf.theme"))).toBe("system");
  });
});

test("an operator syncs a project and an inventory from their lists", async ({ page }) => {
  test.setTimeout(120000);
  await signInInEnglish(page);
  const teams = await (await page.request.get("/api/v1/teams")).json();
  const team = teams.find((item) => item.name === "Plattform") || teams[0];
  const members = await (await page.request.get(`/api/v1/teams/${team.id}/members`)).json();
  for (const [username, displayName, password, role] of [
    ["sync-operator", "Sync Operator", "operator-pass", "operator"],
    ["sync-viewer", "Sync Viewer", "viewer-pass", "viewer"],
  ]) {
    const users = await (await page.request.get("/api/v1/users")).json();
    if (!users.some((user) => user.username === username)) {
      const created = await post(page.request, "/api/v1/users", {
        data: { username, display_name: displayName, password },
      });
      expect(created.status()).toBe(201);
    }
    if (!members.some((member) => member.username === username)) {
      const member = await post(page.request, `/api/v1/teams/${team.id}/members`, {
        data: { username, role },
      });
      expect(member.status()).toBe(201);
    }
  }

  const suffix = Date.now();
  const projectName = `List sync project ${suffix}`;
  const inventoryName = `List sync inventory ${suffix}`;
  mkdirSync(join(tmpdir(), "koreograf-e2e-projects"), { recursive: true });
  const repo = mkdtempSync(join(tmpdir(), "koreograf-e2e-projects", "repo-"));
  execFileSync("git", ["init", "-b", "main", repo]);
  execFileSync("git", ["-C", repo, "config", "user.email", "test@example.com"]);
  execFileSync("git", ["-C", repo, "config", "user.name", "Koreograf Test"]);
  mkdirSync(join(repo, "inventory"));
  writeFileSync(join(repo, "inventory", "hosts.ini"), "[all]\nlocalhost ansible_connection=local\n");
  writeFileSync(join(repo, "site.yml"), "- hosts: all\n  tasks: []\n");
  execFileSync("git", ["-C", repo, "add", "inventory/hosts.ini", "site.yml"]);
  execFileSync("git", ["-C", repo, "commit", "-m", "main"]);
  const demo = `file://${repo}`;
  const createdProject = await post(page.request, "/api/v1/projects", {
    headers: { "X-Team-Id": team.id },
    data: { name: projectName, source_type: "git", source: demo, revision: "main" },
  });
  expect(createdProject.status()).toBe(201);
  const project = await createdProject.json();
  const synced = await post(page.request, `/api/v1/projects/${project.id}/sync`, {
    headers: { "X-Team-Id": team.id },
    data: {},
  });
  expect(synced.status()).toBe(200);
  const createdInventory = await post(page.request, "/api/v1/inventories", {
    headers: { "X-Team-Id": team.id },
    data: {
      name: inventoryName,
      sources: [{ kind: "project", project_id: project.id, path: "inventory/hosts.ini" }],
    },
  });
  expect(createdInventory.status()).toBe(201);

  const delayed = (pattern) => page.route(pattern, async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 500));
    await route.continue();
  });
  await delayed("**/api/v1/projects/*/sync");
  await delayed("**/api/v1/inventories/*/sync");

  await page.getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeVisible();
  await page.getByLabel("Username").fill("sync-operator");
  await page.getByLabel("Password").fill("operator-pass");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
  await page.locator("#team-select").selectOption(team.id);

  await page.getByRole("navigation").getByRole("link", { name: "Projects", exact: true }).click();
  const projectRow = page.getByRole("row", { name: new RegExp(projectName) });
  await expect(projectRow).toBeVisible();
  const projectSync = projectRow.getByRole("button", { name: "Sync", exact: true });
  await expect(projectSync).toBeVisible();
  await projectSync.click();
  await expect(projectRow.getByRole("button", { name: "Syncing…", exact: true })).toBeDisabled();
  await expect(projectRow.locator('td[data-label="Last sync"]')).toContainText("sync-operator", { timeout: 30000 });
  await expect(projectRow.locator('td[data-label="Last sync"]')).toContainText("Success");

  await page.getByRole("navigation").getByRole("link", { name: "Inventories", exact: true }).click();
  const inventoryRow = page.getByRole("row", { name: new RegExp(inventoryName) });
  await expect(inventoryRow).toBeVisible();
  const inventorySync = inventoryRow.getByRole("button", { name: "Refresh", exact: true });
  await expect(inventorySync).toBeVisible();
  await inventorySync.click();
  await expect(inventoryRow.getByRole("button", { name: "Refreshing…", exact: true })).toBeDisabled();
  await expect(inventoryRow.locator('td[data-label="Last sync"]')).toContainText("sync-operator", { timeout: 30000 });
  await expect(inventoryRow.locator('td[data-label="Last sync"]')).toContainText("Success");

  await page.getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeVisible();
  await page.getByLabel("Username").fill("sync-viewer");
  await page.getByLabel("Password").fill("viewer-pass");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
  await page.locator("#team-select").selectOption(team.id);
  await page.getByRole("navigation").getByRole("link", { name: "Projects", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Projects" })).toBeVisible();
  await expect(page.locator("[data-sync-project]")).toHaveCount(0);
  await page.getByRole("navigation").getByRole("link", { name: "Inventories", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Inventories" })).toBeVisible();
  await expect(page.locator("[data-sync-inventory]")).toHaveCount(0);
  rmSync(repo, { recursive: true, force: true });
});

test("the account page lists sessions, marks the current one and ends another", async ({ page }) => {
  await signInInEnglish(page);
  const second = await post(page.request, "/api/v1/login", {
    data: { username, password },
  });
  expect(second.ok()).toBe(true);

  await page.goto("/#/account");
  await expect(page.getByRole("heading", { level: 1, name: "My account" })).toBeVisible();
  const sessions = page.locator("section.card").filter({
    has: page.getByRole("heading", { name: "Sessions", exact: true }),
  });
  const rows = sessions.locator("tbody tr");
  await expect(rows.first()).toBeVisible();
  const before = await rows.count();
  expect(before).toBeGreaterThanOrEqual(2);
  const current = rows.filter({ hasText: "This session" });
  await expect(current).toHaveCount(1);
  await expect(current.locator('td[data-label="Created"]')).toContainText("This session");
  await expect(current.getByRole("button", { name: "End session", exact: true })).toHaveCount(0);
  const other = rows.filter({ hasNotText: "This session" }).first();
  const endOther = other.getByRole("button", { name: "End session", exact: true });
  const sessionId = await endOther.getAttribute("data-end-session");
  await endOther.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "End session", exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "End session", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(sessions.locator(`[data-end-session="${sessionId}"]`)).toHaveCount(0);
  await expect(rows.filter({ hasText: "This session" })).toHaveCount(1);
});

test("the account page shows devices and ends every other session at once", async ({ page }) => {
  await signInInEnglish(page);
  for (let index = 0; index < 2; index += 1) {
    const extra = await post(page.request, "/api/v1/login", {
      data: { username, password },
    });
    expect(extra.ok()).toBe(true);
  }

  await page.goto("/#/account");
  await expect(page.getByRole("heading", { level: 1, name: "My account" })).toBeVisible();
  const sessions = page.locator("section.card").filter({
    has: page.getByRole("heading", { name: "Sessions", exact: true }),
  });
  const rows = sessions.locator("tbody tr");
  await expect(rows.first()).toBeVisible();
  const before = await rows.count();
  expect(before).toBeGreaterThanOrEqual(3);
  const current = rows.filter({ hasText: "This session" });
  await expect(current).toHaveCount(1);
  await expect(current.locator('td[data-label="Device"]')).not.toHaveText("");
  for (const row of await rows.all()) {
    await expect(row.locator('td[data-label="Device"]')).not.toHaveText("");
  }

  const button = sessions.getByRole("button", { name: "End all other sessions", exact: true });
  await expect(button).toBeVisible();
  await button.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "End all other sessions", exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "End all other sessions", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(rows).toHaveCount(1);
  await expect(rows.filter({ hasText: "This session" })).toHaveCount(1);
  await expect(button).toHaveCount(0);
});

test("the account page creates a token with a lifetime and shows its expiry", async ({ page }) => {
  await signInInEnglish(page);
  await page.goto("/#/account");
  await expect(page.getByRole("heading", { level: 1, name: "My account" })).toBeVisible();

  const form = page.locator("#token-form");
  const scope = form.locator('select[name="scope"]');
  await expect(scope).toBeVisible();
  await expect(scope).toHaveValue("write");
  await expect(scope.locator("option")).toHaveText(["Read and write", "Read-only"]);
  const lifetime = form.locator('select[name="expires_in_days"]');
  await expect(lifetime).toBeVisible();
  await expect(lifetime).toHaveValue("90");
  await expect(lifetime.locator("option")).toHaveText(["30 days", "90 days", "365 days", "No expiry"]);
  await scope.selectOption("read");
  await lifetime.selectOption("30");
  await form.locator('input[name="name"]').fill("Playwright token");
  await form.getByRole("button", { name: "Create token", exact: true }).click();

  const row = page.getByRole("row", { name: /Playwright token/ });
  await expect(row).toBeVisible();
  await expect(row.locator('td[data-label="Scope"]')).toContainText("Read-only");
  const expires = row.locator('td[data-label="Expires"]');
  await expect(expires).not.toHaveText("Never expires");
  await expect(expires).toContainText(/\d{2}\/\d{2}\/\d{4}/);

  await page.getByRole("button", { name: /^Language/ }).click();
  await page.getByRole("option", { name: /Deutsch/ }).click();
  await expect(scope.locator("option")).toHaveText(["Lesen und schreiben", "Nur lesen"]);
  await expect(row.locator('td[data-label="Zugriff"]')).toContainText("Nur lesen");

  const tokens = await page.evaluate(async () => (await (await fetch("/api/v1/me/tokens")).json()));
  const created = tokens.find((item) => item.name === "Playwright token");
  expect(created).toBeTruthy();
  expect(created.scope).toBe("read");
  expect(created.expired).toBe(false);
  expect(typeof created.expires_at).toBe("string");
});

test("a double click on Create token creates one account token", async ({ page }) => {
  await signInInEnglish(page);
  await page.goto("/#/account");
  await expect(page.getByRole("heading", { level: 1, name: "My account" })).toBeVisible();

  const form = page.locator("#token-form");
  await form.locator('input[name="name"]').fill("Double click account");
  await form.getByRole("button", { name: "Create token", exact: true }).dblclick();

  await expect(page.getByRole("row", { name: /Double click account/ })).toHaveCount(1);
  const tokens = await page.evaluate(async () => await (await fetch("/api/v1/me/tokens")).json());
  expect(tokens.filter((item) => item.name === "Double click account")).toHaveLength(1);
});

test("a double click on Create token creates one service-account token", async ({ page }) => {
  await signInInEnglish(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/service-accounts", {
    headers,
    data: {
      username: `double-click-${Date.now().toString(36)}`,
      display_name: "Double click bot",
      teams: [{ team_id: headers["X-Team-Id"], role: "operator" }],
    },
  });
  expect(created.status()).toBe(201);
  const account = await created.json();
  await page.goto(`/#/service-accounts?edit=${account.id}&tab=tokens`);

  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Double click bot" })).toBeVisible();
  const form = dialog.locator("#service-account-token-form");
  await form.locator('input[name="name"]').fill("Double click service");
  await form.getByRole("button", { name: "Create token", exact: true }).dblclick();
  await page.waitForLoadState("networkidle");

  const tokens = await page.evaluate(async (id) => await (await fetch(`/api/v1/service-accounts/${id}/tokens`)).json(), account.id);
  expect(tokens.filter((item) => item.name === "Double click service")).toHaveLength(1);
});

test("disabling a service account asks first and Escape keeps it enabled", async ({ page }) => {
  await signInInEnglish(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/service-accounts", {
    headers,
    data: {
      username: `disable-${Date.now().toString(36)}`,
      display_name: "Disable bot",
      teams: [{ team_id: headers["X-Team-Id"], role: "operator" }],
    },
  });
  expect(created.status()).toBe(201);
  const account = await created.json();
  await page.goto(`/#/service-accounts?edit=${account.id}`);

  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Disable bot" })).toBeVisible();
  await dialog.locator("[data-disable-account]").click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm.getByRole("heading", { name: "Disable service account", exact: true })).toBeVisible();
  await expect(confirm).toContainText(account.display_name);

  await page.keyboard.press("Escape");
  await expect(confirm).toHaveCount(0);
  const stored = await page.evaluate(async (id) => await (await fetch(`/api/v1/service-accounts/${id}`)).json(), account.id);
  expect(stored.disabled).toBe(false);
});

test("removing a user membership asks first and Escape keeps it", async ({ page }) => {
  await signInInEnglish(page);
  const headers = await teamHeaders(page);
  const suffix = Date.now().toString(36);
  const member = `membership-${suffix}`;
  const created = await post(page.request, "/api/v1/users", {
    data: {
      username: member,
      display_name: `Membership user ${suffix}`,
      password: "membership-pass",
      is_admin: false,
    },
  });
  expect(created.status()).toBe(201);
  const account = await created.json();
  const added = await post(page.request, `/api/v1/teams/${headers["X-Team-Id"]}/members`, {
    headers,
    data: { username: member, role: "viewer" },
  });
  expect(added.status()).toBe(201);

  await page.goto(`/#/users?edit=${account.id}&tab=memberships`);
  const dialog = page.getByRole("dialog");
  await dialog.locator("[data-leave]").click();
  const confirm = page.locator("#confirm-dialog");
  await expect(confirm.getByRole("heading", { name: "Remove", exact: true })).toBeVisible();
  await expect(confirm).toContainText(account.display_name);
  await page.keyboard.press("Escape");
  await expect(confirm).toHaveCount(0);

  const members = await page.evaluate(async (team) => await (await fetch(`/api/v1/teams/${team}/members`)).json(), headers["X-Team-Id"]);
  expect(members.some((item) => item.username === member)).toBe(true);
});

test("a new service-account token is announced and focuses Copy", async ({ page }) => {
  await signInInEnglish(page);
  const headers = await teamHeaders(page);
  const created = await post(page.request, "/api/v1/service-accounts", {
    headers,
    data: {
      username: `token-focus-${Date.now().toString(36)}`,
      display_name: "Token focus bot",
      teams: [{ team_id: headers["X-Team-Id"], role: "operator" }],
    },
  });
  expect(created.status()).toBe(201);
  const account = await created.json();
  await page.goto(`/#/service-accounts?edit=${account.id}&tab=tokens`);

  const dialog = page.getByRole("dialog");
  const form = dialog.locator("#service-account-token-form");
  await form.locator('input[name="name"]').fill("Focus token");
  await form.getByRole("button", { name: "Create token", exact: true }).click();

  const banner = page.getByRole("dialog").locator('.banner[role="status"]');
  await expect(banner).toBeVisible();
  await expect(banner.locator("code")).not.toHaveText("");
  await expect(page.getByRole("dialog").locator("[data-copy]")).toBeFocused();
  await expect(page.getByRole("dialog").getByRole("row", { name: /Focus token/ })).toBeVisible();
});

test("an unreachable NetBox names the host without raw transport text", async ({ page }) => {
  test.setTimeout(60000);
  await signInInEnglish(page);
  const headers = await teamHeaders(page);
  const credential = await post(page.request, "/api/v1/credentials", {
    headers,
    data: {
      name: `Closed NetBox ${Date.now().toString(36)}`,
      kind: "netbox",
      secret: { token: "secret-token", url: "http://192.0.2.1:9" },
    },
  });
  expect(credential.status()).toBe(201);
  const netbox = await credential.json();
  const inventory = await post(page.request, "/api/v1/inventories", {
    headers,
    data: {
      name: `NetBox source ${Date.now().toString(36)}`,
      body: "[all]\nlocalhost ansible_connection=local\n",
    },
  });
  expect(inventory.status()).toBe(201);
  const row = await inventory.json();

  await page.goto(`/#/inventories/${row.id}`);
  await page.locator('#add-source-card [data-add-kind="netbox"]').click();
  const card = page.locator('#source-drafts [data-kind="netbox"]');
  await expect(card).toBeVisible();
  await card.locator('select[name="credential_id"]').selectOption(netbox.id);
  await card.locator("[data-netbox-test]").click();

  const status = card.locator("[data-netbox-test-status]");
  await expect(status).toContainText("NetBox at http://192.0.2.1:9 is not reachable", { timeout: 20000 });
  await expect(status).toContainText("Check the address");
  await expect(status).not.toContainText("error sending request");
});

test("the target hint follows the tool and a stored secret keeps its remove row", async ({ page }) => {
  const vaultHint = "One credential of each kind. Search a vault credential to attach it here.";
  await page.setViewportSize({ width: 1280, height: 900 });
  await signInInEnglish(page);

  const saved = await storeAssistantKey(page);
  expect(saved.status()).toBe(200);
  const teamId = await page.evaluate(async () => (await (await fetch("/api/v1/me")).json()).teams[0].id);
  const vault = await post(page.request, "/api/v1/credentials", {
    headers: { "X-Team-Id": teamId },
    data: {
      name: `Vault hint ${Date.now()}`,
      kind: "vault",
      secret: { password: "vault-pass", vault_id: "hint" },
    },
  });
  expect(vault.status()).toBe(201);
  await page.getByRole("navigation").getByRole("link", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Settings" })).toBeVisible();
  await page.getByRole("tab", { name: "Assistant", exact: true }).click();
  const remove = page.getByRole("checkbox", { name: "Remove API key", exact: true });
  await expect(remove).toBeVisible();
  const layout = await remove.evaluate((input) => {
    const label = input.closest("label.field.check");
    const text = label.querySelector("span");
    const box = (node) => {
      const rect = node.getBoundingClientRect();
      return { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right };
    };
    return {
      display: getComputedStyle(label).display,
      align: getComputedStyle(label).alignItems,
      input: box(input),
      text: box(text),
    };
  });
  expect(layout.display).toBe("flex");
  expect(layout.align).toBe("center");
  expect(Math.abs((layout.input.top + layout.input.bottom) / 2 - (layout.text.top + layout.text.bottom) / 2)).toBeLessThanOrEqual(1);
  expect(layout.text.left).toBeGreaterThanOrEqual(layout.input.right - 1);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(1280);

  const openTarget = async (name) => {
    await page.getByRole("navigation").getByRole("link", { name: "Templates", exact: true }).click();
    await page.getByRole("link", { name, exact: true }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("heading", { name: "Edit template" })).toBeVisible();
    await dialog.getByRole("tab", { name: "Target", exact: true }).click();
    return dialog;
  };

  for (const name of ["Healthcheck", "Infrastruktur-Plan"]) {
    const dialog = await openTarget(name);
    await expect(dialog.getByText(vaultHint, { exact: true })).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(1280);
    await dialog.getByRole("button", { name: "Close" }).click();
    await expect(dialog).toHaveCount(0);
  }

  const ansible = await openTarget("Self-Heal");
  await expect(ansible.getByText(vaultHint, { exact: true })).toBeVisible();
  await expect(ansible.locator("#vault-search")).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(1280);
  await ansible.getByRole("button", { name: "Close" }).click();
  await expect(ansible).toHaveCount(0);

  const switched = await openTarget("Healthcheck");
  await switched.getByRole("tab", { name: "General", exact: true }).click();
  const tool = switched.locator('select[name="tool"]');
  await tool.selectOption("ansible");
  await switched.getByRole("tab", { name: "Target", exact: true }).click();
  await expect(switched.getByText(vaultHint, { exact: true })).toBeVisible();
  await expect(switched.locator("#vault-search")).toBeVisible();
  await switched.getByRole("tab", { name: "General", exact: true }).click();
  await tool.selectOption("shell");
  await switched.getByRole("tab", { name: "Target", exact: true }).click();
  await expect(switched.getByText(vaultHint, { exact: true })).toHaveCount(0);
  await switched.getByRole("button", { name: "Close" }).click();
  const discard = page.getByRole("dialog").filter({ has: page.getByRole("heading", { name: "Discard unsaved changes?" }) });
  await expect(discard).toBeVisible();
  await discard.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(switched).toHaveCount(0);
});

test("the template form starts with the tool select", async ({ page }) => {
  await signInEnglish(page);
  await page.goto("/#/templates?new=1");
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "New template" })).toBeVisible();
  const first = dialog.locator(":is(input, select, textarea):visible").first();
  await expect(first).toHaveAttribute("name", "tool");
});

test("a full prompt keeps four common inputs before Advanced", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const inventory = await post(page.request, "/api/v1/inventories", {
    headers,
    data: { name: `Full prompt hosts ${Date.now().toString(36)}`, body: "[web]\nweb-1\n" },
  });
  expect(inventory.status()).toBe(201);
  const row = await inventory.json();
  const created = await post(page.request, "/api/v1/templates", {
    headers,
    data: {
      name: `Full prompt ${suffix}`,
      tool: "ansible",
      entrypoint: "site.yml",
      inventory_id: row.id,
      no_environment: true,
      prompt_on_launch: true,
      prompt_fields: [],
      spec: { job_type: "run", tags: "ping", skip_tags: "slow", limit: "web" },
    },
  });
  expect(created.status()).toBe(201);
  const template = await created.json();

  await page.goto("/#/templates");
  const templateRow = page.locator("#template-table tbody tr").filter({ hasText: template.name }).first();
  await expect(templateRow).toBeVisible();
  await templateRow.getByRole("button", { name: "Launch", exact: true }).click();
  const dialog = page.locator("#launch-prompt");
  await expect(dialog).toBeVisible();
  const common = dialog.locator(':is(input:not([type=hidden]),select,textarea):visible');
  expect(await common.count()).toBeLessThanOrEqual(4);
  await expect(dialog.locator("#launch-advanced")).toBeVisible();
  await expect(dialog).not.toContainText(/Pille|pill/i);
  await dialog.locator("#launch-advanced summary").click();
  await expect(dialog.locator('textarea[name="extra_vars"]')).toBeVisible();
  await dialog.getByRole("button", { name: "Launch", exact: true }).click();
  await expect(page).toHaveURL(/#\/jobs\/[0-9a-f-]+$/);
});

test("a template can prompt for one field and keeps the other values", async ({ page }) => {
  test.setTimeout(60000);
  const suffix = `${test.info().project.name}-${Date.now()}`.replace(/\s+/g, "-");
  await signInEnglish(page);
  const template = await createPartialAnsibleTemplate(page, `Partial prompt ${suffix}`);

  await page.getByRole("navigation").getByRole("link", { name: "Templates", exact: true }).click();
  const row = page.locator("#template-table tbody tr").filter({ hasText: template.name }).first();
  await expect(row).toBeVisible();
  await row.getByRole("button", { name: "Launch", exact: true }).click();

  const dialog = page.locator("#launch-prompt");
  await expect(dialog).toBeVisible();
  await expect(dialog.locator('input[name="limit"]')).toHaveValue("web");
  await expect(dialog.locator('select[name="inventory_id"]')).toHaveCount(0);
  await expect(dialog.locator("[data-credential-field]")).toHaveCount(0);
  await expect(dialog.locator('textarea[name="extra_vars"]')).toHaveCount(0);
  await expect(dialog.locator('input[name="tags"]')).toHaveCount(0);
  await expect(dialog.locator('select[name="job_type"]')).toHaveCount(0);
  await dialog.locator('input[name="limit"]').fill("db");
  await dialog.getByRole("button", { name: "Launch", exact: true }).click();
  await expect(page).toHaveURL(/#\/jobs\/[0-9a-f-]+$/);

  await page.getByRole("button", { name: "Parameters", exact: true }).click();
  const parameters = page.locator("#panel-parameters");
  await expect(parameters).toContainText("Limit");
  await expect(parameters).toContainText("db");
  await expect(parameters).toContainText("ping");

  const headers = await teamHeaders(page);
  const stored = await (await page.request.get("/api/v1/templates", { headers })).json();
  const after = stored.find((item) => item.id === template.id);
  expect(after.prompt_on_launch).toBe(false);
  expect(after.prompt_fields).toEqual(["limit"]);
  expect(after.spec.limit).toBe("web");
  expect(after.spec.tags).toBe("ping");

  await page.goto(`/#/templates?edit=${template.id}`);
  const edit = page.getByRole("dialog");
  await expect(edit.getByRole("heading", { name: "Edit template" })).toBeVisible();
  const fieldBoxes = edit.locator('input[name="prompt_field"]');
  await expect(fieldBoxes).toHaveCount(8);
  await expect(edit.locator('input[name="prompt_field"][value="limit"]')).toBeChecked();
  await expect(edit.locator('input[name="prompt_field"][value="tags"]')).not.toBeChecked();
  const master = edit.locator('input[name="prompt_on_launch"]');
  await expect(master).not.toBeChecked();
  await master.check();
  for (const box of await fieldBoxes.all()) {
    await expect(box).toBeChecked();
    await expect(box).toBeEnabled();
  }
  const tags = edit.locator('input[name="prompt_field"][value="tags"]');
  await tags.uncheck();
  await expect(tags).not.toBeChecked();
  await expect(master).not.toBeChecked();
  await master.check();
  for (const box of await fieldBoxes.all()) {
    await expect(box).toBeChecked();
  }
  await edit.getByRole("button", { name: "Save", exact: true }).click();
  await expect(edit).toHaveCount(0);

  const saved = await (await page.request.get("/api/v1/templates", { headers })).json();
  const final = saved.find((item) => item.id === template.id);
  expect(final.prompt_on_launch).toBe(true);
  expect(final.prompt_fields).toEqual([]);
});

test("a weekly schedule needs a weekday and a positive end count", async ({ page }) => {
  await signInEnglish(page);
  await page.goto("/#/schedules?new=1");
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "New schedule" })).toBeVisible();
  await dialog.locator('[name="target_ref"]').selectOption({ index: 1 });
  await dialog.locator('[name="name"]').fill("Weekday guard");
  await dialog.locator('[name="frequency"]').selectOption("weekly");

  const weekdays = dialog.locator("#schedule-weekdays");
  const boxes = weekdays.locator('input[name="weekday"]');
  for (const box of await boxes.all()) await box.uncheck();
  await expect(weekdays).toHaveAttribute("aria-invalid", "true");
  await expect(weekdays.locator(".field-error")).toHaveText("Pick at least one weekday.");

  await boxes.first().check();
  await expect(weekdays).not.toHaveAttribute("aria-invalid", "true");
  await dialog.locator('[name="end_kind"]').selectOption("after");
  const count = dialog.locator('[name="end_count"]');
  await count.fill("-3");
  await expect(count).toHaveAttribute("aria-invalid", "true");
  await expect(dialog.locator("#schedule-count .field-error")).toHaveText("The count must be between 1 and 999.");

  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog).toBeVisible();
  await count.fill("5");
  await expect(count).not.toHaveAttribute("aria-invalid", "true");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".schedule-table tbody")).toContainText("Weekday guard");
});

test("a group with many children stays searchable and paged", async ({ page }) => {
  test.setTimeout(60000);
  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const children = Array.from({ length: 65 }, (_, index) => `child_${String(index).padStart(2, "0")}`);
  const others = Array.from({ length: 55 }, (_, index) => `other_${String(index).padStart(2, "0")}`);
  const groups = ["big", ...children, ...others];
  const body = `[all:children]\n${groups.join("\n")}\n\n[big:children]\n${children.join("\n")}\n`;
  const created = await post(page.request, "/api/v1/inventories", {
    headers,
    data: { name: `Many groups ${Date.now().toString(36)}`, body },
  });
  expect(created.status()).toBe(201);
  const inventory = await created.json();

  await page.goto(`/#/inventories/${inventory.id}?tab=groups`);
  await expect(page.getByRole("heading", { level: 1, name: inventory.name })).toBeVisible();
  await expect(page.locator("#group-search")).toBeVisible();
  await expect(page.locator("#group-pager")).toContainText("Page 1 of");
  const bigRow = page.locator(".inventory-groups-table tbody tr").filter({
    has: page.locator(`td:first-child a[href$="/groups/big"]`),
  });
  await expect(bigRow.locator("a.host-group-chip")).toHaveCount(2);
  await expect(bigRow.locator(".host-group-more")).toHaveText("+63");

  await page.locator("#group-search").fill("big");
  await expect.poll(() => page.locator(".inventory-groups-table tbody tr").count()).toBe(1);
  await expect(bigRow).toBeVisible();
  await expect(page.locator("#group-total")).toContainText("1 of 1 groups");

  await bigRow.locator(`td:first-child a[href$="/groups/big"]`).click();
  await expect(page.getByRole("heading", { name: "Child groups (65)", exact: true })).toBeVisible();
  await expect(page.locator("#child-group-search")).toBeVisible();
  await expect(page.locator("#child-group-total")).toContainText("50 of 65 child groups");
  await page.locator("#child-group-search").fill("child_64");
  await expect(page.locator("#child-group-table tbody tr")).toHaveCount(1);
  await expect(page.getByRole("link", { name: "child_64", exact: true })).toBeVisible();

  await page.goto(`/#/inventories/${inventory.id}/groups/all`);
  const allLink = page.getByRole("link", { name: "All 121 groups in the Groups tab", exact: true });
  await expect(allLink).toBeVisible();
  await expect(allLink).toHaveAttribute("href", `#/inventories/${inventory.id}?tab=groups`);
});

test("a host with many groups keeps two chips and a searchable group list", async ({ page }) => {
  test.setTimeout(60000);
  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const groups = [
    ...Array.from({ length: 26 }, (_, index) => `site_${String(index).padStart(2, "0")}`),
    ...Array.from({ length: 26 }, (_, index) => `env_${String(index).padStart(2, "0")}`),
    ...Array.from({ length: 26 }, (_, index) => `role_${String(index).padStart(2, "0")}`),
  ];
  const body = groups.map((group) => `[${group}]\nbig-host ansible_host=10.20.0.1\n`).join("");
  const created = await post(page.request, "/api/v1/inventories", {
    headers,
    data: { name: `Many groups ${Date.now().toString(36)}`, body },
  });
  expect(created.status()).toBe(201);
  const inventory = await created.json();

  await page.goto(`/#/inventories/${inventory.id}`);
  await expect(page.getByRole("heading", { level: 1, name: inventory.name })).toBeVisible();
  const row = page.getByRole("row", { name: /big-host/ });
  await expect(row).toBeVisible();
  await expect(row.locator("a.host-group-chip")).toHaveCount(2);
  const more = row.locator(".host-group-more");
  await expect(more).toHaveText("+76");
  const address = row.locator('td[data-label="Address"]');
  await expect(address).toHaveText("10.20.0.1");
  expect(await address.evaluate((cell) => getComputedStyle(cell).whiteSpace)).toBe("nowrap");
  for (const control of [row.locator("a.host-group-chip").first(), more]) {
    const box = await control.boundingBox();
    expect(box.width).toBeGreaterThanOrEqual(24);
    expect(box.height).toBeGreaterThanOrEqual(24);
  }

  await more.click();
  const dialog = page.locator("#host-groups-dialog");
  await expect(dialog.getByRole("heading", { name: "Groups of big-host", exact: true })).toBeVisible();
  await dialog.locator("#host-groups-search").fill("site_00");
  await expect(dialog.locator("[data-host-group-item]:visible")).toHaveCount(1);
  await expect(dialog.getByRole("link", { name: "site_00", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(more).toBeFocused();

  await more.click();
  await expect(dialog).toBeVisible();
  await dialog.locator("#host-groups-search").fill("site_00");
  await dialog.getByRole("link", { name: "site_00", exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/inventories/${inventory.id}/groups/site_00$`));
  const groupRow = page.getByRole("row", { name: /big-host/ });
  await expect(groupRow.locator("a.host-group-chip")).toHaveCount(2);
  await expect(groupRow.locator(".host-group-more")).toHaveText("+76");

  await page.goto(`/#/inventories/${inventory.id}/hosts/big-host`);
  await expect(page.getByRole("heading", { level: 1, name: "big-host" })).toBeVisible();
  const detail = page.locator("[data-host-group-detail]");
  await expect(detail).toBeVisible();
  await expect(detail.locator(".host-group-section h3")).toHaveCount(3);
  const filter = detail.locator("#host-group-filter");
  await expect(filter).toBeVisible();
  await filter.fill("env_07");
  await expect(detail.locator("[data-host-group-chip]:visible")).toHaveCount(1);
  await expect(detail.getByRole("link", { name: "env_07", exact: true })).toBeVisible();
  await expect(detail.locator("[data-host-group-section]:visible")).toHaveCount(1);
  await filter.fill("");
  await expect(detail.locator("[data-host-group-chip]:visible")).toHaveCount(78);
});

test("the group lists keep their layout at both widths and languages", async ({ page }) => {
  test.setTimeout(120000);
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  await page.setViewportSize({ width: 1280, height: 900 });
  await signInEnglish(page);
  const headers = await teamHeaders(page);
  const children = Array.from({ length: 65 }, (_, index) => `child_${String(index).padStart(2, "0")}`);
  const others = Array.from({ length: 55 }, (_, index) => `other_${String(index).padStart(2, "0")}`);
  const body = `[all:children]\n${["big", ...children, ...others].join("\n")}\n\n[big:children]\n${children.join("\n")}\n`;
  const created = await post(page.request, "/api/v1/inventories", {
    headers,
    data: { name: `Group layout ${Date.now().toString(36)}`, body },
  });
  expect(created.status()).toBe(201);
  const inventory = await created.json();
  const labels = {
    en: {
      groupSearch: "Search groups",
      childSearch: "Search child groups",
      dialog: "Child groups of big",
      childHeading: "Child groups (65)",
      page: "Page 1 of",
    },
    de: {
      groupSearch: "Gruppen durchsuchen",
      childSearch: "Untergruppen durchsuchen",
      dialog: "Untergruppen von big",
      childHeading: "Untergruppen (65)",
      page: "Seite 1 von",
    },
  };
  for (const [language, label] of Object.entries(labels)) {
    await page.evaluate((value) => localStorage.setItem("koreograf.lang", value), language);
    for (const viewport of [{ width: 1280, height: 900 }, { width: 390, height: 844 }]) {
      await page.setViewportSize(viewport);
      await page.goto(`/#/inventories/${inventory.id}?tab=groups`);
      await page.reload();
      await expect(page.getByRole("heading", { level: 1, name: inventory.name })).toBeVisible();
      await expect(page.locator("#group-search")).toHaveAttribute("aria-label", label.groupSearch);
      await expect(page.locator("#group-pager")).toContainText(label.page);
      const bigRow = page.locator(".inventory-groups-table tbody tr").filter({
        has: page.locator(`td:first-child a[href$="/groups/big"]`),
      });
      await expect(bigRow.locator("a.host-group-chip")).toHaveCount(2);
      const more = bigRow.locator(".host-group-more");
      await expect(more).toHaveText("+63");
      if (viewport.width < 500) {
        await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
        const box = await more.boundingBox();
        expect(box.width).toBeGreaterThanOrEqual(24);
        expect(box.height).toBeGreaterThanOrEqual(24);
      }
      await more.click();
      const dialog = page.locator("#group-children-dialog");
      await expect(dialog.getByRole("heading", { name: label.dialog, exact: true })).toBeVisible();
      await expect(dialog.locator("#group-children-search")).toHaveAccessibleName(label.childSearch);
      await dialog.locator("#group-children-search").fill("child_64");
      await expect(dialog.locator("[data-group-child-item]:visible")).toHaveCount(1);
      await expect(dialog.getByRole("link", { name: "child_64", exact: true })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dialog).toHaveCount(0);
      await bigRow.locator(`td:first-child a[href$="/groups/big"]`).click();
      await expect(page.getByRole("heading", { name: label.childHeading, exact: true })).toBeVisible();
      await expect(page.locator("#child-group-search")).toHaveAttribute("aria-label", label.childSearch);
      await expect(page.locator("#child-group-total")).toContainText("50");
      await expect(page.locator("#child-group-total")).toContainText("65");
      await expect(page.locator("#child-group-table tbody tr")).toHaveCount(50);
      if (viewport.width < 500) {
        const childTable = page.locator("#child-group-table");
        await expect.poll(() => childTable.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
      }
    }
  }
  expect(pageErrors).toEqual([]);
});
