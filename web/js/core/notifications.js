import { esc, h } from "./dom.js";

export const NOTIFY_EVENTS = ["failed", "succeeded", "both"];

export function notifyEvent(value) {
  return NOTIFY_EVENTS.includes(value) ? value : "failed";
}

export function recipientsText(list) {
  return (Array.isArray(list) ? list : []).join("\n");
}

export function parseRecipients(text) {
  return String(text || "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

export function notificationFields(item = {}, configured = false, options = {}) {
  const disabled = options.readOnly ? " disabled" : "";
  const prefix = options.prefix || "";
  const event = notifyEvent(item.notify_events);
  const hint = configured
    ? ""
    : `<p class="banner warn">${h("smtp_not_configured_hint")}</p>`;
  const choices = NOTIFY_EVENTS
    .map((value) => `<option value="${value}"${event === value ? " selected" : ""}>${h(value)}</option>`)
    .join("");
  return `
    <div class="form-section notification-fields">
      <h2>${h("email_notifications")}</h2>
      ${hint}
      <label class="field"><span>${h("notification_recipients")}</span><textarea id="${esc(prefix)}notify-recipients" name="notify_recipients" rows="2" placeholder="ops@example.com" autocomplete="off" spellcheck="false"${disabled}>${esc(recipientsText(item.notify_recipients))}</textarea><span class="small muted">${h("email_recipient_hint")}</span></label>
      <label class="field"><span>${h("notification_events")}</span><select class="fit" id="${esc(prefix)}notify-events" name="notify_events"${disabled}>${choices}</select></label>
    </div>`;
}

export function notificationPayload(form) {
  const recipients = parseRecipients(form.notify_recipients ? form.notify_recipients.value : "");
  const event = form.notify_events ? form.notify_events.value : "failed";
  return { notify_recipients: recipients, notify_events: notifyEvent(event) };
}
