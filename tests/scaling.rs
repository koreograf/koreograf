#![cfg(feature = "test-helpers")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "the scaling tests use fixed fixture sizes and long arrange blocks"
)]

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use koreograf::bench::{
    build_cache, cache_total, ActivityFixture, ConstructedFixture, EventFixture, HostPageFixture,
    InventoryListFixture, InventoryParseFixture, JobListFixture, LogFixture,
};
use tempfile::TempDir;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poison| poison.into_inner())
}

const RUNS: usize = 5;
const MAX_RATIO: f64 = 3.0;

fn median(mut op: impl FnMut()) -> Duration {
    let mut samples: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            op();
            start.elapsed()
        })
        .collect();
    samples.sort();
    samples.get(RUNS / 2).copied().unwrap_or_default()
}

fn assert_linear(small: impl FnMut(), large: impl FnMut()) {
    let base = median(small).as_secs_f64().max(0.000_001);
    let grown = median(large).as_secs_f64();
    let ratio = grown / base;
    assert!(
        ratio < MAX_RATIO,
        "doubling the input grew the run time by {ratio:.2}x"
    );
}

fn median_prepared<T>(mut setup: impl FnMut() -> T, mut op: impl FnMut(&mut T)) -> Duration {
    let mut samples: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let mut item = setup();
            let start = Instant::now();
            op(&mut item);
            start.elapsed()
        })
        .collect();
    samples.sort();
    samples.get(RUNS / 2).copied().unwrap_or_default()
}

fn assert_prepared_linear<T, U>(
    mut small_setup: impl FnMut() -> T,
    mut small_op: impl FnMut(&mut T),
    mut large_setup: impl FnMut() -> U,
    mut large_op: impl FnMut(&mut U),
) {
    let base = median_prepared(&mut small_setup, &mut small_op)
        .as_secs_f64()
        .max(0.000_001);
    let grown = median_prepared(&mut large_setup, &mut large_op).as_secs_f64();
    let ratio = grown / base;
    assert!(
        ratio < MAX_RATIO,
        "doubling the input grew the run time by {ratio:.2}x"
    );
}

#[test]
fn constructed_apply_grows_linearly() {
    let _serial = serial();
    let small = ConstructedFixture::new(5_000, 5, 2_500);
    let large = ConstructedFixture::new(10_000, 5, 5_000);
    assert_linear(
        || {
            let _ = small.apply();
        },
        || {
            let _ = large.apply();
        },
    );
}

#[test]
fn inventory_parse_grows_linearly() {
    let _serial = serial();
    let small = InventoryParseFixture::new(8_000, 10);
    let large = InventoryParseFixture::new(16_000, 10);
    assert_linear(
        || {
            let _ = small.parse();
        },
        || {
            let _ = large.parse();
        },
    );
}

#[test]
fn inventory_pages_grow_linearly() {
    let _serial = serial();
    let small = HostPageFixture::new(2_000, 50);
    let large = HostPageFixture::new(4_000, 50);
    assert_linear(
        || {
            let _ = small.page();
        },
        || {
            let _ = large.page();
        },
    );
    let small = InventoryListFixture::new(50, 100).expect("inventory list fixture");
    let large = InventoryListFixture::new(100, 100).expect("inventory list fixture");
    assert_linear(
        || {
            let _ = small.summary();
        },
        || {
            let _ = large.summary();
        },
    );
}

#[test]
fn job_list_grows_linearly() {
    let _serial = serial();
    let small = JobListFixture::new(5_000).expect("job list fixture");
    let large = JobListFixture::new(10_000).expect("job list fixture");
    assert_linear(
        || {
            let _ = small.list();
        },
        || {
            let _ = large.list();
        },
    );
}

#[test]
fn job_output_grows_linearly() {
    let _serial = serial();
    let small = EventFixture::new(20_000).expect("event fixture");
    let large = EventFixture::new(40_000).expect("event fixture");
    assert_linear(
        || {
            let _ = small.output();
        },
        || {
            let _ = large.output();
        },
    );
}

#[test]
fn activity_prune_grows_linearly() {
    let _serial = serial();
    assert_prepared_linear(
        || ActivityFixture::new(5_000).expect("activity fixture"),
        |fixture| fixture.prune(100).expect("activity prune"),
        || ActivityFixture::new(10_000).expect("activity fixture"),
        |fixture| fixture.prune(100).expect("activity prune"),
    );
}

#[test]
fn job_log_prune_grows_linearly() {
    let _serial = serial();
    assert_prepared_linear(
        || LogFixture::new(2_000, 5).expect("log fixture"),
        |fixture| {
            let _ = fixture.prune(2_000);
        },
        || LogFixture::new(4_000, 5).expect("log fixture"),
        |fixture| {
            let _ = fixture.prune(4_000);
        },
    );
}

#[test]
fn cache_size_walk_grows_linearly() {
    let _serial = serial();
    let small_dir = TempDir::new().expect("cache temp dir");
    build_cache(small_dir.path(), 1, 2_000).expect("cache files");
    let large_dir = TempDir::new().expect("cache temp dir");
    build_cache(large_dir.path(), 1, 4_000).expect("cache files");
    assert_linear(
        || {
            let _ = cache_total(small_dir.path(), "team-0");
        },
        || {
            let _ = cache_total(large_dir.path(), "team-0");
        },
    );
}

#[test]
fn constructed_evaluations_match_the_host_rule_product() {
    let _serial = serial();
    let fixture = ConstructedFixture::new(10, 10, 5);
    koreograf::reset_constructed_evaluation_count();
    fixture.apply().expect("constructed apply");
    assert_eq!(
        koreograf::constructed_evaluation_count(),
        10 * fixture.rules(),
        "the constructed path ran each rule a different number of times"
    );
}

#[test]
fn inventory_list_parses_each_inventory_once() {
    let _serial = serial();
    let fixture = InventoryListFixture::new(30, 20).expect("inventory list fixture");
    koreograf::reset_inventory_parse_count();
    let _ = fixture.summary();
    assert_eq!(koreograf::inventory_parse_count(), 30);
}

#[test]
fn job_list_returns_a_bounded_page_and_the_team_total() {
    let _serial = serial();
    let fixture = JobListFixture::new(100).expect("job list fixture");
    let (shown, total) = fixture.list().expect("job list");
    assert_eq!(shown, 50);
    assert_eq!(total, 100);
}

#[test]
fn job_event_page_visits_a_bounded_number_of_rows() {
    let _serial = serial();
    let fixture = EventFixture::new(50_000).expect("event fixture");
    assert_eq!(fixture.page().expect("event page"), 2_001);
}

#[test]
fn activity_insert_and_prune_count_the_rows_they_touch() {
    let _serial = serial();
    let mut fixture = ActivityFixture::new(10).expect("activity fixture");
    for _ in 0..5 {
        fixture.insert_one().expect("activity insert");
    }
    assert_eq!(fixture.count().expect("activity count"), 15);
    fixture.prune(10).expect("activity prune");
    assert_eq!(fixture.count().expect("activity count"), 10);
}

#[test]
fn job_log_prune_reports_every_inserted_row() {
    let _serial = serial();
    let fixture = LogFixture::new(20, 10).expect("log fixture");
    let (jobs, events) = fixture.prune(20).expect("log prune");
    assert_eq!(jobs, 20);
    assert_eq!(events, 200);
}

#[test]
fn cache_totals_walk_the_cache_once_per_call() {
    let _serial = serial();
    let dir = TempDir::new().expect("cache temp dir");
    build_cache(dir.path(), 1, 20).expect("cache files");
    koreograf::reset_cache_walks_for_test("team-0");
    for _ in 0..3 {
        let _ = cache_total(dir.path(), "team-0");
    }
    assert_eq!(koreograf::cache_walks_for_test("team-0"), 3);
}
