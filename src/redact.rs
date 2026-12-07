use serde_json::{Map, Value};

pub(crate) const SECRET_PLACEHOLDER: &str = "[redacted]";

pub(crate) fn redact_extra_vars(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut out = Map::new();
            for (key, value) in fields {
                if secret_field(key) {
                    out.insert(key.clone(), Value::String(SECRET_PLACEHOLDER.into()));
                } else {
                    out.insert(key.clone(), redact_extra_vars(value));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_extra_vars).collect()),
        other => other.clone(),
    }
}

pub(crate) fn secret_field(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    if key.ends_with("_id") || key.ends_with("_ids") || key.ends_with("_name") {
        return false;
    }
    if key == "pass"
        || key.ends_with("_pass")
        || (key.starts_with("ansible_") && key.contains("pass"))
    {
        return true;
    }
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "passphrase",
        "authorization",
    ]
    .iter()
    .any(|marker| key.contains(marker))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "test modules use fixed fixture indices and long arrange blocks"
    )]
    use serde_json::json;

    use super::redact_extra_vars;

    #[test]
    fn secret_extra_var_keys_are_redacted_at_any_depth() {
        let vars = json!({
            "DB_PASSWORD": "hunter2",
            "client_secret": "secret-value",
            "api_token": "token-value",
            "plain": "visible",
            "nested": {"password": "nested-secret", "keep": "nested-value"},
            "items": [{"secret": "item-secret"}]
        });
        let redacted = redact_extra_vars(&vars);
        assert_eq!(redacted["DB_PASSWORD"], "[redacted]");
        assert_eq!(redacted["client_secret"], "[redacted]");
        assert_eq!(redacted["api_token"], "[redacted]");
        assert_eq!(redacted["plain"], "visible");
        assert_eq!(redacted["nested"]["password"], "[redacted]");
        assert_eq!(redacted["nested"]["keep"], "nested-value");
        assert_eq!(redacted["items"][0]["secret"], "[redacted]");
        let text = redacted.to_string();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("nested-secret"), "{text}");
        assert!(!text.contains("item-secret"), "{text}");
    }
}
