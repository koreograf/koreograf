#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    clippy::panic,
    reason = "the source scan uses fixed byte indices and long arrange blocks"
)]

use std::fs;
use std::path::Path;

/// The inventory group walks are tracked separately in #918.
const ALLOWED: &[(&str, &str)] = &[
    ("src/features/inventories/service.rs", "collect_ancestors"),
    ("src/features/inventories/service.rs", "collect_descendants"),
    ("src/features/inventories/service.rs", "depth_of"),
];

struct Function {
    name: String,
    line: usize,
}

#[test]
fn src_has_no_new_self_recursive_functions() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pending = vec![manifest.join("src")];
    let mut files = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("read src directory") {
            let path = entry.expect("src entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut found = Vec::new();
    for path in files {
        let base = path.file_name().and_then(|name| name.to_str());
        if matches!(base, Some("prop.rs") | Some("tests.rs")) {
            continue;
        }
        let relative = path
            .strip_prefix(manifest)
            .expect("path under the manifest")
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(&path).expect("read Rust source");
        for function in self_recursive(&source) {
            if ALLOWED
                .iter()
                .any(|(file, name)| relative == *file && function.name.as_str() == *name)
            {
                continue;
            }
            found.push(format!("{relative}:{}: {}", function.line, function.name));
        }
    }
    assert!(
        found.is_empty(),
        "new recursive functions found:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scanner_reports_a_recursive_function_and_ignores_methods() {
    let source = "
        fn walk(path: &Path) { walk(path); }
        fn caller(path: &Path) { self.walk(path); }
    ";
    let found = self_recursive(source);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "walk");
}

fn self_recursive(source: &str) -> Vec<Function> {
    let code = blank_noise(source);
    let bytes = code.as_bytes();
    let mut found = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        let boundary = index == 0 || !is_ident(bytes[index - 1]);
        if boundary
            && bytes[index] == b'f'
            && bytes[index + 1] == b'n'
            && (index + 2 == bytes.len() || !is_ident(bytes[index + 2]))
        {
            if let Some(function) = function_at(&code, index) {
                found.push(function);
            }
        }
        index += 1;
    }
    found
}

fn function_at(code: &str, fn_pos: usize) -> Option<Function> {
    let bytes = code.as_bytes();
    let mut index = fn_pos + 2;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    let name_start = index;
    while index < bytes.len() && is_ident(bytes[index]) {
        index += 1;
    }
    if index == name_start {
        return None;
    }
    let name = std::str::from_utf8(&bytes[name_start..index]).ok()?;
    while index < bytes.len() && bytes[index] != b'(' {
        if matches!(bytes[index], b'{' | b';') {
            return None;
        }
        index += 1;
    }
    if index >= bytes.len() {
        return None;
    }
    let params_end = matching(bytes, index, b'(', b')')?;
    let method = contains_token(&bytes[index + 1..params_end], b"self");
    index = params_end + 1;
    while index < bytes.len() && bytes[index] != b'{' {
        if bytes[index] == b';' {
            return None;
        }
        index += 1;
    }
    let body_end = matching(bytes, index, b'{', b'}')?;
    let body = &code[index..body_end];
    if !calls(body, name, method) {
        return None;
    }
    let line = code[..fn_pos].bytes().filter(|byte| *byte == b'\n').count() + 1;
    Some(Function {
        name: name.to_string(),
        line,
    })
}

fn calls(body: &str, name: &str, method: bool) -> bool {
    let bytes = body.as_bytes();
    let needle = name.as_bytes();
    let mut index = 0;
    while index + needle.len() <= bytes.len() {
        let end = index + needle.len();
        let boundary = (index == 0 || !is_ident(bytes[index - 1]))
            && (end == bytes.len() || !is_ident(bytes[end]));
        if boundary && &bytes[index..end] == needle {
            let mut open = end;
            while open < bytes.len() && bytes[open].is_ascii_whitespace() {
                open += 1;
            }
            if open < bytes.len() && bytes[open] == b'(' {
                let before = body[..index].trim_end();
                if let Some(qualifier) = before.strip_suffix('.') {
                    if method && ends_with_token(qualifier.trim_end(), "self") {
                        return true;
                    }
                } else if let Some(qualifier) = before.strip_suffix("::") {
                    if ends_with_token(qualifier.trim_end(), "Self") {
                        return true;
                    }
                } else if !method {
                    return true;
                }
            }
        }
        index += 1;
    }
    false
}

fn ends_with_token(text: &str, token: &str) -> bool {
    text.strip_suffix(token)
        .is_some_and(|rest| !rest.as_bytes().last().is_some_and(|byte| is_ident(*byte)))
}

fn contains_token(bytes: &[u8], token: &[u8]) -> bool {
    let mut index = 0;
    while index + token.len() <= bytes.len() {
        let end = index + token.len();
        let boundary = (index == 0 || !is_ident(bytes[index - 1]))
            && (end == bytes.len() || !is_ident(bytes[end]));
        if boundary && &bytes[index..end] == token {
            return true;
        }
        index += 1;
    }
    false
}

fn matching(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = start;
    while index < bytes.len() {
        if bytes[index] == open {
            depth += 1;
        } else if bytes[index] == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
        index += 1;
    }
    None
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn blank_noise(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = bytes.to_vec();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                out[index] = b' ';
                index += 1;
            }
        } else if bytes[index..].starts_with(b"/*") {
            let mut depth = 0usize;
            while index < bytes.len() {
                if bytes[index..].starts_with(b"/*") {
                    depth += 1;
                    out[index] = b' ';
                    out[index + 1] = b' ';
                    index += 2;
                } else if bytes[index..].starts_with(b"*/") {
                    depth = depth.saturating_sub(1);
                    out[index] = b' ';
                    out[index + 1] = b' ';
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if bytes[index] != b'\n' {
                        out[index] = b' ';
                    }
                    index += 1;
                }
            }
        } else if let Some((start, end)) = raw_string(source, index) {
            blank(&mut out, start, end);
            index = end;
        } else if bytes[index] == b'"' {
            out[index] = b' ';
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    out[index] = b' ';
                    index += 1;
                    if index < bytes.len() {
                        if bytes[index] != b'\n' {
                            out[index] = b' ';
                        }
                        index += 1;
                    }
                } else if bytes[index] == b'"' {
                    out[index] = b' ';
                    index += 1;
                    break;
                } else {
                    if bytes[index] != b'\n' {
                        out[index] = b' ';
                    }
                    index += 1;
                }
            }
        } else if bytes[index] == b'\'' {
            if let Some(end) = char_literal_end(source, index) {
                blank(&mut out, index, end);
                index = end;
            } else {
                index += 1;
            }
        } else {
            index += 1;
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

fn blank(out: &mut [u8], start: usize, end: usize) {
    for byte in &mut out[start..end] {
        if *byte != b'\n' {
            *byte = b' ';
        }
    }
}

fn raw_string(source: &str, index: usize) -> Option<(usize, usize)> {
    let bytes = source.as_bytes();
    let mut start = index;
    if bytes.get(start) == Some(&b'b') && bytes.get(start + 1) == Some(&b'r') {
        start += 1;
    }
    if bytes.get(start) != Some(&b'r') {
        return None;
    }
    if index > 0 && is_ident(bytes[index - 1]) {
        return None;
    }
    start += 1;
    let mut hashes = 0usize;
    while bytes.get(start) == Some(&b'#') {
        hashes += 1;
        start += 1;
    }
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    start += 1;
    while start < bytes.len() {
        if bytes[start] == b'"'
            && (1..=hashes).all(|offset| bytes.get(start + offset) == Some(&b'#'))
        {
            return Some((index, start + hashes + 1));
        }
        start += 1;
    }
    Some((index, bytes.len()))
}

fn char_literal_end(source: &str, index: usize) -> Option<usize> {
    let rest = source.get(index + 1..)?;
    let first = rest.chars().next()?;
    if first == '\n' {
        return None;
    }
    if first == '\\' {
        let close = rest.find('\'')?;
        if close > 12 {
            return None;
        }
        return Some(index + close + 2);
    }
    let after = index + 1 + first.len_utf8();
    (source.as_bytes().get(after) == Some(&b'\'')).then_some(after + 1)
}
