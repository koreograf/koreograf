"use strict";

require("./test-dom.js").install();
const assert = require("node:assert/strict");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const load = (path) => import(pathToFileURL(join(__dirname, "..", "js", path)).href);

test("an invalid image reference is shown at the image field", async () => {
  document.body.innerHTML = `
    <div class="main">
      <form>
        <label class="field"><span>Image</span><input name="image" value="./execution-environment"></label>
      </form>
    </div>`;
  const { setCatalog } = await load("core/i18n.js");
  setCatalog("de", {
    image_is_not_a_reference: "Das Image muss eine OCI-Referenz sein.",
  });
  const { ERROR_FIELD } = await load("core/forms.js");
  assert.equal(ERROR_FIELD.image_is_not_a_reference, "image");
  const { handle } = await load("core/app.js");
  const error = new Error("image_is_not_a_reference");
  error.status = 400;
  error.vars = { field: "image" };
  handle(error);
  const image = document.querySelector('input[name="image"]');
  assert.ok(image, "the image field is missing");
  assert.equal(image.getAttribute("aria-invalid"), "true");
  const note = document.querySelector(".field-error");
  assert.ok(note, "the image field has no error note");
  assert.match(note.textContent, /OCI-Referenz/);
});
