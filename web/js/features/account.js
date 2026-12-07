import * as appState from "../core/state.js";
import { api } from "../core/api.js";
import { confirmDialog } from "../core/dialog.js";
import { go, handle, markSaved, roleLabel, route, shell } from "../core/app.js";
import { esc, h, table } from "../core/dom.js";
import { authSourceLabel, emailLine, sourceLabel, tokenExpiryCell, tokenScopeCell, when } from "../core/format.js";
import { DISPLAY_NAME_MAX_LENGTH, PASSWORD_MIN_LENGTH, displayNameError, displayNameHint, passwordHint, showFieldError, submitOnce } from "../core/forms.js";
import { t } from "../core/i18n.js";
import { registerRoute } from "../core/router.js";

let revealToken = null;

export const SESSIONS_PER_PAGE = 10;

export function accountPayload(form) {
  const payload = {
    display_name: form.display_name.value,
    email: form.email.value,
  };
  if (form.password.value) {
    payload.password = form.password.value;
    payload.current_password = form.current_password.value;
  }
  return payload;
}

export function localAccountForm(me) {
  return `
    <form class="card form" id="account-form">
      <h2>${h("account")}</h2>
      <p class="small muted">${h("username")}: ${esc(me.username)} · ${esc(authSourceLabel(me.auth_source))}${me.is_admin ? ` · ${h("administrator")}` : ""}</p>
      <label class="field"><span>${h("display_name")}</span><input name="display_name" value="${esc(me.display_name)}" maxlength="${DISPLAY_NAME_MAX_LENGTH}" required>${displayNameHint()}</label>
      <label class="field"><span>${h("email")}</span><input name="email" type="email" value="${esc(me.email || "")}" autocomplete="email"></label>
      <label class="field"><span>${h("current_password")}</span><input name="current_password" type="password" autocomplete="current-password"></label>
      <label class="field"><span>${h("new_password")}</span><input name="password" type="password" minlength="${PASSWORD_MIN_LENGTH}" autocomplete="new-password" placeholder="${h("leave_empty_to_keep_the_password")}">${passwordHint()}</label>
      <button class="btn pill primary" type="submit">${h("save")}</button>
    </form>`;
}

export function deviceLabel(userAgent) {
  if (!userAgent) return t("unknown_device");
  const browser = [
    [/Edg\//, "Edge"],
    [/OPR\/|Opera/, "Opera"],
    [/Firefox\//, "Firefox"],
    [/HeadlessChrome\/|Chrome\//, "Chrome"],
    [/Safari\//, "Safari"],
    [/curl\//, "curl"],
  ].find(([pattern]) => pattern.test(userAgent));
  const system = [
    [/Windows/, "Windows"],
    [/Android/, "Android"],
    [/iPhone|iPad|iPod/, "iOS"],
    [/Mac OS X|Macintosh/, "macOS"],
    [/Linux/, "Linux"],
  ].find(([pattern]) => pattern.test(userAgent));
  const parts = [browser, system].filter(Boolean).map((match) => match[1]);
  if (parts.length) return parts.join(" · ");
  return userAgent.length > 48 ? `${userAgent.slice(0, 48)}…` : userAgent;
}

export function sessionRows(sessions) {
  return sessions.map((item) => {
    const marker = item.current ? ` <span class="pill">${h("current_session")}</span>` : "";
    const action = item.current
      ? ""
      : `<button class="btn compact danger" type="button" data-end-session="${esc(item.id)}">${h("end_session")}</button>`;
    const source = item.source ? `<div class="small muted">${esc(item.source)}</div>` : "";
    return `<tr>
      <td>${esc(deviceLabel(item.user_agent))}${source}</td>
      <td>${esc(when(item.created_at))}${marker}</td>
      <td class="small muted">${item.last_seen_at ? esc(when(item.last_seen_at)) : h("never")}</td>
      <td class="small muted">${esc(when(item.expires_at))}</td>
      <td class="actions">${action}</td>
    </tr>`;
  });
}

export function accountPage(hash = location.hash || "") {
  const params = new URLSearchParams((hash || "").split("?")[1] || "");
  return Math.max(1, Number(params.get("page")) || 1);
}

export function accountHash(page) {
  return page > 1 ? `#/account?page=${page}` : "#/account";
}

export function sessionsUrl(page, size = SESSIONS_PER_PAGE) {
  return `/api/v1/me/sessions?limit=${size}&offset=${(page - 1) * size}`;
}

export function sessionPage(data, page, size = SESSIONS_PER_PAGE) {
  const all = Array.isArray(data);
  const sessions = all ? data : data.sessions;
  return {
    sessions: all ? sessions.slice((page - 1) * size, page * size) : sessions,
    total: all ? sessions.length : data.total,
  };
}

export function sessionPager(page, total, size = SESSIONS_PER_PAGE) {
  const pages = Math.max(1, Math.ceil(Number(total) / size));
  if (pages <= 1) return "";
  return `<div class="row" id="session-pager" tabindex="-1">
      <button class="btn" type="button" data-session-page="${page - 1}"${page <= 1 ? " disabled" : ""}>${h("previous_page")}</button>
      <span class="small muted">${h("page_of_pages", { page, pages })}</span>
      <button class="btn" type="button" data-session-page="${page + 1}"${page >= pages ? " disabled" : ""}>${h("next_page")}</button>
    </div>`;
}

export { tokenExpiryCell, tokenScopeCell };

async function pageAccount() {
  const page = accountPage();
  appState.setMe(await api("GET", "/api/v1/me"));
  const listed = sessionPage(await api("GET", sessionsUrl(page)), page);
  const total = listed.total;
  const pages = Math.max(1, Math.ceil(Number(total) / SESSIONS_PER_PAGE));
  if (page > pages) {
    go(accountHash(pages));
    return;
  }
  const sessions = listed.sessions;
  const tokens = await api("GET", "/api/v1/me/tokens");
  const revealed = revealToken;
  revealToken = null;
  const rows = (appState.me.memberships || []).map((row) => {
    const org = row.organization_name || "—";
    return `<tr><td>${esc(org)}</td><td>${esc(row.team_name)}</td><td>${esc(roleLabel(row.role))}</td><td>${esc(sourceLabel(row.source))}</td></tr>`;
  });
  const tokenRows = tokens.map((item) => {
    const used = item.last_used_at ? esc(when(item.last_used_at)) : h("never");
    return `<tr>
      <td>${esc(item.name)}</td>
      <td class="mono">${esc(item.prefix)}</td>
      <td>${tokenScopeCell(item)}</td>
      <td class="small muted">${esc(when(item.created_at))}</td>
      <td>${tokenExpiryCell(item)}</td>
      <td class="small muted">${used}</td>
      <td class="actions"><button class="btn compact danger" type="button" data-revoke="${esc(item.id)}" data-name="${esc(item.name)}">${h("revoke")}</button></td>
    </tr>`;
  });
  const secret = revealed ? `
      <div class="banner good" role="status">
        <p>${h("api_tokens_hint")}</p>
        <p><code>${esc(revealed)}</code> <button class="btn compact" type="button" data-copy="${esc(revealed)}">${h("copy")}</button></p>
      </div>` : "";
  const local = appState.me.auth_source === "local";
  const identity = local ? localAccountForm(appState.me) : `
    <section class="card">
      <h2>${h("account")}</h2>
      <p class="small muted">${h("username")}: ${esc(appState.me.username)} · ${esc(authSourceLabel(appState.me.auth_source))}${appState.me.is_admin ? ` · ${h("administrator")}` : ""}</p>
      <p>${h("display_name")}: ${esc(appState.me.display_name)}</p>
      <p>${h("email")}: ${emailLine(appState.me.email)}</p>
      <p class="muted">${h("name_and_email_come_from_the_directory")}</p>
    </section>`;
  shell(t("my_account"), `
    <div class="stack">
      ${identity}
      <section class="card">
        <div class="spread">
          <h2>${h("sessions")}</h2>
          ${total > 1 ? `<button class="btn compact danger" type="button" data-end-other-sessions>${h("end_other_sessions")}</button>` : ""}
        </div>
        ${table([t("device"), t("created"), t("last_seen"), t("expires"), t("actions")], sessionRows(sessions))}
        ${sessionPager(page, total)}
      </section>
      <section class="card">
        <h2>${h("memberships")}</h2>
        ${table([t("organization"), t("team"), t("role"), t("source")], rows)}
      </section>
      <section class="card">
        <h2>${h("api_tokens")}</h2>
        ${secret}
        <form class="form" id="token-form">
          <label class="field required">
            <span>${h("name")}</span>
            <input name="name" required>
          </label>
          <label class="field">
            <span>${h("token_scope")}</span>
            <select class="fit" name="scope">
              <option value="write" selected>${h("token_scope_write")}</option>
              <option value="read">${h("token_scope_read")}</option>
            </select>
          </label>
          <label class="field">
            <span>${h("token_lifetime")}</span>
            <select class="fit" name="expires_in_days">
              <option value="30">${h("token_lifetime_30_days")}</option>
              <option value="90" selected>${h("token_lifetime_90_days")}</option>
              <option value="365">${h("token_lifetime_365_days")}</option>
              <option value="">${h("token_lifetime_never")}</option>
            </select>
          </label>
          <div><button class="btn pill primary" type="submit">${h("create_token")}</button></div>
        </form>
        ${table([t("name"), t("prefix"), t("token_scope"), t("created"), t("expires"), t("last_used"), t("actions")], tokenRows)}
      </section>
    </div>`);
  const form = document.querySelector("#account-form");
  if (form) {
    form.addEventListener("submit", async (event) => {
      event.preventDefault();
      const problem = displayNameError(form.display_name.value);
      if (problem) {
        showFieldError(form.display_name, t(problem));
        form.display_name.focus();
        return;
      }
      try {
        appState.setMe(await api("PUT", "/api/v1/me", accountPayload(form)));
        markSaved();
        route();
      } catch (error) { handle(error); }
    });
  }
  const tokenForm = document.querySelector("#token-form");
  if (tokenForm) {
    submitOnce(tokenForm, async () => {
      try {
        const days = tokenForm.expires_in_days.value;
        const payload = { name: tokenForm.name.value, scope: tokenForm.scope.value };
        payload.expires_in_days = days === "" ? null : Number(days);
        const created = await api("POST", "/api/v1/me/tokens", payload);
        revealToken = created.secret;
        await route();
        const copy = document.querySelector("[data-copy]");
        if (copy) copy.focus();
      } catch (error) { handle(error); }
    });
  }
  document.querySelectorAll("[data-copy]").forEach((button) => {
    button.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(button.dataset.copy);
        button.textContent = t("copied");
      } catch {}
    });
  });
  document.querySelectorAll("[data-session-page]").forEach((button) => {
    button.addEventListener("click", () => go(accountHash(Number(button.dataset.sessionPage))));
  });
  document.querySelectorAll("[data-end-session]").forEach((button) => {
    button.addEventListener("click", async () => {
      if (!(await confirmDialog({ title: t("end_session"), body: t("end_session_body"), confirmLabel: t("end_session"), danger: true }))) return;
      try {
        await api("DELETE", `/api/v1/me/sessions/${encodeURIComponent(button.dataset.endSession)}`);
        await route();
      } catch (error) { handle(error); }
    });
  });
  document.querySelectorAll("[data-end-other-sessions]").forEach((button) => {
    button.addEventListener("click", async () => {
      if (!(await confirmDialog({ title: t("end_other_sessions"), body: t("end_other_sessions_body"), confirmLabel: t("end_other_sessions"), danger: true }))) return;
      try {
        await api("DELETE", "/api/v1/me/sessions?others=1");
        await route();
      } catch (error) { handle(error); }
    });
  });
  document.querySelectorAll("[data-revoke]").forEach((button) => {
    button.addEventListener("click", async () => {
      if (!(await confirmDialog({ title: t("revoke"), body: t("delete_this_token", { name: button.dataset.name }), confirmLabel: t("revoke"), danger: true }))) return;
      try {
        await api("DELETE", `/api/v1/me/tokens/${encodeURIComponent(button.dataset.revoke)}`);
        await route();
      } catch (error) { handle(error); }
    });
  });
}

registerRoute("#/account", pageAccount);
