"use strict";

const { expect, test } = require("@playwright/test");
const { post } = require("./api");
const { password, username } = require("./env");

const copy = {
  de: {
    signIn: "Anmelden",
    user: "Benutzername",
    pass: "Passwort",
    addConstructed: "+ Konstruiert",
    inputSearch: "Eingabe-Inventar hinzufügen",
    add: "Hinzufügen",
    limitSearch: "Host oder Gruppe für das Limit",
    addGroup: "Gruppe hinzufügen",
    groupName: "Gruppenname",
    memberSearch: "Host oder Gruppe für Gruppe 1",
    addMember: "Mitglied hinzufügen",
    form: "Formular",
    advanced: "Erweitert",
    create: "Anlegen",
  },
  en: {
    signIn: "Sign in",
    user: "Username",
    pass: "Password",
    addConstructed: "+ Constructed",
    inputSearch: "Add an input inventory",
    add: "Add",
    limitSearch: "Host or group for the limit",
    addGroup: "Add group",
    groupName: "Group name",
    memberSearch: "Host or group for group 1",
    addMember: "Add member",
    form: "Form",
    advanced: "Advanced",
    create: "Create",
  },
};

async function signIn(page, language) {
  await page.goto("/");
  if (language === "en") {
    await page.locator("[data-lang-button]").click();
    await page.getByRole("option", { name: /English/ }).click();
  }
  await page.getByLabel(copy[language].user).fill(username);
  await page.getByLabel(copy[language].pass).fill(password);
  await page.getByRole("button", { name: copy[language].signIn, exact: true }).click();
  await expect(page.getByRole("navigation")).toBeVisible();
}

async function teamHeaders(page) {
  const profile = await page.evaluate(async () => (await fetch("/api/v1/me")).json());
  return { "X-Team-Id": profile.teams[0].id };
}

function suffix() {
  return Date.now().toString(36);
}

async function createInput(page, headers, name, body) {
  const response = await post(page.request, "/api/v1/inventories", {
    headers,
    data: { name, body },
  });
  expect(response.status()).toBe(201);
  return response.json();
}

test("a constructed inventory is created with the form and the keyboard order", async ({ page }) => {
  await signIn(page, "de");
  const headers = await teamHeaders(page);
  const tag = suffix();
  const first = await createInput(page, headers, `Erste ${tag}`, "[web]\nweb-1\n");
  const second = await createInput(page, headers, `Zweite ${tag}`, "[web]\nweb-2\n");

  await page.goto("/#/inventories?new=1");
  await page.getByRole("button", { name: copy.de.addConstructed }).click();
  const dialog = page.locator("#inventory-dialog");
  const card = dialog.locator('[data-kind="constructed"]');
  await expect(card).toBeVisible();
  await dialog.locator('input[name="name"]').fill(`Formular ${tag}`);

  await card.getByLabel(copy.de.inputSearch).fill(first.name);
  await card.locator("[data-constructed-input-add]").click();
  await card.getByLabel(copy.de.inputSearch).fill(second.name);
  await card.locator("[data-constructed-input-add]").click();
  const chips = card.locator("[data-constructed-input]");
  await expect(chips).toHaveCount(2);
  await chips.first().focus();
  await page.keyboard.press("Alt+ArrowRight");
  await expect(chips.first()).toContainText(second.name);

  await page.keyboard.press("Escape");
  const discard = page.locator("#confirm-dialog");
  await expect(discard.getByText("Nicht gespeicherte Änderungen verwerfen?")).toBeVisible();
  await discard.getByRole("button", { name: "Weiter bearbeiten" }).click();
  await expect(card).toBeVisible();

  await card.getByLabel(copy.de.limitSearch).fill("web");
  await card.locator("[data-constructed-limit-add]").click();
  await card.locator("[data-constructed-group-add]").click();
  await card.locator("[data-group-name]").fill("web_only");
  await card.getByLabel(copy.de.memberSearch).fill("host:web-1");
  await card.locator("[data-group-member-add]").click();

  const preview = card.locator("[data-constructed-preview]");
  await expect(preview).toContainText("2 Hosts");
  await expect(preview).toContainText("web_only");
  await card.locator("[data-constructed-limit-manual]").fill("web-2");
  await expect(preview).toContainText("1 Hosts");
  await dialog.getByRole("button", { name: copy.de.create, exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: `Formular ${tag}` })).toBeVisible();

  const listed = await (await page.request.get("/api/v1/inventories", { headers })).json();
  const saved = listed.find((item) => item.name === `Formular ${tag}`);
  expect(saved).toBeTruthy();
  const stored = await page.request.get(`/api/v1/inventories/${saved.id}`, { headers });
  const detail = await stored.json();
  expect(detail.input_ids).toEqual([second.id, first.id]);
  expect(detail.body).toContain("web_only");
  expect(detail.body).toContain("inventory_hostname in");
  expect(detail.body).toContain("limit: web-2");
});

test("the constructed form fits 1280 and 390 px in German and English", async ({ page }) => {
  await signIn(page, "de");
  for (const language of ["de", "en"]) {
    await page.setViewportSize({ width: 1280, height: 900 });
    if (language === "en") {
      await page.goto("/#/inventories");
      await page.locator("[data-lang-button]").click();
      await page.getByRole("option", { name: /English/ }).click();
    }
    for (const width of [1280, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.goto("/#/inventories?new=1");
      await page.getByRole("button", { name: copy[language].addConstructed }).click();
      const card = page.locator('[data-kind="constructed"]');
      await expect(card).toBeVisible();
      await expect(card.getByLabel(copy[language].inputSearch)).toBeVisible();
      await expect(card.getByRole("tab", { name: copy[language].form })).toBeVisible();
      await expect(card).toContainText(copy[language].limitSearch);
      const overflow = await card.evaluate((node) => node.scrollWidth - node.clientWidth);
      expect(overflow).toBeLessThanOrEqual(1);
      await card.getByRole("tab", { name: copy[language].advanced }).click();
      await expect(card.locator("textarea[name=body]")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(card).toHaveCount(0);
    }
  }
});
