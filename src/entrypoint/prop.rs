#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::string::string_regex;

use super::*;

#[derive(Clone, Debug)]
enum Op {
    Dir {
        name: String,
        nested: bool,
    },
    File {
        name: String,
        nested: bool,
    },
    Link {
        name: String,
        nested: bool,
        target: u8,
    },
}

fn name() -> impl Strategy<Value = String> {
    string_regex("[a-d]{1,2}").expect("valid name regex")
}

fn op() -> impl Strategy<Value = Op> {
    (0u8..3, name(), any::<bool>(), 0u8..6).prop_map(|(kind, name, nested, target)| match kind {
        0 => Op::Dir { name, nested },
        1 => Op::File { name, nested },
        _ => Op::Link {
            name,
            nested,
            target,
        },
    })
}

fn relative(name: &str, nested: bool, index: usize) -> PathBuf {
    let top = format!("{name}-{index}");
    if nested {
        PathBuf::from(top).join(format!("child-{index}"))
    } else {
        PathBuf::from(top)
    }
}

fn apply(root: &Path, outside: &Path, index: usize, op: &Op) {
    let path = match op {
        Op::Dir { name, nested } | Op::File { name, nested } => relative(name, *nested, index),
        Op::Link {
            name,
            nested,
            target: _,
        } => relative(name, *nested, index),
    };
    let full = root.join(&path);
    if let Some(parent) = full.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match op {
        Op::Dir { .. } => {
            let _ = fs::create_dir_all(&full);
        }
        Op::File { .. } => {
            let _ = fs::write(&full, b"inside");
        }
        Op::Link { target, .. } => {
            let _ = fs::remove_file(&full);
            let link_target = match target {
                0 => outside.to_path_buf(),
                1 => outside.join("secret"),
                2 => outside.join("missing"),
                3 => PathBuf::from("../outside"),
                4 => PathBuf::from(format!("loop-{index}")),
                _ => PathBuf::from(format!("{index}")),
            };
            let _ = symlink(link_target, &full);
        }
    }
}

fn directories(root: &Path) -> Vec<String> {
    fn visit(root: &Path, current: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.file_type().is_dir() {
                continue;
            }
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            if let Some(name) = relative.file_name() {
                out.push(name.to_string_lossy().into_owned());
            }
            visit(root, &path, out);
        }
    }
    let mut out = Vec::new();
    visit(root, root, &mut out);
    out.sort();
    out
}

fn walk_and_check(ops: &[Op]) {
    let base = tempfile::tempdir().expect("temp dir");
    let root = base.path().join("data");
    let outside = base.path().join("outside");
    fs::create_dir_all(&root).expect("root");
    fs::create_dir_all(&outside).expect("outside");
    fs::write(outside.join("secret"), b"outside").expect("outside file");

    for (index, op) in ops.iter().enumerate() {
        apply(&root, &outside, index, op);
    }

    let expected = directories(&root);
    let mut visited = Vec::new();
    let mut dir = open_dir(&root).expect("root dir");
    let uid = nix::unistd::Uid::current().as_raw();
    let gid = nix::unistd::Gid::current().as_raw();
    let mut hook = |_: &nix::dir::Dir, name: &std::ffi::CStr| {
        visited.push(name.to_string_lossy().into_owned());
    };
    walk_tree(&mut dir, None, uid, gid, &mut hook).expect("walk");
    visited.sort();

    assert_eq!(visited, expected);
    assert_eq!(
        fs::read(outside.join("secret")).expect("outside file"),
        b"outside"
    );
    let outside_entries = fs::read_dir(&outside)
        .expect("outside dir")
        .flatten()
        .count();
    assert_eq!(outside_entries, 1);
}

proptest! {
    #[test]
    fn the_walk_visits_each_directory_once_and_never_follows_a_symlink(ops in vec(op(), 0..14)) {
        walk_and_check(&ops);
    }
}
