#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test modules use fixed fixture indices and long arrange blocks"
)]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::prelude::*;
use proptest::string::string_regex;

use super::service::{
    escape_filter, escape_rdn_value, group_keys, group_matches, normalize_dn, parse_rdns,
};
use super::*;
use crate::backend::Backend;
use crate::config::DatabaseConfig;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};

fn text(max: usize) -> impl Strategy<Value = String> {
    string_regex(&format!("(?s).{{0,{max}}}")).expect("valid text regex")
}

fn edge_text() -> impl Strategy<Value = String> {
    prop_oneof![
        2 => Just(String::new()),
        1 => Just("\0".to_string()),
        1 => Just("*()\\".to_string()),
        1 => Just(" * ( ) \\ ".to_string()),
        1 => Just("\\20".to_string()),
        1 => Just("# leading hash".to_string()),
        1 => Just("trailing space ".to_string()),
        1 => Just(" leading space".to_string()),
        1 => Just("a,b+c=d".to_string()),
        1 => Just("\"quoted\"".to_string()),
        1 => Just("é日🙂".to_string()),
        1 => Just("line\nbreak\ttab".to_string()),
        4 => text(40),
    ]
}

fn dn_value() -> impl Strategy<Value = String> {
    prop_oneof![
        1 => Just(" leading".to_string()),
        1 => Just("trailing ".to_string()),
        1 => Just(" both ".to_string()),
        1 => Just("#hash".to_string()),
        1 => Just("a,b+c=d".to_string()),
        1 => Just("\"quoted\"".to_string()),
        1 => Just("\\".to_string()),
        1 => Just(" line\nbreak ".to_string()),
        1 => Just("é日🙂".to_string()),
        4 => string_regex("[A-Za-z0-9 .#+,=\\\"]{0,30}").expect("valid dn regex"),
    ]
}

fn decode_filter(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn role() -> impl Strategy<Value = Option<Role>> {
    prop_oneof![
        Just(None),
        Just(Some(Role::Viewer)),
        Just(Some(Role::Operator)),
        Just(Some(Role::Owner)),
    ]
}

fn any_role() -> impl Strategy<Value = Role> {
    prop_oneof![Just(Role::Viewer), Just(Role::Operator), Just(Role::Owner),]
}

fn temp_backend(label: &str) -> (Box<dyn Backend>, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-{label}-{nanos}"));
    std::fs::create_dir_all(&dir).expect("temp directory");
    let store = crate::backend::open(&DatabaseConfig::Sqlite, &dir).expect("database");
    (store, dir)
}

fn cleanup(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, max_shrink_iters: 64, ..ProptestConfig::default() })]

    #[test]
    fn an_escaped_filter_value_has_no_syntax_and_decodes_back(value in edge_text()) {
        let escaped = escape_filter(&value);
        for ch in ['*', '(', ')', '\0'] {
            prop_assert!(!escaped.contains(ch), "{:?} contains {:?}", escaped, ch);
        }
        let decoded = decode_filter(&escaped);
        prop_assert_eq!(decoded.as_deref(), Some(value.as_str()));
    }

    #[test]
    fn an_escaped_rdn_value_parses_back_to_the_same_value(value in dn_value()) {
        let dn = format!("CN={}", escape_rdn_value(&value));
        let rdns = parse_rdns(&dn);
        prop_assert_eq!(rdns.len(), 1, "{:?}", dn);
        prop_assert_eq!(rdns[0].len(), 1, "{:?}", dn);
        prop_assert_eq!(&rdns[0][0].type_name, "CN");
        prop_assert_eq!(&rdns[0][0].value, &value, "{:?}", dn);
    }

    #[test]
    fn normalize_dn_is_idempotent(value in edge_text()) {
        let once = normalize_dn(&value);
        prop_assert_eq!(normalize_dn(&once), once);
    }

    #[test]
    fn a_dn_normalizes_through_case_spaces_and_hex_escapes(
        components in proptest::collection::vec(dn_value(), 1..4),
    ) {
        let canonical = components
            .iter()
            .map(|value| format!("CN={}", escape_rdn_value(value)))
            .collect::<Vec<_>>()
            .join(",");
        let lower = components
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let value = if index % 2 == 0 {
                    value.to_ascii_uppercase()
                } else {
                    value.clone()
                };
                format!("cn={}", escape_rdn_value(&value))
            })
            .collect::<Vec<_>>()
            .join(" , ");
        let escaped = components
            .iter()
            .map(|value| {
                let value = value
                    .bytes()
                    .map(|byte| format!("\\{byte:02x}"))
                    .collect::<String>();
                format!("cn={value}")
            })
            .collect::<Vec<_>>()
            .join(",");
        let expected = normalize_dn(&canonical);
        prop_assert!(!expected.is_empty());
        prop_assert_eq!(normalize_dn(&lower), expected.clone());
        prop_assert_eq!(normalize_dn(&escaped), expected);
    }

    #[test]
    fn a_configured_group_dn_matches_any_ascii_case_of_the_directory_dn(
        first in string_regex("[A-Za-z0-9._-]{1,20}").expect("first value"),
        second in string_regex("[A-Za-z0-9._-]{1,20}").expect("second value"),
    ) {
        let directory = format!(
            "CN={},OU={},DC=Example,DC=Com",
            escape_rdn_value(&first),
            escape_rdn_value(&second)
        );
        let keys = group_keys(std::slice::from_ref(&directory));
        let flipped = directory
            .chars()
            .map(|ch| {
                if ch.is_ascii_lowercase() {
                    ch.to_ascii_uppercase()
                } else {
                    ch.to_ascii_lowercase()
                }
            })
            .collect::<String>();
        prop_assert!(group_matches(&keys, &directory));
        prop_assert!(group_matches(&keys, &flipped));
        prop_assert!(group_matches(&keys, &first.to_ascii_uppercase()));
    }
}

#[test]
fn authorize_grants_exactly_a_high_enough_role_or_admin() {
    let (store, dir) = temp_backend("prop-authorize");
    let counter = AtomicUsize::new(0);
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 256,
        max_shrink_iters: 64,
        ..ProptestConfig::default()
    });
    runner
        .run(
            &(role(), role(), any::<bool>(), any_role()),
            |(member, other_team, is_admin, min)| {
                let unique = counter.fetch_add(1, Ordering::Relaxed);
                let user_id = format!("user-{unique}");
                let team_id = format!("team-{unique}");
                let other_id = format!("other-{unique}");
                let user = AuthUser {
                    id: user_id.clone(),
                    username: format!("name-{unique}"),
                    display_name: "Property".into(),
                    auth_source: "local".into(),
                    email: None,
                    is_admin,
                };
                store
                    .insert_user(
                        &user_id,
                        &user.username,
                        &user.display_name,
                        None,
                        "local",
                        is_admin,
                    )
                    .expect("user");
                store
                    .insert_team(&team_id, "org", &format!("Team {unique}"), "", None)
                    .expect("team");
                if let Some(role) = member {
                    store
                        .upsert_membership(&team_id, &user_id, role.as_str(), "manual")
                        .expect("membership");
                }
                if let Some(role) = other_team {
                    store
                        .insert_team(&other_id, "org", &format!("Other {unique}"), "", None)
                        .expect("other team");
                    store
                        .upsert_membership(&other_id, &user_id, role.as_str(), "manual")
                        .expect("other membership");
                }
                let allowed = is_admin || member.is_some_and(|role| role >= min);
                let result = authorize(&*store, &user, &team_id, min);
                prop_assert_eq!(result.is_ok(), allowed, "{:?}", result.err());
                Ok(())
            },
        )
        .expect("authorize follows the role order");
    drop(store);
    cleanup(&dir);
}

#[test]
fn an_escaped_filter_round_trips_the_fixed_injection() {
    assert_eq!(escape_filter("a)(uid=*"), r"a\29\28uid=\2a");
    assert_eq!(
        decode_filter(r"a\29\28uid=\2a").as_deref(),
        Some("a)(uid=*")
    );
}
