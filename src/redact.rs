use serde_json::{Map, Value};

pub(crate) const SECRET_PLACEHOLDER: &str = "[redacted]";

enum RedactTask<'a> {
    Visit(&'a Value),
    Constant(Value),
    Array(usize),
    Object(Vec<String>),
}

pub(crate) fn redact_extra_vars(value: &Value) -> Value {
    let mut tasks = vec![RedactTask::Visit(value)];
    let mut out = Vec::new();
    while let Some(task) = tasks.pop() {
        match task {
            RedactTask::Visit(Value::Object(fields)) => {
                tasks.push(RedactTask::Object(fields.keys().cloned().collect()));
                for (key, child) in fields.iter().rev() {
                    if secret_field(key) {
                        tasks.push(RedactTask::Constant(Value::String(
                            SECRET_PLACEHOLDER.into(),
                        )));
                    } else {
                        tasks.push(RedactTask::Visit(child));
                    }
                }
            }
            RedactTask::Visit(Value::Array(items)) => {
                tasks.push(RedactTask::Array(items.len()));
                for item in items.iter().rev() {
                    tasks.push(RedactTask::Visit(item));
                }
            }
            RedactTask::Visit(other) => out.push(other.clone()),
            RedactTask::Constant(value) => out.push(value),
            RedactTask::Array(len) => {
                let start = out.len().saturating_sub(len);
                let items = out.split_off(start);
                out.push(Value::Array(items));
            }
            RedactTask::Object(keys) => {
                let start = out.len().saturating_sub(keys.len());
                let values = out.split_off(start);
                let mut map = Map::new();
                for (key, value) in keys.into_iter().zip(values) {
                    map.insert(key, value);
                }
                out.push(Value::Object(map));
            }
        }
    }
    out.pop().unwrap_or(Value::Null)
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
