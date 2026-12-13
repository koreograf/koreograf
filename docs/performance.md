# Performance checks

Koreograf has two checks for its slow paths: benches and scaling tests. Neither
check uses an absolute time limit in pull request CI, so a slow runner cannot
fail a build.

## Run the benches

The bench target needs the `test-helpers` feature. Run all benches with:

```bash
cargo bench --features test-helpers
```

The bench target is `benches/hot_paths.rs`. It uses `criterion` without its
plot and parallel features. The target makes synthetic data in memory or in a
temporary directory. It covers:

- constructed inventory evaluation
- static inventory parse and the inventory list and host pages
- the job list query and count
- the job event page and the job output render
- activity insert and prune
- job log retention
- the cache size walk

The benches take several minutes. They do not gate a pull request. To run them
on GitHub Actions, select the `benches` workflow in the Actions tab and start it
with **Run workflow**. The workflow has only `workflow_dispatch`.

## Run the scaling tests

The normal test command runs the scaling tests:

```bash
cargo test --workspace --all-features
```

`tests/scaling.rs` holds the scaling tests. A test runs one operation five times
at an input size and five times at double that size. It compares the median run
times. The test fails when the larger median is three times the smaller median
or more. Such growth shows a nested loop or another superlinear step.

Some tests count operations instead of time. They count parses, constructed
evaluations, cache walks, and rows. A count that does not match the input size
fails the test.

The tests use small synthetic inputs. They run with the debug test profile.
