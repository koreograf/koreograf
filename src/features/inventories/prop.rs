#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test modules use fixed fixture indices and long arrange blocks"
)]
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use proptest::string::string_regex;
use serde_json::json;

use super::*;

fn text() -> impl Strategy<Value = String> {
    string_regex("(?s).{0,24}").expect("valid text regex")
}

fn safe_key() -> impl Strategy<Value = String> {
    string_regex("[A-Za-z0-9_-]{1,12}").expect("valid key regex")
}

fn safe_value() -> impl Strategy<Value = String> {
    string_regex("[A-Za-z0-9._/-]{1,20}").expect("valid value regex")
}

fn host_name() -> impl Strategy<Value = String> {
    text()
        .prop_map(|value| sanitize(&value))
        .prop_filter("non-empty host name", |value| !value.is_empty())
}

fn group_name() -> impl Strategy<Value = String> {
    text()
        .prop_map(|value| sanitize_group(&value))
        .prop_filter("non-empty group name", |value| !value.is_empty())
}

fn ipv4_text() -> impl Strategy<Value = String> {
    any::<[u8; 4]>().prop_map(|bytes| Ipv4Addr::from(bytes).to_string())
}

fn ip_text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<[u8; 4]>().prop_map(|bytes| format!("{}/24", Ipv4Addr::from(bytes))),
        any::<[u8; 16]>().prop_map(|bytes| Ipv6Addr::from(bytes).to_string()),
    ]
}

fn address_host_text(address: &str) -> String {
    let host = address
        .split_once('/')
        .map_or(address, |(host, _)| host)
        .trim();
    host.parse::<IpAddr>()
        .expect("generated address")
        .to_string()
}

fn blocked_address() -> impl Strategy<Value = Ipv4Addr> {
    any::<[u8; 4]>()
        .prop_map(Ipv4Addr::from)
        .prop_filter("blocked address", |ip| blocked_ipv4(*ip))
}

fn public_address() -> impl Strategy<Value = Ipv4Addr> {
    any::<[u8; 4]>()
        .prop_map(Ipv4Addr::from)
        .prop_filter("public address", |ip| !blocked_ipv4(*ip))
}

fn ipv4_url(ip: Ipv4Addr, spelling: usize) -> String {
    let octets = ip.octets();
    let numeric = u32::from(ip);
    match spelling {
        0 => format!("http://{ip}/"),
        1 => format!("http://{numeric}/"),
        2 => format!("http://0x{numeric:x}/"),
        3 => format!("http://{ip}./"),
        4 => format!("http://user:pass@{ip}/"),
        5 => format!("http://{ip}:8000/"),
        6 => format!("http://[::ffff:{ip}]/"),
        7 => format!("http://[::{ip}]/"),
        8 => format!("http://[64:ff9b::{ip}]/"),
        _ => {
            let six_to_four = Ipv6Addr::new(
                0x2002,
                u16::from_be_bytes([octets[0], octets[1]]),
                u16::from_be_bytes([octets[2], octets[3]]),
                0,
                0,
                0,
                0,
                0,
            );
            format!("http://[{six_to_four}]/")
        }
    }
}

fn character_set(value: &str, allowed: impl Fn(char) -> bool) -> bool {
    value.chars().all(allowed)
}

fn no_edge_underscores(value: &str) -> bool {
    !value.starts_with('_') && !value.ends_with('_') && !value.contains("__")
}

fn ini_line() -> impl Strategy<Value = String> {
    prop_oneof![
        safe_key(),
        safe_key().prop_map(|name| format!("{name} ansible_host=10.0.0.1")),
        safe_key().prop_map(|name| format!("[{name}]")),
        safe_key().prop_map(|name| format!("[{name}:vars]")),
        safe_key().prop_map(|name| format!("[{name}:children]")),
        safe_key().prop_map(|name| format!("{name} ansible_user=ops")),
        safe_key().prop_map(|name| format!("{name}=")),
        Just("# comment".to_string()),
        Just(String::new()),
    ]
}

fn ini_body(max_lines: usize) -> impl Strategy<Value = String> {
    vec(ini_line(), 0..max_lines).prop_map(|lines| lines.join("\n"))
}

fn large_host_count() -> impl Strategy<Value = usize> {
    prop_oneof![20 => 0usize..500, 1 => 0usize..20_000]
}

fn long_line_length() -> impl Strategy<Value = usize> {
    prop_oneof![20 => 0usize..2_000, 1 => 0usize..1_100_000]
}

fn large_ini_body() -> impl Strategy<Value = String> {
    (
        large_host_count(),
        0usize..40,
        long_line_length(),
        0usize..3,
    )
        .prop_map(|(hosts, groups, long, shape)| {
            let mut body = String::from("# generated\n");
            let names: Vec<String> = (0..groups).map(|index| format!("g_{index}")).collect();
            if shape == 0 {
                body.push_str("[all]\n");
                for index in 0..hosts {
                    body.push_str(&format!("h{index} ansible_host=10.0.0.1\n"));
                }
            } else if shape == 1 {
                for (index, name) in names.iter().enumerate() {
                    body.push_str(&format!("[{name}:children]\n"));
                    if let Some(child) = names.get(index + 1) {
                        body.push_str(child);
                        body.push('\n');
                    }
                }
                for index in 0..hosts {
                    body.push_str(&format!("h{index}\n"));
                }
            } else {
                let per_group = hosts / groups.max(1) + 1;
                for (index, name) in names.iter().enumerate() {
                    body.push_str(&format!("[{name}]\n"));
                    for host in 0..per_group {
                        body.push_str(&format!("h{index}_{host}\n"));
                    }
                }
            }
            body.push('#');
            body.push_str(&"x".repeat(long));
            body.push('\n');
            body
        })
}

fn temporary_directory(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "koreograf-proptest-{tag}-{}-{nanos}-{id}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("temp dir");
    path
}

fn escaped(path: &Path, root: &Path) -> bool {
    !path.starts_with(root)
}

proptest! {
    #[test]
    fn sanitize_group_keeps_ansible_safe_names(value in text()) {
        let group = sanitize_group(&value);
        prop_assert!(character_set(&group, |ch| ch.is_ascii_alphanumeric() || ch == '_'));
        prop_assert!(no_edge_underscores(&group));
        prop_assert_eq!(sanitize_group(&group), group);
    }

    #[test]
    fn sanitize_keeps_safe_host_names(value in text()) {
        let host = sanitize(&value);
        let allowed = character_set(&host, |ch| {
            ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')
        });
        prop_assert!(allowed);
        prop_assert_eq!(sanitize(&host), host);
    }

    #[test]
    fn yaml_key_reads_back_as_the_sanitized_name(value in text()) {
        let name = sanitize(&value);
        let key = yaml_key(&name);
        let document: yaml_serde::Value =
            yaml_serde::from_str(&format!("{key}: 1\n")).expect("valid yaml key");
        let parsed = document
            .as_mapping()
            .and_then(|map| map.keys().next())
            .and_then(|key| key.as_str());
        prop_assert_eq!(parsed, Some(name.as_str()));
    }

    #[test]
    fn render_yaml_keeps_arbitrary_host_and_group_names(
        names in btree_set(host_name(), 0..8),
        groups in btree_set(group_name(), 0..4),
        address in proptest::option::of(ipv4_text()),
    ) {
        let hosts: Vec<NbHost> = names
            .iter()
            .map(|name| NbHost {
                name: name.clone(),
                ansible_host: address.clone(),
                netbox_id: None,
                is_virtual: false,
                groups: groups.iter().cloned().collect(),
                group_keys: Vec::new(),
                vars: BTreeMap::new(),
                dropped_vars: Vec::new(),
            })
            .collect();
        let body = render_yaml(&hosts);
        let document: yaml_serde::Value =
            yaml_serde::from_str(&body).expect("valid inventory yaml");
        let all = document.get("all").expect("all group");
        let host_keys: BTreeSet<String> = all
            .get("hosts")
            .and_then(|hosts| hosts.as_mapping())
            .map(|hosts| {
                hosts
                    .keys()
                    .filter_map(|key| key.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        prop_assert_eq!(host_keys, names.clone());
        if !groups.is_empty() && !hosts.is_empty() {
            let group_keys: BTreeSet<String> = all
                .get("children")
                .and_then(|children| children.as_mapping())
                .map(|children| {
                    children
                        .keys()
                        .filter_map(|key| key.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            prop_assert_eq!(group_keys, groups);
        }
        let parsed = parse_inventory(&body);
        let parsed_names: BTreeSet<String> =
            parsed.hosts.iter().map(|host| host.name.clone()).collect();
        prop_assert_eq!(parsed_names, names);
    }

    #[test]
    fn primary_ip_returns_none_or_a_parsed_address(
        first in text(),
        fallback in proptest::option::of(ip_text()),
        sixth in proptest::option::of(ip_text()),
    ) {
        let mut device = json!({"name": "device", "primary_ip4": {"address": first}});
        if let Some(address) = fallback {
            device["primary_ip"] = json!({"address": address});
        }
        if let Some(address) = sixth {
            device["primary_ip6"] = json!({"address": address});
        }
        if let Some(found) = primary_ip(&device) {
            prop_assert!(found.parse::<IpAddr>().is_ok(), "unparsed address {}", found);
        }
    }

    #[test]
    fn primary_ip_falls_through_an_empty_ipv4_to_ipv6(
        first in prop_oneof![
            Just(String::new()),
            Just(" ".to_string()),
            Just("/24".to_string()),
            Just(" \t ".to_string()),
        ],
        sixth in ip_text(),
    ) {
        let device = json!({
            "name": "device",
            "primary_ip4": {"address": first},
            "primary_ip6": {"address": sixth}
        });
        let expected = address_host_text(&sixth);
        prop_assert_eq!(primary_ip(&device), Some(expected));
    }

    #[test]
    fn render_ini_round_trips_hosts_and_groups(
        names in btree_set(host_name(), 0..20),
        group in group_name(),
        address in proptest::option::of(ipv4_text()),
    ) {
        let hosts: Vec<NbHost> = names
            .iter()
            .map(|name| NbHost {
                name: name.clone(),
                ansible_host: address.clone(),
                netbox_id: None,
                is_virtual: false,
                groups: vec![group.clone()],
                group_keys: Vec::new(),
                vars: BTreeMap::new(),
                dropped_vars: Vec::new(),
            })
            .collect();
        let body = render_ini(&hosts);
        let parsed = parse_inventory(&body);
        prop_assert_eq!(parsed.hosts.len(), hosts.len());
        for host in &hosts {
            let found = parsed
                .hosts
                .iter()
                .find(|item| item.name == host.name)
                .expect("host parsed back");
            prop_assert!(found.groups.contains(&group));
            prop_assert_eq!(
                found.vars.get("ansible_host").map(String::as_str),
                host.ansible_host.as_deref()
            );
        }
    }

    #[test]
    fn blocked_ipv4_is_blocked_in_every_spelling(
        ip in blocked_address(),
        spelling in 0usize..10,
    ) {
        let url = ipv4_url(ip, spelling);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        prop_assert_eq!(
            runtime.block_on(endpoint_error_with(&url, false)),
            Err(EndpointError::Blocked),
            "{}",
            url
        );
    }

    #[test]
    fn public_ipv4_stays_allowed_in_every_spelling(
        ip in public_address(),
        spelling in 0usize..10,
    ) {
        let url = ipv4_url(ip, spelling);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        prop_assert_eq!(
            runtime.block_on(endpoint_error_with(&url, false)),
            Ok(()),
            "{}",
            url
        );
    }

    #[test]
    fn validation_and_ini_scanning_agree(body in ini_body(80)) {
        prop_assume!(body.len() <= MAX_STATIC_BYTES);
        let error = find_ini_error(&body);
        let valid = validate_static_inventory(&body);
        if error.is_some() {
            prop_assert!(valid.is_err(), "{}", body);
            return Ok(());
        }
        let data = parse_inventory(&body);
        prop_assert_eq!(valid.is_ok(), first_cycle_group(&data).is_none(), "{}", body);
        if valid.is_ok() {
            prop_assert!(data.hosts.len() <= MAX_STATIC_HOSTS);
            prop_assert!(data.groups.len() <= MAX_STATIC_GROUPS);
        }
    }

    #[test]
    fn accepted_inventory_bodies_stay_within_the_limits(body in large_ini_body()) {
        if validate_static_inventory(&body).is_ok() {
            let data = parse_inventory(&body);
            prop_assert!(data.hosts.len() <= MAX_STATIC_HOSTS);
            prop_assert!(data.groups.len() <= MAX_STATIC_GROUPS);
        }
    }

    #[test]
    fn config_context_flattens_nested_keys(
        top in safe_key().prop_map(|key| format!("n{key}")),
        inner in safe_key(),
        value in safe_value(),
        number in any::<i32>(),
    ) {
        let mut nested = serde_json::Map::new();
        nested.insert(inner.clone(), json!(value));
        let mut context = serde_json::Map::new();
        context.insert(top.clone(), json!(nested));
        context.insert("port".to_string(), json!(number));
        context.insert(
            "ansible_connection".to_string(),
            json!("local"),
        );
        let device = json!({
            "id": 1,
            "name": "web-1",
            "config_context": context
        });
        let host = host_from_json(&device, false, &[], false, true).expect("host");
        let dropped = vec!["ansible_connection".to_string()];
        prop_assert_eq!(host.dropped_vars.as_slice(), dropped.as_slice());
        let body = render_yaml(&[host]);
        let parsed = parse_hosts(&body);
        prop_assert_eq!(parsed.len(), 1);
        let flattened = format!("{top}.{inner}");
        prop_assert_eq!(
            parsed[0].vars.get(&flattened).map(String::as_str),
            Some(value.as_str())
        );
        let number_text = number.to_string();
        prop_assert_eq!(
            parsed[0].vars.get("port").map(String::as_str),
            Some(number_text.as_str())
        );
        prop_assert!(!parsed[0].vars.keys().any(|key| key.starts_with("ansible_")));
    }

    #[test]
    fn rendered_netbox_inventory_has_no_duplicate_keys(
        raw_names in proptest::collection::vec(
            string_regex("[A-Za-z0-9 _.-]{0,6}").expect("valid name regex"),
            0..10,
        ),
        raw_groups in proptest::collection::vec(
            string_regex("[A-Za-z0-9_ .-]{0,4}").expect("valid group regex"),
            0..4,
        ),
        virtuals in proptest::collection::vec(any::<bool>(), 0..10),
        ids in proptest::collection::vec(any::<i64>(), 0..10),
    ) {
        let mut hosts = Vec::new();
        for (index, raw) in raw_names.iter().enumerate() {
            let name = sanitize(raw);
            if name.is_empty() {
                continue;
            }
            let groups: Vec<String> = raw_groups
                .iter()
                .map(|group| sanitize_group(group))
                .filter(|group| !group.is_empty())
                .collect();
            hosts.push(NbHost {
                name,
                ansible_host: None,
                netbox_id: Some(ids.get(index).copied().unwrap_or(0)),
                is_virtual: virtuals.get(index).copied().unwrap_or(false),
                groups,
                group_keys: Vec::new(),
                vars: BTreeMap::new(),
                dropped_vars: Vec::new(),
            });
        }
        let yaml = render_yaml(&hosts);
        let document: yaml_serde::Value =
            yaml_serde::from_str(&yaml).expect("strict yaml without duplicate keys");
        let all = document.get("all").expect("all group");
        let expected: BTreeSet<String> = hosts.iter().map(|host| host.name.clone()).collect();
        if !hosts.is_empty() {
            let host_map = all
                .get("hosts")
                .and_then(|item| item.as_mapping())
                .expect("hosts map");
            prop_assert_eq!(host_map.len(), expected.len());
            let rendered: BTreeSet<String> = host_map
                .keys()
                .filter_map(|key| key.as_str().map(str::to_string))
                .collect();
            prop_assert_eq!(rendered, expected);
        }
        if let Some(children) = all.get("children").and_then(|item| item.as_mapping()) {
            for (_, group) in children {
                let names = group
                    .get("hosts")
                    .and_then(|item| item.as_mapping())
                    .expect("group hosts");
                let unique: BTreeSet<&str> =
                    names.keys().filter_map(|key| key.as_str()).collect();
                prop_assert_eq!(names.len(), unique.len());
            }
        }
        prop_assert_eq!(render_yaml(&hosts), yaml);
        let ini = render_ini(&hosts);
        let mut sections: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut seen_sections: BTreeSet<String> = BTreeSet::new();
        let mut current = String::new();
        for line in ini.lines() {
            if let Some(section) = line
                .strip_prefix('[')
                .and_then(|item| item.strip_suffix(']'))
            {
                prop_assert!(seen_sections.insert(section.to_string()), "{}", section);
                current = section.to_string();
                sections.entry(current.clone()).or_default();
            } else if !line.trim().is_empty() {
                let host_name = line.split_whitespace().next().unwrap_or("");
                prop_assert!(
                    sections.entry(current.clone()).or_default().insert(host_name.to_string()),
                    "duplicate {} in {}",
                    host_name,
                    current
                );
            }
        }
    }

    #[test]
    fn inventory_vars_stay_under_the_root_and_round_trip(
        scope in prop_oneof![Just("group_vars"), Just("host_vars")],
        name in safe_key(),
        body in safe_value(),
        symlinked in any::<bool>(),
        traversal in any::<bool>(),
    ) {
        let root = temporary_directory("vars");
        let inventory = root.join("inventory");
        fs::create_dir_all(&inventory).expect("inventory dir");
        let outside = temporary_directory("outside");
        let secret = outside.join("secret.yml");
        fs::write(&secret, "leaked: yes\n").expect("outside file");
        let var_dir = inventory.join(scope);
        fs::create_dir_all(&var_dir).expect("var dir");
        let file_name = format!("{name}.yml");
        let target = var_dir.join(&file_name);
        if symlinked {
            std::os::unix::fs::symlink(&secret, &target).expect("symlink");
        } else {
            fs::write(&target, &body).expect("var file");
        }
        let inventory_path = if traversal {
            "inventory/../../outside/hosts.ini".to_string()
        } else {
            "inventory/hosts.ini".to_string()
        };
        let files = read_inventory_vars(&root, &inventory_path);
        for file in &files {
            prop_assert_ne!(file.body.as_str(), "leaked: yes\n");
            prop_assert!(!file.path.contains(".."));
            prop_assert!(!escaped(&inventory.join(&file.path), &root));
        }
        prop_assert_eq!(decode_inventory_vars(&encode_inventory_vars(&files)), files);
        fs::remove_dir_all(&root).expect("clean root");
        fs::remove_dir_all(&outside).expect("clean outside");
    }
}
