import { esc, h } from "./dom.js";
import { t } from "./i18n.js";

let focusTrigger = null;
let dialogSerial = 0;
let handle = () => {};
const modalStack = [];

export function configureDialogs(onError) {
  handle = onError;
}

document.addEventListener("click", (event) => {
  const target = event.target instanceof Element ? event.target.closest("a[href], button") : null;
  if (target) focusTrigger = target;
}, true);

export function focusOpener() {
  const active = document.activeElement;
  if (active && active !== document.body && active !== document.documentElement && !active.classList.contains("skip-link")) return active;
  return focusTrigger || document.getElementById("main");
}

export function focusReturn(node) {
  if (!node) return;
  if (document.contains(node)) {
    node.focus();
  } else if (node.getAttribute && node.getAttribute("href")) {
    const href = node.getAttribute("href");
    const match = [...document.querySelectorAll("a[href]")].find((item) => item.getAttribute("href") === href);
    if (match) match.focus();
  } else if (node.id) {
    const match = document.getElementById(node.id);
    if (match) match.focus();
  }
}

export function makeModal(overlay, close, opener = focusOpener()) {
  const dismiss = async () => {
    if (await close() === false) return;
    cleanup();
    focusReturn(opener);
    focusTrigger = null;
  };
  const card = overlay.querySelector(".overlay-card");
  const focusables = () => [...card.querySelectorAll("input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], button:not([disabled])")].filter((node) => node.offsetParent !== null);
  const initial = focusables().find((node) => node.matches("input, select, textarea")) || focusables()[0];
  if (initial) {
    initial.focus();
    window.setTimeout(() => {
      if (document.contains(overlay) && !overlay.contains(document.activeElement)) initial.focus();
    }, 0);
  }
  const onKeydown = (event) => {
    if (event.koreografModalHandled) return;
    if (modalStack[modalStack.length - 1] !== overlay) return;
    event.koreografModalHandled = true;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      dismiss();
      return;
    }
    if (event.key !== "Tab") return;
    const items = focusables();
    if (!items.length) return;
    const active = document.activeElement;
    const outside = !overlay.contains(active);
    if (event.shiftKey && (outside || active === items[0])) {
      event.preventDefault();
      items[items.length - 1].focus();
    } else if (!event.shiftKey && (outside || active === items[items.length - 1])) {
      event.preventDefault();
      items[0].focus();
    }
  };
  // A virtual keyboard shrinks the viewport and lifts the action bar while the
  // focused field keeps its old scroll position. Bring the field back above the
  // scrolling body's bottom edge instead of letting the bar cover it.
  const revealFocusedField = () => {
    const active = document.activeElement;
    if (!active || !overlay.contains(active) || !active.matches("input, select, textarea")) return;
    const body = overlay.querySelector(".dialog-body");
    if (!body || !body.contains(active)) return;
    const view = body.getBoundingClientRect();
    const field = active.getBoundingClientRect();
    const margin = 16;
    if (field.bottom > view.bottom - margin) {
      body.scrollTop += Math.ceil(field.bottom - view.bottom + margin);
    } else if (field.top < view.top + margin) {
      body.scrollTop -= Math.ceil(view.top - field.top + margin);
    }
  };
  const requestFrame = window.requestAnimationFrame
    ? window.requestAnimationFrame.bind(window)
    : (callback) => window.setTimeout(callback, 0);
  const cancelFrame = window.cancelAnimationFrame
    ? window.cancelAnimationFrame.bind(window)
    : (id) => window.clearTimeout(id);
  let revealFrame = 0;
  const onViewportChange = () => {
    if (modalStack[modalStack.length - 1] !== overlay) return;
    if (revealFrame) cancelFrame(revealFrame);
    revealFrame = requestFrame(() => {
      revealFrame = 0;
      if (overlay.isConnected) revealFocusedField();
    });
  };
  const cleanup = () => {
    const index = modalStack.lastIndexOf(overlay);
    if (index >= 0) modalStack.splice(index, 1);
    overlay.removeEventListener("keydown", onKeydown);
    document.removeEventListener("keydown", onKeydown, true);
    window.removeEventListener("resize", onViewportChange);
    if (window.visualViewport) window.visualViewport.removeEventListener("resize", onViewportChange);
    if (revealFrame) cancelFrame(revealFrame);
  };
  modalStack.push(overlay);
  overlay.addEventListener("keydown", onKeydown);
  document.addEventListener("keydown", onKeydown, true);
  window.addEventListener("resize", onViewportChange);
  if (window.visualViewport) window.visualViewport.addEventListener("resize", onViewportChange);
  return dismiss;
}

export function openDialog({ id, formId, title, body, submit, onSubmit, danger, form = Boolean(onSubmit), actions = true, wide = false, bodyClass = "", footer = "", tabs = "", opener, onClose, onError, cancelLabel = t("cancel"), safeFocus = false }) {
  const serial = ++dialogSerial;
  const titleId = `dialog-title-${serial}`;
  const shellTag = form ? "form" : "div";
  const overlay = document.createElement("div");
  overlay.className = tabs ? "overlay tabbed" : "overlay";
  if (id) overlay.id = id;
  overlay.innerHTML = `
    <div class="overlay-card dialog${wide ? " wide" : ""}${tabs ? " tabbed" : ""}" role="dialog" aria-modal="true" aria-labelledby="${titleId}">
      <div class="dialog-head">
        <h2 id="${titleId}">${esc(title)}</h2>
        <button class="btn ghost dialog-close" type="button" aria-label="${h("close")}">×</button>
      </div>
      ${tabs}
      <${shellTag} class="dialog-form">
        <div class="dialog-body${bodyClass ? ` ${bodyClass}` : ""}">${body}</div>
        ${footer ? `<div class="dialog-footer">${footer}</div>` : ""}
        ${actions ? `<div class="dialog-actions">
          <div class="dialog-danger">${danger || ""}</div>
          <div class="dialog-buttons">
            <button class="btn" type="button" data-dialog-cancel>${esc(cancelLabel)}</button>
            ${onSubmit ? `<button class="btn pill primary" type="submit">${esc(submit || t("save"))}</button>` : ""}
          </div>
        </div>` : ""}
      </${shellTag}>
    </div>`;
  document.body.appendChild(overlay);
  const card = overlay.querySelector(".overlay-card");
  const shell = overlay.querySelector(".dialog-form");
  if (formId && form) shell.id = formId;
  let dirty = false;
  shell.addEventListener("input", () => { dirty = true; });
  shell.addEventListener("change", () => { dirty = true; });
  const remove = () => {
    if (!overlay.isConnected) return true;
    if (onClose) onClose();
    overlay.remove();
    return true;
  };
  const requestClose = async () => {
    if (dirty && !(await discardDialog())) return false;
    return remove();
  };
  const dismiss = makeModal(overlay, requestClose, opener);
  overlay.querySelector(".dialog-close").addEventListener("click", dismiss);
  const cancel = overlay.querySelector("[data-dialog-cancel]");
  if (cancel) cancel.addEventListener("click", dismiss);
  if (safeFocus && cancel) cancel.focus();
  overlay.addEventListener("click", (event) => {
    if (event.target === overlay) dismiss();
  });
  if (onSubmit) {
    shell.addEventListener("submit", async (event) => {
      event.preventDefault();
      try {
        await onSubmit({ form: shell, close: () => { dirty = false; dismiss(); } });
      } catch (error) {
        handle(error);
        if (onError) onError(error);
      }
    });
  }
  return { overlay, card, form: shell, close: () => { dirty = false; dismiss(); }, clean: () => { dirty = false; }, dirty: () => dirty };
}

export function confirmDialog({ title = t("confirm"), body = "", confirmLabel = t("ok"), cancelLabel = t("cancel"), danger = false, safeFocus = danger } = {}) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    const dialog = openDialog({
      id: "confirm-dialog",
      title,
      body: body ? `<p>${esc(body)}</p>` : "",
      submit: confirmLabel,
      cancelLabel,
      safeFocus,
      onSubmit: ({ close }) => {
        finish(true);
        close();
      },
      onClose: () => finish(false),
    });
    const button = dialog.form.querySelector('button[type="submit"]');
    if (danger) {
      button.classList.remove("primary");
      button.classList.add("danger");
    }
    if (!safeFocus) button.focus();
  });
}

export function discardDialog() {
  return confirmDialog({
    title: t("discard_unsaved_changes"),
    confirmLabel: t("discard"),
    cancelLabel: t("keep_editing"),
    safeFocus: true,
  });
}
