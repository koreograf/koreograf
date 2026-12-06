"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = () => import(pathToFileURL(join(__dirname, "..", "js", "core", "dialog.js")).href);
const tick = () => new Promise((resolve) => setImmediate(resolve));

test("the confirm dialog uses the shared overlay and resolves true on submit", async () => {
  const { confirmDialog } = await load();
  const answer = confirmDialog({ title: "Discard changes?", body: "The form is dirty.", confirmLabel: "Discard", danger: true });
  const overlay = document.querySelector("#confirm-dialog");
  assert.ok(overlay, "the confirmation has no overlay");
  assert.match(overlay.innerHTML, /Discard changes\?/);
  assert.match(overlay.innerHTML, /The form is dirty\./);
  const form = overlay.querySelector(".dialog-form");
  const button = form.querySelector('button[type="submit"]');
  assert.ok(button.classList.contains("danger"), "the confirm button is not a danger button");
  assert.equal(document.activeElement, form.querySelector("[data-dialog-cancel]"), "the safe action did not receive focus");
  form.dispatchEvent({ type: "submit", preventDefault() {} });
  assert.equal(await answer, true);
  await tick();
  assert.equal(document.querySelector("#confirm-dialog"), null, "the dialog did not close");
});

test("a non-danger confirm keeps the focus on the primary action", async () => {
  const { confirmDialog } = await load();
  const answer = confirmDialog({ title: "Relaunch?", confirmLabel: "Relaunch" });
  const overlay = document.querySelector("#confirm-dialog");
  const button = overlay.querySelector('button[type="submit"]');
  assert.equal(document.activeElement, button, "the primary action did not receive focus");
  overlay.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  assert.equal(await answer, false);
  await tick();
});

test("the discard dialog labels the safe action and focuses it", async () => {
  const i18n = await import(pathToFileURL(join(__dirname, "..", "js", "core", "i18n.js")).href);
  i18n.setCatalog("de", {
    discard: "Verwerfen",
    discard_unsaved_changes: "Nicht gespeicherte Änderungen verwerfen?",
    keep_editing: "Weiter bearbeiten",
  });
  try {
    const { discardDialog } = await load();
    const answer = discardDialog();
    const overlay = document.querySelector("#confirm-dialog");
    const safe = overlay.querySelector("[data-dialog-cancel]");
    assert.match(overlay.innerHTML, /Weiter bearbeiten/);
    assert.match(overlay.innerHTML, /Verwerfen/);
    const focused = document.activeElement === safe;
    overlay.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
    assert.equal(await answer, false);
    await tick();
    assert.equal(focused, true, "the safe action did not receive focus");
  } finally {
    i18n.setCatalog("de");
  }
});

test("closing the confirm dialog resolves false", async () => {
  const { confirmDialog } = await load();
  const answer = confirmDialog({ title: "Delete?", danger: true });
  const overlay = document.querySelector("#confirm-dialog");
  overlay.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  assert.equal(await answer, false);
  await tick();
  assert.equal(document.querySelector("#confirm-dialog"), null, "the dialog did not close");
});

test("the default title comes from the catalog", async () => {
  const { confirmDialog } = await load();
  const answer = confirmDialog();
  const overlay = document.querySelector("#confirm-dialog");
  assert.match(overlay.innerHTML, /confirm/);
  overlay.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  await answer;
});

test("closeOverlays removes every open dialog and resolves it false", async () => {
  const { closeOverlays, confirmDialog, openDialog } = await load();
  const answer = confirmDialog({ title: "One?" });
  openDialog({ id: "second-dialog", title: "Two", body: "" });
  assert.equal(document.querySelectorAll(".overlay").length, 2, "the test did not open two overlays");
  closeOverlays();
  assert.equal(document.querySelectorAll(".overlay").length, 0, "an overlay stayed open");
  assert.equal(await answer, false, "the closed confirmation did not resolve false");
  await tick();
  document.querySelectorAll(".overlay").forEach((overlay) => overlay.remove());
});
