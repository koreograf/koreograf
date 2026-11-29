use axum::http::{HeaderMap, HeaderValue};
use proptest::prelude::*;
use proptest::string::string_regex;

use super::{
    blank, is_bidi_control, is_invisible_character, is_visible_character, require_description,
    require_name, team_header,
};
use crate::error::ApiError;

fn text(max: usize) -> impl Strategy<Value = String> {
    string_regex(&format!("(?s).{{0,{max}}}")).expect("valid text regex")
}

fn edge_text() -> impl Strategy<Value = String> {
    prop_oneof![
        1 => Just("\u{feff}".to_string()),
        1 => Just("\u{200b}".to_string()),
        1 => Just("\u{202e}".to_string()),
        1 => Just("\0".to_string()),
        1 => Just("name\u{feff}".to_string()),
        1 => Just("\u{feff}name".to_string()),
        1 => Just("a\u{202e}b".to_string()),
        1 => Just("é".repeat(120)),
        1 => Just("é".repeat(121)),
        4 => text(200),
    ]
}

fn edge_description() -> impl Strategy<Value = String> {
    prop_oneof![
        1 => Just("é".repeat(1000)),
        1 => Just("é".repeat(1001)),
        1 => Just("a".repeat(1000)),
        1 => Just("a".repeat(1001)),
        1 => Just(format!("{}\u{202e}", "a".repeat(999))),
        1 => Just("\u{feff}".to_string()),
        4 => text(1200),
    ]
}

fn bad_key(err: &ApiError, allowed: &[&str]) -> bool {
    match err {
        ApiError::BadRequest(message) => allowed.contains(&message.key.as_str()),
        _ => false,
    }
}

fn header_text() -> impl Strategy<Value = String> {
    string_regex("[ -~]{0,40}").expect("valid header regex")
}

proptest! {
    #[test]
    fn accepted_names_are_trimmed_bounded_visible_and_stable(value in edge_text()) {
        if let Ok(name) = require_name(&value) {
            prop_assert_eq!(name.as_str(), value.trim());
            prop_assert!(!name.is_empty());
            prop_assert!(name.chars().count() <= 120);
            prop_assert!(!name.chars().any(char::is_control));
            prop_assert!(!name.chars().any(is_bidi_control));
            prop_assert!(!name.chars().any(is_invisible_character));
            prop_assert_eq!(require_name(&name).ok(), Some(name));
        }
    }

    #[test]
    fn a_name_is_accepted_if_and_only_if_it_has_a_visible_character(
        value in edge_text()
    ) {
        let trimmed = value.trim();
        let acceptable = trimmed.chars().count() <= 120
            && trimmed.chars().any(is_visible_character)
            && !trimmed.chars().any(is_invisible_character);
        prop_assert_eq!(require_name(&value).is_ok(), acceptable);
        if let Ok(name) = require_name(&value) {
            prop_assert!(name.chars().any(is_visible_character));
            prop_assert!(!name.chars().any(is_invisible_character));
        }
    }

    #[test]
    fn rejected_names_keep_one_of_the_two_keys(value in edge_text()) {
        if let Err(err) = require_name(&value) {
            prop_assert!(bad_key(
                &err,
                &["name_is_missing_or_too_long", "the_name_has_invalid_characters"]
            ));
        }
    }

    #[test]
    fn accepted_descriptions_are_trimmed_bounded_and_stable(value in edge_description()) {
        if let Ok(description) = require_description(&value) {
            prop_assert_eq!(description.as_str(), value.trim());
            prop_assert!(description.chars().count() <= 1000);
            prop_assert!(!description.chars().any(is_bidi_control));
            prop_assert_eq!(require_description(&description).ok(), Some(description));
        }
    }

    #[test]
    fn a_description_is_accepted_if_and_only_if_it_fits_and_has_no_bidi_mark(
        value in edge_description()
    ) {
        let trimmed = value.trim();
        let acceptable =
            trimmed.chars().count() <= 1000 && !trimmed.chars().any(is_bidi_control);
        prop_assert_eq!(require_description(&value).is_ok(), acceptable);
        if let Err(err) = require_description(&value) {
            prop_assert!(bad_key(
                &err,
                &["description_is_too_long", "the_value_contains_invalid_characters"]
            ));
        }
    }

    #[test]
    fn blank_returns_the_trimmed_value_or_nothing(value in text(60)) {
        let trimmed = value.trim();
        let expected = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
        prop_assert_eq!(blank(Some(value)), expected);
        prop_assert_eq!(blank(None), None);
    }

    #[test]
    fn a_team_header_is_the_trimmed_value_or_a_missing_key(value in header_text()) {
        let mut headers = HeaderMap::new();
        let Ok(header) = HeaderValue::from_str(&value) else {
            return Ok(());
        };
        headers.insert("x-team-id", header);
        let trimmed = value.trim();
        if trimmed.is_empty() {
            prop_assert!(bad_key(
                &team_header(&headers).expect_err("empty header is rejected"),
                &["x_team_id_is_missing"]
            ));
        } else {
            prop_assert_eq!(team_header(&headers).ok(), Some(trimmed.to_string()));
        }
    }
}

#[test]
fn a_name_of_only_invisible_characters_is_rejected() {
    for value in [
        "\u{feff}",
        "\u{200b}",
        "\u{202e}",
        "\u{2060}",
        "\u{00ad}",
        "\u{3164}",
        "\u{e0041}",
        "\0",
        " \t\n",
        "\u{feff}\u{200b}",
    ] {
        assert!(require_name(value).is_err(), "{value:?} must not be a name");
    }
}

#[test]
fn a_missing_team_header_has_the_missing_key() {
    let err = team_header(&HeaderMap::new()).expect_err("missing header");
    assert!(bad_key(&err, &["x_team_id_is_missing"]));
}
