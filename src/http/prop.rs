use axum::http::{HeaderMap, HeaderValue};
use proptest::prelude::*;
use proptest::string::string_regex;

use super::{
    authority_origin, blank, is_bidi_control, is_invisible_character, is_loopback_peer,
    is_visible_character, parse_origin, require_description, require_name, team_header,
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

fn origin_scheme() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("http"), Just("HTTP"), Just("https"), Just("Https"),]
}

fn origin_host() -> impl Strategy<Value = (&'static str, &'static str)> {
    prop_oneof![
        4 => Just(("example.test", "example.test")),
        2 => Just(("EXAMPLE.TEST", "example.test")),
        1 => Just(("example.test.", "example.test.")),
        1 => Just(("a-b.example", "a-b.example")),
        1 => Just(("127.0.0.1", "127.0.0.1")),
    ]
}

fn origin_port() -> impl Strategy<Value = Option<u16>> {
    prop_oneof![
        3 => Just(None),
        3 => Just(Some(80)),
        1 => Just(Some(443)),
        2 => (1u16..=65535).prop_map(Some),
    ]
}

fn origin_affix() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        4 => Just(""),
        1 => Just("user@"),
        1 => Just("user:secret@"),
    ]
}

fn origin_suffix() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        4 => Just(""),
        1 => Just("/"),
        1 => Just("/path"),
        1 => Just("?query=1"),
        1 => Just("/path#fragment"),
    ]
}

fn expected_origin(scheme: &str, host: &str, port: Option<u16>) -> (String, String, u16) {
    let scheme = scheme.to_ascii_lowercase();
    let default = if scheme == "https" { 443 } else { 80 };
    (scheme, host.to_ascii_lowercase(), port.unwrap_or(default))
}

fn forwarded_scheme() -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        3 => Just(None),
        2 => Just(Some("http")),
        2 => Just(Some("https")),
        1 => Just(Some("HTTPS")),
        1 => Just(Some("https, http")),
        1 => Just(Some(" http , https")),
        1 => Just(Some("")),
        1 => Just(Some("   ")),
    ]
}

fn expected_forwarded(scheme: Option<&str>) -> &'static str {
    match scheme
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) if value.eq_ignore_ascii_case("https") => "https",
        _ => "http",
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, max_shrink_iters: 64, ..ProptestConfig::default() })]

    #[test]
    fn parse_origin_reads_the_scheme_host_and_effective_port(
        scheme in origin_scheme(),
        host in origin_host(),
        port in origin_port(),
        userinfo in origin_affix(),
        suffix in origin_suffix(),
    ) {
        let (url_host, expected_host) = host;
        let port_text = port.map(|value| format!(":{value}")).unwrap_or_default();
        let value = format!("{scheme}://{userinfo}{url_host}{port_text}{suffix}");
        prop_assert_eq!(
            parse_origin(&value),
            Some(expected_origin(scheme, expected_host, port)),
            "{:?}",
            value
        );
    }

    #[test]
    fn authority_origin_uses_the_forwarded_scheme_and_its_default_port(
        host in origin_host(),
        port in origin_port(),
        forwarded in forwarded_scheme(),
    ) {
        let (authority_host, expected_host) = host;
        let port_text = port.map(|value| format!(":{value}")).unwrap_or_default();
        let authority = format!("{authority_host}{port_text}");
        let scheme = expected_forwarded(forwarded);
        prop_assert_eq!(
            authority_origin(&authority, forwarded),
            Some(expected_origin(scheme, expected_host, port)),
            "{:?} {:?}",
            authority,
            forwarded
        );
    }

    #[test]
    fn parse_origin_and_authority_origin_agree(
        scheme in origin_scheme(),
        host in origin_host(),
        port in origin_port(),
    ) {
        let (url_host, _) = host;
        let port_text = port.map(|value| format!(":{value}")).unwrap_or_default();
        let authority = format!("{url_host}{port_text}");
        let url = format!("{scheme}://{url_host}{port_text}/");
        prop_assert_eq!(
            parse_origin(&url),
            authority_origin(&authority, Some(scheme)),
            "{:?} {:?}",
            url,
            authority
        );
    }

    #[test]
    fn only_a_loopback_peer_is_loopback(
        octets in any::<[u8; 4]>(),
        segments in any::<[u16; 8]>(),
        port in any::<u16>(),
    ) {
        let v4 = std::net::Ipv4Addr::from(octets);
        let v6 = std::net::Ipv6Addr::from(segments);
        let mapped = std::net::Ipv6Addr::new(
            0,
            0,
            0,
            0,
            0,
            0xffff,
            u16::from_be_bytes([octets[0], octets[1]]),
            u16::from_be_bytes([octets[2], octets[3]]),
        );
        prop_assert_eq!(
            is_loopback_peer(std::net::SocketAddr::new(std::net::IpAddr::V4(v4), port)),
            octets[0] == 127
        );
        prop_assert_eq!(
            is_loopback_peer(std::net::SocketAddr::new(std::net::IpAddr::V6(v6), port)),
            segments == [0, 0, 0, 0, 0, 0, 0, 1]
                || (segments[..6] == [0, 0, 0, 0, 0, 0xffff] && segments[6] >> 8 == 127),
            "{:?}",
            v6
        );
        prop_assert_eq!(
            is_loopback_peer(std::net::SocketAddr::new(std::net::IpAddr::V6(mapped), port)),
            octets[0] == 127,
            "{:?}",
            mapped
        );
    }
}

#[test]
fn a_bracketed_loopback_origin_normalizes_the_host() {
    assert_eq!(
        parse_origin("http://[::1]:8080/"),
        Some(("http".to_string(), "::1".to_string(), 8080))
    );
    assert_eq!(
        parse_origin("https://user@[::1]/path"),
        Some(("https".to_string(), "::1".to_string(), 443))
    );
}

#[test]
fn a_relative_or_empty_origin_is_not_an_origin() {
    for value in ["", "null", "example.test", "//example.test", "http://"] {
        assert_eq!(parse_origin(value), None, "{value:?}");
    }
}
