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
        string_regex("(?s).{0,8}").expect("valid text regex"),
    ]
}

fn tricky() -> impl Strategy<Value = String> {
    vec(piece(), 0..6).prop_map(|parts| parts.concat())
}

proptest! {
    #[test]
    fn safe_relative_names_stay_inside_the_base_directory(value in tricky()) {
        if safe_relative(&value) {
            let path = Path::new(&value);
            prop_assert!(!value.is_empty());
            prop_assert!(!value.contains(['\\', '\0']));
            prop_assert!(!path.is_absolute());
            prop_assert!(path
                .components()
                .all(|part| matches!(part, Component::Normal(_))));
            let base = Path::new("/var/lib/koreograf/cache");
            let joined = base.join(path);
            prop_assert!(joined.starts_with(base));
            prop_assert!(joined.components().count() > base.components().count());
        }
    }

    #[test]
    fn safe_component_is_exactly_one_plain_file_name(value in tricky()) {
        if safe_component(&value) {
            prop_assert!(!value.is_empty());
            prop_assert_ne!(value.as_str(), ".");
            prop_assert_ne!(value.as_str(), "..");
            prop_assert!(!value.contains(['/', '\\', '\0']));
            let path = Path::new(&value);
            prop_assert_eq!(path.components().count(), 1);
            prop_assert!(matches!(path.components().next(), Some(Component::Normal(_))));
            prop_assert_eq!(path.file_name(), Some(std::ffi::OsStr::new(&value)));
            prop_assert!(safe_relative(&value));
        }
    }
}
