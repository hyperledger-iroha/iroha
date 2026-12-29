# Profiling Rust builds

Use the repository profiler to measure a cold or warm build without deleting
the normal Cargo cache:

```sh
profile_dir="$(mktemp -d /tmp/iroha-build-profile.XXXXXX)"
./scripts/profile_build.sh data-model \
  --target-dir "$profile_dir/target" \
  --output "$profile_dir/data-model.json"
```

The available scenarios are `default`, `data-model`, `daemon`, `cli`, and
`workspace`. `default` measures the ordinary shipping-leaf developer build;
`workspace` remains the exhaustive all-member validation build.
Each runs Cargo with `--locked --timings` and its JSON message format. The
report records wall time, child CPU time, aggregate peak resident memory for
Cargo's process tree, and fresh versus rebuilt `compiler-artifact` units. Its
`target_bytes` counter covers regular, non-symlink build artifacts but excludes
`cargo-timings/`, so HTML report churn does not look like artifact growth.
Cargo's HTML report remains available below the selected target directory.

The target directory is mandatory and must be empty for a cold measurement.
Pass `--reuse` explicitly for a warm or no-op measurement. The profiler never
runs `cargo clean`, so it cannot erase a developer's normal artifacts. Omit
`--jobs` to measure Cargo's native jobserver; pass `--jobs N` only when
comparing a deliberately constrained lane. The `target_was_empty` field records
whether Cargo started with an empty target directory; a reused but empty
directory is still a cold measurement.

Compare results from the same toolchain, feature surface, scenario, and host.
Schema version 2 records verbose Cargo and Rust versions, the Git revision,
whether the worktree is dirty, and a content-sensitive dirty-tree fingerprint
covering tracked diffs and non-ignored untracked files. It also records a
deliberate allowlist of compilation-affecting environment variables and hashes
both that environment and the complete build identity. Registry credentials,
the profiler's isolated `CARGO_TARGET_DIR`, and unrelated process environment
variables are not recorded. Compare `build_fingerprint_sha256` first; when it
differs, inspect the explicit inputs before treating timing or artifact changes
as a regression.

The stable `measurement_method` object defines the scope and units of every
counter. Preserve it with the measurement JSON so later tooling can reject or
normalize reports produced with different semantics.
