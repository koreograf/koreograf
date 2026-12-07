import { t } from "./i18n.js";

export const CREDENTIAL_KINDS = [
  ["ssh", "machine_ssh", "a_key_or_a_password_or_both"],
  ["vault", "ansible_vault", ""],
  ["scm", "source_control", "source_control_credential_hint"],
  ["net", "network", ""],
  ["aws", "amazon_web_services", ""],
  ["azure", "microsoft_azure", ""],
  ["gce", "google_compute_engine", ""],
  ["vmware", "vmware_vcenter", ""],
  ["openstack", "openstack", "empty_sets_the_domain_to_default"],
  ["registry", "container_registry", "the_job_sees_the_host_username_and_password"],
  ["github", "github_token", ""],
  ["gitlab", "gitlab_token", ""],
  ["galaxy", "ansible_galaxy", "empty_keeps_https_galaxy_ansible_com"],
  ["kubernetes", "kubernetes", ""],
  ["insights", "red_hat_insights", ""],
  ["env", "environment_variables", ""],
  ["netbox", "netbox", "netbox_credential_address_hint"],
];

export const CREDENTIAL_REQUIRED = {
  ssh: { oneOf: [{ fields: ["private_key", "password"], message: "private_key_or_password_is_required" }] },
  vault: { fields: ["password"] },
  scm: { oneOf: [{ fields: ["private_key", "password"], message: "private_key_or_password_is_required" }] },
  net: { oneOf: [{ fields: ["username", "password"], message: "user_or_password_is_required" }] },
  aws: { fields: ["access_key", "secret_key"] },
  azure: { fields: ["subscription_id", "client_id", "secret", "tenant"] },
  gce: { fields: ["service_account"] },
  vmware: { fields: ["host", "username", "password"] },
  openstack: { fields: ["auth_url", "username", "password", "project"] },
  registry: { fields: ["host", "username", "password"] },
  github: { fields: ["token"] },
  gitlab: { fields: ["token"] },
  galaxy: { fields: ["token"] },
  kubernetes: { fields: ["host", "token"] },
  insights: { fields: ["username", "password"] },
  netbox: { fields: ["url", "token"] },
};

export function credentialRequiredFields(kind) {
  const rules = CREDENTIAL_REQUIRED[kind] || {};
  return [...(rules.fields || []), ...(rules.oneOf || []).flatMap((group) => group.fields)];
}

export function credentialRequiredGroups(kind) {
  return (CREDENTIAL_REQUIRED[kind] || {}).oneOf || [];
}

export function credentialRequirement(kind, name) {
  const rules = CREDENTIAL_REQUIRED[kind] || {};
  if ((rules.fields || []).includes(name)) return "all";
  if ((rules.oneOf || []).some((group) => group.fields.includes(name))) return "one";
  return "";
}

export function credentialMissingFields(kind, secret, skip = []) {
  const skipped = new Set(skip);
  const values = secret || {};
  const filled = (name) => {
    const value = values[name];
    if (typeof value === "boolean") return value;
    return value != null && String(value).trim() !== "";
  };
  const rules = CREDENTIAL_REQUIRED[kind] || {};
  const missing = (rules.fields || []).filter((name) => !skipped.has(name) && !filled(name));
  (rules.oneOf || []).forEach((group) => {
    if (group.fields.some((name) => skipped.has(name))) return;
    if (!group.fields.some(filled)) missing.push(...group.fields);
  });
  return missing;
}

export function credentialKindLabel(kind) {
  const row = CREDENTIAL_KINDS.find((item) => item[0] === kind);
  return row ? t(row[1]) : kind;
}
