# Coding rules

These rules apply to every Rust change. Read this page before you change code. The rules adapt the NASA/JPL Power of 10 to this repository. They also take two process ideas from ECSS-E-ST-40C.

## Rules

### 1. Keep control flow simple

Do not use recursion. Keep one entry and one exit where you can. Split a long branch into a function. Use a loop with an explicit stack or queue for a tree or graph walk, and bound its depth and entry count.

`tests/no_recursion.rs` scans `src/` and fails when a function calls itself. It skips `prop.rs` and `tests.rs`. The inventory group walks in `src/features/inventories/service.rs` stay on the allowlist until [#918](https://github.com/koreograf/koreograf/issues/918) lands. A deliberate exception needs a comment that names its bound; add the file and function to that allowlist only with the comment.

### 2. Bound work in the job runner

Bound every loop in the job runner. Set a timeout for every external call. Set a limit for retries. Limit the output size that you keep and show.

### 3. Keep functions short

The Clippy `too_many_lines` limit is 60 lines. The `cognitive_complexity` limit is 30. `clippy.toml` sets both thresholds. `Cargo.toml` denies both lints. Split a function when the split removes complexity. Prefer less code.

### 4. Keep variables in the smallest scope

Declare a variable near its first use. Do not keep state that a shorter scope can hold.

### 5. Check every result

Do not use `unwrap`, `expect`, `panic!`, `todo!`, or code that `clippy::indexing_slicing` rejects in non-test code. Return an error or handle the error. Use `#[must_use]` only where dropping a result is a bug.

### 6. Assert invariants

Use `debug_assert!` for an invariant that the types do not enforce. Add each invariant to [`docs/invariants.md`](invariants.md) with the enforcing symbol and the test. Update the table when you change a listed path. A new implicit rule adds a row.

### 7. Do not use unsafe code

`unsafe_code = "forbid"` stays set. Do not add `unsafe`.

### 8. Use macros only for real duplication

Add a macro when it removes repeated code. Do not add a macro for one call site or for style.

### 9. Build with Clippy

Run this command before you commit:

```bash
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

Treat a warning as an error.

### 10. Review critical paths with more care

The critical paths are secrets, authentication, and job execution. Use a stricter review on these paths. Name the data that can leak. Check the failure path, the error message, and the log line.

## Limits from the source standards

### Power of 10

The Power of 10 rule "no dynamic allocation after init" is not adopted. Axum and the database clients allocate memory at run time. A rule against allocation would not work here.

### ECSS-E-ST-40C

This repository takes two ideas from ECSS-E-ST-40C:

- Map each requirement and invariant to a test. [`docs/invariants.md`](invariants.md) holds the map.
- Apply stricter rules to the critical paths. The critical paths are secrets, authentication, and job execution.

## Security review

Use the [OWASP Application Security Verification Standard (ASVS)](https://owasp.org/www-project-application-security-verification-standard/) as a checklist for the API and the web UI. Use the level that fits the change. This repository does not require ASVS certification.
