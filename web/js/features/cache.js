import { api } from "../core/api.js";
import { can, deny, handle, markSaved, needTeam, route, shell } from "../core/app.js";
import { confirmDialog } from "../core/dialog.js";
import { esc, h, table } from "../core/dom.js";
import { bytes, when } from "../core/format.js";
import { t } from "../core/i18n.js";
import { registerRoute } from "../core/router.js";

export function cacheKindLabel(kind) {
  const key = {
    collection: "cache_kind_collection",
    role: "cache_kind_role",
    provider: "cache_kind_provider",
  }[kind];
  return key ? t(key) : kind;
}

export function cacheVersion(item) {
  const parts = [item && item.version, item && item.commit].filter(Boolean);
  return parts.length ? parts.join(" · ") : "—";
}

export function cacheEntryName(item) {
  const version = cacheVersion(item);
  const suffix = version === "—" ? "" : ` ${version}`;
  return `${(item && item.name) || ""}${suffix}`.trim();
}

export function cacheEntryUrl(path) {
  const parts = String(path || "").split("/").filter(Boolean);
  return `/api/v1/cache/entries/${parts.map(encodeURIComponent).join("/")}`;
}

export function confirmClearCache() {
  return confirmDialog({
    title: t("clear_cache"),
    body: t("clear_cache_confirmation"),
    confirmLabel: t("clear_cache"),
    danger: true,
  });
}

export function confirmDeleteCacheEntry(item) {
  return confirmDialog({
    title: t("delete"),
    body: t("delete_this_cache_entry", { name: cacheEntryName(item) }),
    confirmLabel: t("delete"),
    danger: true,
  });
}

export function cacheEntriesHtml(data) {
  const entries = Array.isArray(data && data.entries) ? data.entries : [];
  const rows = entries.map((item) => `<tr>
    <td class="cell-name" title="${esc(item.path || item.name || "")}"><span>${esc(item.name || "")}</span><div class="small muted mono">${esc(item.path || "")}</div></td>
    <td>${esc(cacheKindLabel(item.kind))}</td>
    <td>${esc(cacheVersion(item))}</td>
    <td class="num">${esc(bytes(item.size))}</td>
    <td class="small muted">${esc(when(item.modified_at))}</td>
    <td class="actions"><button class="btn compact danger" type="button" data-cache-delete="${esc(item.path || "")}" data-cache-name="${esc(cacheEntryName(item))}">${h("delete")}</button></td>
  </tr>`);
  const note = h((data && data.note) || "the_cache_holds_dependencies_and_keeps_the_opentofu_state");
  const refreshing = data && data.refreshing
    ? `<p class="banner warn" data-cache-refreshing role="status">${h("cache_refreshing")}</p>`
    : "";
  return `<div class="stack">
    <section class="card" data-cache-summary>
      <div class="spread">
        <div><h2>${h("dependency_cache")}</h2><p class="small muted">${note}</p></div>
        <button class="btn danger" type="button" data-cache-clear>${h("clear_cache")}</button>
      </div>
    </section>
    ${refreshing}
    <section class="card" data-cache-entries>
      <h2>${h("cache_entries")}</h2>
      ${table([t("name"), t("type"), t("version"), t("size"), t("cache_changed"), ""], rows)}
    </section>
  </div>`;
}

async function clearCache(button) {
  if (!(await confirmClearCache())) return;
  button.disabled = true;
  button.setAttribute("aria-busy", "true");
  button.textContent = t("clearing_cache");
  try {
    await api("DELETE", "/api/v1/cache");
    markSaved();
    await route();
  } catch (error) {
    button.disabled = false;
    button.removeAttribute("aria-busy");
    button.textContent = t("clear_cache");
    handle(error);
  }
}

function bindCache(root, entries) {
  const clear = root.querySelector("[data-cache-clear]");
  if (clear) clear.addEventListener("click", () => clearCache(clear));
  root.querySelectorAll("[data-cache-delete]").forEach((button) => {
    button.addEventListener("click", async () => {
      if (button.disabled) return;
      const item = entries.find((entry) => entry.path === button.dataset.cacheDelete) || {
        name: button.dataset.cacheName || "",
        path: button.dataset.cacheDelete || "",
      };
      if (!(await confirmDeleteCacheEntry(item))) return;
      button.disabled = true;
      button.setAttribute("aria-busy", "true");
      try {
        await api("DELETE", cacheEntryUrl(item.path));
        markSaved();
        await route();
      } catch (error) {
        button.disabled = false;
        button.removeAttribute("aria-busy");
        handle(error);
      }
    });
  });
}

function scheduleRefresh(attempt = 0) {
  if (attempt >= 10) return;
  const hash = location.hash;
  const timer = window.setTimeout(async () => {
    const page = document.querySelector("[data-cache-page]");
    if (location.hash !== hash || !page) return;
    try {
      const data = await api("GET", "/api/v1/cache/entries");
      if (location.hash !== hash) return;
      const current = document.querySelector("[data-cache-page]");
      if (!current) return;
      current.innerHTML = cacheEntriesHtml(data);
      bindCache(current, Array.isArray(data && data.entries) ? data.entries : []);
      if (data && data.refreshing) scheduleRefresh(attempt + 1);
    } catch (error) {
      handle(error);
    }
  }, 1200);
  if (timer && typeof timer.unref === "function") timer.unref();
}

async function pageCache() {
  if (!needTeam()) return;
  if (!can("owner")) {
    deny("dependency_cache", "owner");
    return;
  }
  const data = await api("GET", "/api/v1/cache/entries");
  shell(t("dependency_cache"), `<div data-cache-page>${cacheEntriesHtml(data)}</div>`);
  const root = document.querySelector("[data-cache-page]");
  if (root) bindCache(root, Array.isArray(data && data.entries) ? data.entries : []);
  if (data && data.refreshing) scheduleRefresh();
}

registerRoute("#/cache", pageCache);
