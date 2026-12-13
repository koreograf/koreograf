#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "the bench harness stops with a clear message when a fixture fails"
)]

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use koreograf::bench::{
    build_cache, cache_total, ActivityFixture, ConstructedFixture, EventFixture, HostPageFixture,
    InventoryListFixture, InventoryParseFixture, JobListFixture, LogFixture,
};
use tempfile::TempDir;

fn constructed(c: &mut Criterion) {
    let fixture = ConstructedFixture::new(900, 100, 900);
    c.bench_function("constructed_apply", |b| {
        b.iter(|| black_box(fixture.apply()))
    });
}

fn inventory_parse(c: &mut Criterion) {
    let fixture = InventoryParseFixture::new(2_000, 50);
    c.bench_function("inventory_parse", |b| b.iter(|| black_box(fixture.parse())));
}

fn inventory_pages(c: &mut Criterion) {
    let host_page = HostPageFixture::new(2_000, 50);
    c.bench_function("inventory_host_page", |b| {
        b.iter(|| black_box(host_page.parse_and_page()))
    });
    let list = InventoryListFixture::new(100, 100).expect("inventory list fixture");
    c.bench_function("inventory_list", |b| b.iter(|| black_box(list.summary())));
}

fn job_list(c: &mut Criterion) {
    let fixture = JobListFixture::new(10_000).expect("job list fixture");
    c.bench_function("job_list_query_and_count", |b| {
        b.iter(|| black_box(fixture.list()))
    });
}

fn job_events(c: &mut Criterion) {
    let page = EventFixture::new(50_000).expect("event page fixture");
    c.bench_function("job_event_page", |b| b.iter(|| black_box(page.page())));
    let output = EventFixture::new(50_000).expect("event output fixture");
    c.bench_function("job_output_render", |b| {
        b.iter(|| black_box(output.output()))
    });
}

fn activity(c: &mut Criterion) {
    c.bench_function("activity_insert", |b| {
        b.iter_batched(
            || ActivityFixture::new(50).expect("activity insert fixture"),
            |mut fixture| {
                let _ = black_box(fixture.insert_one());
            },
            BatchSize::SmallInput,
        )
    });
    c.bench_function("activity_prune", |b| {
        b.iter_batched(
            || ActivityFixture::new(5_000).expect("activity prune fixture"),
            |fixture| {
                let _ = black_box(fixture.prune(100));
            },
            BatchSize::LargeInput,
        )
    });
}

fn log_retention(c: &mut Criterion) {
    c.bench_function("job_log_prune", |b| {
        b.iter_batched(
            || LogFixture::new(200, 10).expect("log retention fixture"),
            |fixture| {
                let _ = black_box(fixture.prune(200));
            },
            BatchSize::LargeInput,
        )
    });
}

fn cache_walk(c: &mut Criterion) {
    let dir = TempDir::new().expect("cache temp dir");
    build_cache(dir.path(), 1, 5_000).expect("cache files");
    c.bench_function("cache_size_walk", |b| {
        b.iter(|| black_box(cache_total(dir.path(), "team-0")))
    });
}

criterion_group!(
    hot_paths,
    constructed,
    inventory_parse,
    inventory_pages,
    job_list,
    job_events,
    activity,
    log_retention,
    cache_walk
);
criterion_main!(hot_paths);
