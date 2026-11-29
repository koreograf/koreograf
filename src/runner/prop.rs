use proptest::collection::vec;
use proptest::prelude::*;
use proptest::string::string_regex;

use super::*;

fn piece() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(".".to_string()),
        Just("..".to_string()),
        Just("/".to_string()),
        Just("\\".to_string()),
        Just("\0".to_string()),
        Just("-".to_string()),
        string_regex("(?s).{0,8}").expect("valid text regex"),
    ]
}

fn tricky() -> impl Strategy<Value = String> {
    vec(piece(), 0..10).prop_map(|parts| parts.concat())
}

fn secret() -> impl Strategy<Value = String> {
    string_regex("[A-Z]{8,16}").expect("valid secret regex")
}

fn secret_line() -> impl Strategy<Value = String> {
    (0u8..5, secret()).prop_map(|(kind, secret)| match kind {
        0 => format!("password={secret}"),
        1 => format!("Password= \"{secret}\""),
        2 => format!("token='{secret}'"),
        3 => format!("Authorization: Bearer {secret}"),
        _ => format!("https://user:{secret}@example.test/path"),
    })
}

proptest! {
    #[test]
    fn safe_cache_keys_are_short_plain_names(value in tricky()) {
        if safe_cache_key(&value) {
            prop_assert!(!value.is_empty());
            prop_assert!(value.len() <= 80);
            prop_assert!(!value.starts_with('-'));
            prop_assert!(value
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'));
            let path = Path::new(&value);
            prop_assert_eq!(path.components().count(), 1);
            prop_assert!(matches!(path.components().next(), Some(Component::Normal(_))));
        }
    }

    #[test]
    fn safe_manifest_names_are_one_plain_file_name(value in tricky()) {
        if safe_manifest_name(&value) {
            prop_assert!(!value.is_empty());
            prop_assert_ne!(value.as_str(), ".");
            prop_assert_ne!(value.as_str(), "..");
            prop_assert_ne!(value.as_str(), SECRET_MANIFEST);
            prop_assert!(!value.contains(['/', '\\', '\0']));
            prop_assert!(!value.contains(".."));
            let path = Path::new(&value);
            prop_assert_eq!(path.components().count(), 1);
            prop_assert!(matches!(path.components().next(), Some(Component::Normal(_))));
            prop_assert_eq!(path.file_name(), Some(std::ffi::OsStr::new(&value)));
        }
    }

    #[test]
    fn a_secret_assignment_never_survives_redaction(line in secret_line()) {
        let redacted = redact_secrets(&line);
        let secret = line
            .split(|ch: char| !ch.is_ascii_uppercase())
            .filter(|part| part.len() >= 8)
            .max_by_key(|part| part.len())
            .expect("generated secret");
        prop_assert!(!redacted.contains(secret), "{} -> {}", line, redacted);
        prop_assert!(redacted.contains("[redacted]"));
    }

    #[test]
    fn redaction_is_idempotent(text in string_regex("(?s).{0,160}").expect("valid text regex")) {
        let once = redact_secrets(&text);
        let twice = redact_secrets(&once);
        prop_assert_eq!(once, twice);
    }
}
