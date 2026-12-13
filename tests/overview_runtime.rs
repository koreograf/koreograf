#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests use fixed fixture paths"
)]

#[path = "common/mod.rs"]
mod common;

use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant};

use axum::http::StatusCode;

use common::*;

struct PathGuard {
    previous: Option<OsString>,
}

impl PathGuard {
    fn prepend(dir: &Path) -> Self {
        let previous = std::env::var_os("PATH");
        let mut paths = vec![dir.to_path_buf()];
        if let Some(old) = &previous {
            paths.extend(std::env::split_paths(old));
        }
        let joined = std::env::join_paths(paths).expect("joined PATH");
        std::env::set_var("PATH", joined);
        Self { previous }
    }
}

impl Drop for PathGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
    }
}

#[cfg(unix)]
fn slow_runtime(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let bin = dir.join("docker");
    std::fs::write(&bin, "#!/bin/sh\nsleep 5\nexit 0\n").expect("fake runtime");
    let mut perms = std::fs::metadata(&bin)
        .expect("runtime metadata")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&bin, perms).expect("runtime mode");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn overview_answers_before_a_slow_runtime_probe_finishes() {
    let harness = TestApp::boot("overview-runtime", Options::default());
    let (cookie, team) = harness.sign_in().await;
    let bin_dir = temp_dir("overview-runtime-bin");
    slow_runtime(&bin_dir);
    let _path = PathGuard::prepend(&bin_dir);

    let started = Instant::now();
    let (status, body, _) = call_cookie(
        &harness.app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    let elapsed = started.elapsed();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        elapsed < Duration::from_secs(3),
        "overview waited {elapsed:?} for the runtime probe"
    );
}
