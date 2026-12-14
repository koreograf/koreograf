import * as appState from "./state.js";
import { esc, h } from "./dom.js";
import { t } from "./i18n.js";

export const DISPLAY_NAME_MAX_LENGTH = 100;
export const PASSWORD_MIN_LENGTH = 8;

export function submitOnce(form, action) {
  const button = form.querySelector('button[type="submit"]');
  let pending = false;
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (pending) return;
    pending = true;
    if (button) {
      button.disabled = true;
      button.setAttribute("aria-busy", "true");
    }
    try {
      await action();
    } finally {
      pending = false;
      if (button) {
        button.disabled = false;
        button.removeAttribute("aria-busy");
      }
    }
  });
}

export function displayNameError(value) {
  const display = String(value ?? "").trim();
  if (!display) return "display_name_is_missing";
  if ([...display].length > DISPLAY_NAME_MAX_LENGTH) return "display_name_needs_at_most_100_characters";
  return "";
}

export function displayNameHint() {
  return `<span class="small muted">${h("display_name_at_most_characters", { count: DISPLAY_NAME_MAX_LENGTH })}</span>`;
}

export function passwordHint() {
  return `<span class="small muted">${h("password_at_least_characters", { count: PASSWORD_MIN_LENGTH })}</span>`;
}

export const FIELD_ALIAS = {
  extra_variables: "extra_vars",
  user: "username",
  become_user: "become_username",
  session_token: "security_token",
  subscription: "subscription_id",
  client: "client_id",
  vault_password: "password",
};

export const ERROR_FIELD = {
  name_is_missing_or_too_long: "name",
  that_name_is_already_used_in_this_team: "name",
  schedule_name_is_missing: "name",
  display_name_is_missing: "display_name",
  display_name_needs_at_most_100_characters: "display_name",
  email_is_invalid: "email",
  password_needs_at_least_8_characters: "password",
  current_password_is_wrong: "current_password",
  username_2_64_characters_a_z_0_9: "username",
  username_is_invalid: "username",
  that_username_is_already_used: "username",
  unknown_user_create_the_account_first: "username",
  role_is_viewer_operator_or_owner: "role",
  organization_is_missing: "organization_id",
  ssh_needs_a_key_or_a_password: "private_key",
  source_control_needs_a_key_or_a_password: "private_key",
  network_needs_a_username_or_a_password: "username",
  aws_needs_access_key: "access_key",
  aws_needs_secret_key: "secret_key",
  azure_needs_subscription_id: "subscription_id",
  azure_needs_client_id: "client_id",
  azure_needs_secret: "secret",
  azure_needs_tenant: "tenant",
  the_service_account_is_missing: "service_account",
  the_service_account_is_not_a_json_object: "service_account",
  vmware_needs_a_host: "host",
  openstack_needs_auth_url: "auth_url",
  openstack_needs_project: "project",
  the_registry_needs_a_host: "host",
  kubernetes_needs_a_host: "host",
  token_is_missing: "token",
  username_is_missing: "username",
  password_is_missing: "password",
  vault_needs_a_password: "password",
  the_vault_id_is_invalid: "vault_id",
  netbox_needs_a_token: "token",
  netbox_needs_an_address: "url",
  a_passphrase_needs_a_private_key: "passphrase",
  the_become_method_is_invalid: "become_method",
  the_env_credential_must_be_a_json_object: "env",
  display_name_is_missing: "display_name",
  display_name_needs_at_most_100_characters: "display_name",
  description_is_too_long: "description",
  limit_contains_an_invalid_character: "limit",
  forks_is_a_number_from_1_to_50: "forks",
  tool_is_ansible_opentofu_or_shell: "tool",
  image_is_not_a_reference: "image",
  project_is_missing: "project_id",
  execution_environment_is_missing: "environment_id",
  the_execution_environment_is_for_another_tool: "environment_id",
  the_execution_environment_is_not_visible_to_this: "environment_id",
  action_is_plan_or_apply: "action",
  ansible_needs_a_playbook_as_the_entry: "entrypoint",
  opentofu_needs_a_module_directory: "entrypoint",
  shell_needs_a_path_or_spec_script: "entrypoint",
  the_entry_path_must_be_relative_and_must: "entrypoint",
  extra_variables_must_be_a_json_object: "extra_vars",
  "template.vars_not_objects": "extra_vars",
  revision_may_contain_only_letters_digits_dot_slash: "revision",
  the_git_address_must_be_http_s_ssh: "source",
  the_git_address_contains_credentials: "credential_id",
  the_credential_is_not_a_source_control_credential: "credential_id",
  the_source_control_credential_is_disabled: "credential_id",
  source_is_path_or_git: "source_type",
  the_project_path_is_not_a_directory: "source",
  the_project_path_is_not_allowed: "source",
  path_projects_are_limited_to_administrators: "source",
  the_netbox_address_must_be_http_or_https: "credential_id",
  the_netbox_token_is_invalid: "credential_id",
  netbox_credential_has_the_wrong_kind: "credential_id",
  netbox_credential_is_required: "credential_id",
  netbox_endpoint_must_match_credential: "credential_id",
  netbox_token_needs_a_credential: "credential_id",
  path_is_missing: "path",
  the_file_is_not_an_inventory: "path",
  file_is_missing_from_the_project: "path",
  path_leaves_the_project: "path",
  path_is_not_a_file: "path",
  plugin_files_are_not_copied_as_text_add: "path",
  the_manual_source_is_empty: "body",
  inventory_ini_is_invalid: "body",
  inventory_yaml_is_invalid: "body",
  schedule_date_is_too_far_in_the_past: "start_date",
  schedule_time_does_not_exist: "start_time",
  schedule_end_date_is_invalid: "end_date",
  schedule_count_is_invalid: "end_count",
  schedule_end_is_invalid: "end_kind",
  schedule_needs_a_weekday: "weekday",
  email_address_is_invalid: "notify_recipients",
  notification_event_is_invalid: "notify_events",
  too_many_email_recipients: "notify_recipients",
};

export function fieldRoots() {
  const overlays = [...document.querySelectorAll(".overlay")].reverse();
  return overlays.length ? [...overlays, document] : [document];
}

export function fieldControl(name) {
  if (!name) return null;
  const candidates = [name, FIELD_ALIAS[name]].filter(Boolean);
  const roots = fieldRoots();
  for (const root of roots) {
    for (const candidate of candidates) {
      const found = root.querySelector(`.field [name="${CSS.escape(candidate)}"]`);
      if (found) return found;
    }
  }
  const label = t(name);
  for (const root of roots) {
    for (const field of root.querySelectorAll(".field")) {
      const span = [...field.querySelectorAll("span")].find((node) => !node.classList.contains("field-error") && !node.classList.contains("chip-error"));
      if (span && span.textContent.trim() === label) {
        const control = field.querySelector("input, select, textarea");
        if (control) return control;
      }
    }
  }
  return null;
}

let fieldErrorSerial = 0;
let invalidForm = null;

function descriptionIds(control) {
  return String(control.getAttribute("aria-describedby") || "").split(/\s+/).filter(Boolean);
}

function addDescription(control, id) {
  const ids = descriptionIds(control);
  if (ids.includes(id)) return;
  control.setAttribute("aria-describedby", [...ids, id].join(" "));
}

function removeDescription(control, id) {
  const ids = descriptionIds(control).filter((item) => item !== id);
  if (ids.length) control.setAttribute("aria-describedby", ids.join(" "));
  else control.removeAttribute("aria-describedby");
}

function attribute(control, name) {
  return control && control.getAttribute ? control.getAttribute(name) : null;
}

export function fieldRuleMessage(control) {
  if (!control) return t("this_field_needs_a_valid_value");
  const value = String(control.value ?? "");
  const type = String(attribute(control, "type") || "").toLowerCase();
  const required = control.required || attribute(control, "required") !== null || attribute(control, "aria-required") === "true";
  const filled = type === "checkbox" || type === "radio" ? control.checked : Boolean(value.trim());
  if (required && !filled) return t("this_field_is_required");
  const minLength = Number(attribute(control, "minlength"));
  if (minLength > 0 && [...value].length < minLength) {
    return t("this_field_needs_at_least_characters", { count: minLength });
  }
  const maxLength = Number(attribute(control, "maxlength"));
  if (maxLength > 0 && [...value].length > maxLength) {
    return t("this_field_needs_at_most_characters", { count: maxLength });
  }
  const min = attribute(control, "min");
  const max = attribute(control, "max");
  if ((type === "number" || type === "range") && value !== "" && !Number.isFinite(Number(value))) {
    return t("this_field_needs_a_whole_number");
  }
  if ((type === "number" || type === "range") && value !== "") {
    const numeric = Number(value);
    if (min !== null && numeric < Number(min)) return t("this_field_needs_at_least_value", { min });
    if (max !== null && numeric > Number(max)) return t("this_field_needs_at_most_value", { max });
  }
  if ((type === "date" || type === "time") && value !== "") {
    if (min !== null && value < min) return t("this_field_needs_at_least_value", { min });
    if (max !== null && value > max) return t("this_field_needs_at_most_value", { max });
  }
  if (type === "email" && value.trim()) {
    const parts = value.trim().split("@");
    if (parts.length !== 2 || !parts[0] || !parts[1]) return t("this_field_needs_a_valid_email");
  }
  if (type === "url" && value.trim()) {
    if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(value.trim())) return t("this_field_needs_a_valid_web_address");
  }
  if (attribute(control, "pattern") !== null) return t("this_field_has_an_unexpected_format");
  return t("this_field_needs_a_valid_value");
}

export function showFieldError(control, message) {
  const field = control && control.closest ? control.closest(".field") : null;
  if (!field) return false;
  let note = field.querySelector(".field-error");
  if (!note) {
    note = document.createElement("span");
    note.className = "field-error";
    note.setAttribute("aria-live", "polite");
    field.appendChild(note);
  }
  if (!note.id) note.id = `field-error-${++fieldErrorSerial}`;
  note.textContent = message;
  control.setAttribute("aria-invalid", "true");
  addDescription(control, note.id);
  return true;
}

export function clearControlError(control) {
  if (!control || !control.closest) return;
  const field = control.closest(".field");
  if (!field) return;
  const note = field.querySelector(".field-error");
  if (note) {
    if (note.id !== "entrypoint-error") note.textContent = "";
    if (note.id) removeDescription(control, note.id);
  }
  control.removeAttribute("aria-invalid");
}

function resetInvalidForm() {
  invalidForm = null;
  appState.setNotedInvalid(false);
}

document.addEventListener("submit", resetInvalidForm, true);

document.addEventListener("invalid", (event) => {
  const control = event.target;
  if (!control || !control.closest || !control.closest(".field")) return;
  const form = control.form || control.closest("form");
  if (form !== invalidForm) {
    invalidForm = form;
    appState.setNotedInvalid(false);
  }
  const existing = control.closest(".field").querySelector(".field-error");
  event.preventDefault();
  const message = existing && existing.textContent.trim() ? existing.textContent : fieldRuleMessage(control);
  showFieldError(control, message);
  if (!appState.notedInvalid) {
    appState.setNotedInvalid(true);
    control.focus();
  }
}, true);

document.addEventListener("input", (event) => {
  resetInvalidForm();
  clearControlError(event.target);
}, true);

export function jsonObject(text, label) {
  let value;
  try {
    value = JSON.parse(text.trim() || "{}");
  } catch {
    const error = new Error("field.not_json");
    error.vars = { field: label };
    throw error;
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    const error = new Error("field.not_object");
    error.vars = { field: label };
    throw error;
  }
  return value;
}

export function descriptionField(value) {
  return `<label class="field description-field"><span>${h("description")}</span><textarea name="description" maxlength="1000">${esc(value)}</textarea></label>`;
}

export function secretControl(name, label, widget, stored, required = false) {
  const clear = stored
    ? `<label class="field check"><input type="checkbox" data-clear="${esc(name)}" aria-label="${h("remove_field", { field: label })}"><span>${h("remove")}</span></label>`
    : "";
  return `<label class="field${required ? " required" : ""}"><span>${h(label)}</span>${widget}</label>${clear}`;
}

export function secretInput(name, label, type, stored, requirement = "") {
  const inputType = type || "text";
  const complete = inputType === "password" ? "new-password" : "off";
  const filled = stored ? ` value="********" data-stored-mask="1"` : "";
  const required = requirement ? ` aria-required="true"${requirement === "all" ? " required" : ""}` : "";
  return secretControl(name, label, `<input name="${name}" type="${inputType}" autocomplete="${complete}"${filled}${required}>`, stored, Boolean(requirement));
}
