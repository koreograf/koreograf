#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test modules use fixed fixture indices and long arrange blocks"
)]
use std::io::Cursor;

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::string::string_regex;
use serde_json::{json, Value};

use super::*;

const WORK: &str = "/srv/koreograf/jobs/job-1";
const DATA: &str = "/srv/koreograf";

const KNOWN_TYPES: &[&str] = &[
    "play_start",
    "task_start",
    "host_result",
    "stats",
    "playbook_end",
    "limit",
];

#[derive(Clone, Debug)]
struct Event {
    kind: u8,
    first: String,
    second: String,
    status: u8,
    index: i64,
    no_log: bool,
}

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("plain output".to_string()),
        Just(format!("{WORK}/project/report.txt")),
        Just(format!("{WORK}{WORK}")),
        Just(format!("{DATA}/cache/{WORK}")),
        Just("é".repeat(4_500)),
        Just("x".repeat(MAX_FIELD_CHARS + 800)),
        string_regex("(?s).{0,90}")
            .expect("valid text regex")
            .prop_filter("no work path", |value| !value.contains(WORK)
                && !value.contains(DATA)),
    ]
}

fn event() -> impl Strategy<Value = Event> {
    (0u8..7, text(), text(), 0u8..6, -5i64..5_000, any::<bool>()).prop_map(
        |(kind, first, second, status, index, no_log)| Event {
            kind,
            first,
            second,
            status,
            index,
            no_log,
        },
    )
}

fn render(event: &Event) -> String {
    let status = match event.status {
        0 => "ok",
        1 => "changed",
        2 => "failed",
        3 => "skipped",
        4 => "unreachable",
        _ => "bogus",
    };
    match event.kind {
        0 => json!({
            "type": "play_start",
            "play": event.first,
            "index": event.index,
            "extra_vars": {"secret": event.second}
        })
        .to_string(),
        1 => json!({
            "type": "task_start",
            "task": event.first,
            "play": event.second,
            "role": event.first,
            "index": event.index,
            "play_index": event.index,
            "handler": true,
            "extra_vars": {"secret": event.second}
        })
        .to_string(),
        2 => json!({
            "type": "host_result",
            "host": event.first,
            "status": status,
            "play": event.second,
            "task": event.first,
            "role": event.second,
            "msg": event.second,
            "stdout": event.first,
            "stderr": event.second,
            "diff": {"before": event.first, "after": event.second},
            "rc": event.index,
            "index": event.index,
            "play_index": event.index,
            "duration": 1.5,
            "changed": true,
            "ignored": true,
            "censored": event.no_log,
            "_ansible_no_log": event.no_log
        })
        .to_string(),
        3 => json!({
            "type": "stats",
            "total": event.index,
            "part": 1,
            "parts": 1,
            "hosts": [{
                "host": event.first,
                "ok": 1,
                "changed": 0,
                "unreachable": 0,
                "failed": 0,
                "skipped": 0,
                "rescued": 0,
                "ignored": 0,
                "extra": event.second
            }]
        })
        .to_string(),
        4 => json!({
            "type": "playbook_end",
            "host": event.first
        })
        .to_string(),
        5 => "not json".to_string(),
        _ => json!({
            "type": format!("unknown-{}", event.status),
            "host": event.first,
            "msg": event.second
        })
        .to_string(),
    }
}

fn kind(value: &Value) -> &str {
    value
        .get("type")
        .and_then(Value::as_str)
        .expect("accepted event type")
}

fn all_strings_within(value: &Value, limit: usize) -> bool {
    match value {
        Value::String(text) => text.chars().count() <= limit,
        Value::Array(items) => items.iter().all(|item| all_strings_within(item, limit)),
        Value::Object(map) => map.values().all(|item| all_strings_within(item, limit)),
        _ => true,
    }
}

proptest! {
    #[test]
    fn accepted_lines_are_known_events_without_the_work_path(events in vec(event(), 0..120)) {
        let mut capture = Capture::new(vec![WORK.to_string(), DATA.to_string()]);
        for event in events {
            let Some(line) = capture.accept(&render(&event)) else {
                continue;
            };
            let value: Value = serde_json::from_str(&line).expect("accepted line is json");
            prop_assert!(KNOWN_TYPES.contains(&kind(&value)));
            prop_assert!(!line.contains(WORK), "work path in {}", line);
            prop_assert!(!line.contains(DATA), "data path in {}", line);
            prop_assert!(all_strings_within(&value, MAX_FIELD_CHARS));
        }
    }

    #[test]
    fn accepted_output_stays_within_the_budgets(events in vec(event(), 0..120)) {
        let mut capture = Capture::new(vec![WORK.to_string(), DATA.to_string()]);
        let mut accepted = 0usize;
        let mut bytes = 0usize;
        let mut stats_events = 0usize;
        let mut stats_bytes = 0usize;
        let mut markers = 0usize;
        for event in events {
            let Some(line) = capture.accept(&render(&event)) else {
                continue;
            };
            let value: Value = serde_json::from_str(&line).expect("accepted line is json");
            prop_assert!(all_strings_within(&value, MAX_FIELD_CHARS));
            match kind(&value) {
                "limit" => markers += 1,
                "stats" => {
                    stats_events += 1;
                    stats_bytes = stats_bytes.saturating_add(line.len());
                }
                _ => {
                    accepted += 1;
                    bytes = bytes.saturating_add(line.len());
                }
            }
        }
        prop_assert!(accepted <= MAX_EVENTS + 1);
        prop_assert!(bytes <= MAX_BYTES);
        prop_assert!(stats_events <= MAX_STATS_EVENTS);
        prop_assert!(stats_bytes <= MAX_STATS_BYTES);
        prop_assert!(markers <= 1);
    }

    #[test]
    fn the_host_scan_returns_only_matching_results(
        hosts in vec(prop_oneof![Just("alpha"), Just("beta")], 0..160),
        scan in 0usize..4_096,
    ) {
        let mut raw = String::new();
        for (index, host) in hosts.iter().enumerate() {
            let event = if index % 5 == 0 {
                json!({
                    "type": "task_start",
                    "task": format!("task-{index}"),
                    "play_index": 0,
                    "index": index
                })
            } else if index % 11 == 0 {
                json!({
                    "type": "stats",
                    "total": 1,
                    "hosts": [{"host": "alpha", "ok": 1}]
                })
            } else {
                json!({
                    "type": "host_result",
                    "host": host,
                    "status": "ok",
                    "play_index": 0,
                    "index": index,
                    "msg": format!("{WORK}/project/report")
                })
            };
            raw.push_str(&event.to_string());
            raw.push('\n');
        }
        let page = read_host_events_with_limit(
            Cursor::new(raw),
            vec![WORK.to_string()],
            "alpha",
            scan,
        );
        let mut bytes = 0usize;
        for event in &page.events {
            let serialized = serde_json::to_string(event).expect("event json");
            bytes = bytes.saturating_add(serialized.len());
            prop_assert!(!serialized.contains(WORK));
            match event.get("type").and_then(Value::as_str) {
                Some("host_result") => {
                    prop_assert_eq!(event.get("host").and_then(Value::as_str), Some("alpha"));
                }
                Some("task_start") => {}
                _ => prop_assert!(false, "unexpected event {}", serialized),
            }
        }
        prop_assert!(page.events.len() <= MAX_HOST_EVENTS);
        prop_assert!(bytes <= MAX_HOST_BYTES);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 8, ..ProptestConfig::default() })]

    #[test]
    fn a_long_stream_stops_at_the_event_and_byte_limits(count in 0usize..(MAX_EVENTS + 8)) {
        let mut capture = Capture::new(vec![WORK.to_string()]);
        let raw = json!({
            "type": "host_result",
            "host": "web-1",
            "status": "ok",
            "msg": "x".repeat(MAX_FIELD_CHARS),
            "diff": "y".repeat(MAX_FIELD_CHARS)
        })
        .to_string();
        let mut events = 0usize;
        let mut markers = 0usize;
        let mut bytes = 0usize;
        for _ in 0..count {
            let Some(line) = capture.accept(&raw) else {
                continue;
            };
            let value: Value = serde_json::from_str(&line).expect("accepted line is json");
            match kind(&value) {
                "limit" => markers += 1,
                "stats" => {}
                _ => {
                    events += 1;
                    bytes = bytes.saturating_add(line.len());
                    prop_assert!(all_strings_within(&value, MAX_FIELD_CHARS));
                }
            }
        }
        prop_assert!(events <= MAX_EVENTS + 1);
        prop_assert!(bytes <= MAX_BYTES);
        prop_assert!(markers <= 1);
    }
}
