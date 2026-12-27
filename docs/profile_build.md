# Profiling Rust builds

For local iteration, use the same entry point with `--local` first. This mode
keeps the checkout, installed toolchain and persistent target paths unchanged:

```sh
python3 scripts/profile_cargo_build.py --local \
  --target-dir "$PWD/target" --out /tmp/iroha-warm-baseline.json \
  --warmup 1 --repeat 5 -- check -p iroha_core --lib
```

Choose a new external report path for each run; existing reports are never
overwritten. Local mode uses `cargo_fast.sh --stable-local-metadata --incremental`,
preserves Cargo's native parallelism unless `--jobs N` is requested, and records
the Git source snapshot, pinned toolchain, command environment, exact command,
Cargo unit features and profiles, competing compiler processes and cache growth.
The [native input audit](../scripts/audit_native_source_inputs.py) runs separately.
Warm-ups are excluded from the median. For a warm no-op require a valid report,
the requested sample count, zero compiled artifacts and a stable workload.
Source or toolchain drift and failed builds invalidate the report.
If you pass `--manifest-path`, its directory and the manifest itself must
resolve inside the checkout selected by `--root`. The source inventory must
include the selected manifest and any symlink destination. A Git-ignored
project under `target/` cannot supply a measured workload.

For the direct comparison, add `--direct` before the Cargo separator and use
a fresh report path. This times the pinned Cargo executable with incremental
compilation and `VERGEN_GIT_SHA=local-fast-build`. Both modes check output
ownership before creating profiler state and again for each invocation. The
wrapper includes its own check in `elapsed_seconds`. Direct mode checks ownership
outside the timer, so its elapsed time equals `cargo_seconds`. Keep the target,
features, profile, jobs, build environment and instrumentation matched. Both
profiler modes set incremental compilation before invoking the guard and
preserve caller job and codegen limits, including a single-worker environment.

`source_check_seconds` records both full source captures for the series.
Each capture rechecks Git membership and opens every parent component
relative to a held directory descriptor. It reuses each validated path
within that operation. Where `O_DIRECTORY` enforces the directory type,
the profiler requests separate metadata only when comparing an observed
entry. It never caches a source identity between checks.
`profiler_lock_wait_seconds` measures acquisition of the profiler lock. Both
are outside the per-command timer. Each sample reports `cargo_lock_notices`
from Cargo's stderr. Cargo includes any such waits in its wall time and does
not give their duration. Inspect the logs and competing processes before
comparing runs.

Cache counts cover the selected target tree, including any nested build slots.
If temporary files or directories disappear during a scan, the profiler counts
them in `vanished_entries`. Treat growth as approximate when either scan reports
removals or another writer uses the tree. A missing or replaced target or a read error
invalidates the run. These cache observations never relax source checks.

Add `--measure-compiler` for edit-to-check experiments. It uses the maintained
per-child `wait4` instrumentation at a stable path within the target and records
compiler-unit time and peak RSS; use that same option for both comparison arms.
The initial instrumented run may need warming. Cached units receive no invented
compiler measurements. Custom compiler/wrapper overrides must be unset so the
reported Cargo and rustc binaries are the ones executed. Both local modes use
a private outer wrapper that runs only the selected compiler or measurement
launcher. The wrapper refuses a nested workspace wrapper, whose path Cargo
uses in artifact hashes and whose flags may change the output. Remove any
`build.rustc-workspace-wrapper` setting for a pinned local run.
The private wrapper's content hash appears
in `compiler_wrapper_sha256`. Cargo can reuse its own rustc discovery cache
across unchanged commands. Discovery probes and compiled artifacts are counted
separately. Keep `CARGO_CACHE_RUSTC_INFO` and Cargo configuration identical
across comparisons.

Both local modes check the selected manifest against the source inventory
and enforce target ownership. This includes Cargo's `-m PATH`, `-m=PATH`,
`-mPATH` and clustered forms such as `-qmPATH`. The isolated profiler maps
the selected manifest into its private snapshot and owns both the artifact
and intermediate build directories. Specify one manifest at most. If the
manifest is a symlink, Cargo still finds sources relative to the directory
containing the link. The profiler preserves that directory.

Local reports have the separate
`iroha-local-build-diagnostic-v1` schema and do not establish release resource or
authenticated artifact qualification. The wrapper's `CARGO_FAST_TIMINGS=1`
diagnostic switch uses Bash's timer with millisecond resolution. Cargo inherits
the same native search paths as in an untimed invocation. This avoids injecting
an SDK launcher's `CPATH` and `SDKROOT` into native dependency fingerprints.

The default isolated mode of `scripts/profile_cargo_build.py` keeps Cargo artifacts
and its report outside the checkout and never gives the
measured Cargo process the caller checkout as its working tree:

```sh
profile_dir="$(mktemp -d "${TMPDIR:-/tmp}/iroha-build-profile.XXXXXX")"
: "${IROHA_PROFILE_CARGO_HOME:?set a caller-private, offline-populated Cargo home}"
: "${IROHA_PROFILE_RUSTUP_HOME:?set a caller-private Rustup home}"
python3 scripts/profile_cargo_build.py \
  --target-dir "$profile_dir/target" \
  --out "$profile_dir/data-model.json" \
  --cargo-home "$IROHA_PROFILE_CARGO_HOME" \
  --rustup-home "$IROHA_PROFILE_RUSTUP_HOME" \
  -- build -p iroha_data_model --lib
```

Replace the Cargo arguments after `--` to measure another surface. Common
equivalents are `build --workspace`, `build -p irohad --bin iroha3d`, and
`build -p iroha_cli --bin iroha`. Only `build`, `check`, and compile-only
`test --no-run` profiles are accepted. The profiler adds Cargo's `--locked`,
`--offline`, JSON message output, timing output, and a deterministic job count
when the caller does not provide those controls. The default is one job; pass
`--jobs N` to compare a deliberately wider build lane.

The target directory, `--out` path, and explicit canonical `--cargo-home` and
`--rustup-home` roots must be outside and disjoint from the repository and one
another. The two homes must be caller-private, owned by the caller with mode
`0700`, and already contain everything needed by the offline build. PATH
entries must not be inside the checkout or either caller home.

On macOS, select Xcode's actual Git binary on PATH (locate it with
`xcrun --find git`). The `/usr/bin/git` system launcher may be terminated by
macOS when copied for private execution. The selected Git path and bytes must
match between baseline and candidate.

The macOS system shell can clear Cargo's dynamic loader paths. When the
fallback path is empty, the measurement helper supplies the pinned Rust
toolchain's library directory to the compiler child if it contains
`libLLVM.dylib`. This lets `rust-objcopy` apply the requested stripping
options. Check the compiler diagnostics as well as the exit code. A failed
strip can leave a runnable executable and only a warning.

Before measuring, the profiler creates an inode-independent source snapshot
from Git's tracked and non-ignored untracked path list. This preserves dirty
file bytes and tracked deletions. It also copies the caller Cargo home's
`registry/` and `git/` trees and the complete Rustup home into invocation-private
state. Source/cache/Rustup inventories and copies traverse below held directory
descriptors, so replacement symlinks in ancestor components cannot redirect a
read or write. Cargo runs with that source snapshot as its working directory, a
read-only source tree, writable private cache, private Rustup tree, private
HOME/tmp, and private Cargo/rustc/Git selections. Git discovery is performed
with optional locks, fsmonitor, untracked-cache, hooks, and system/global
configuration disabled. The caller source, Cargo cache, and Rustup tree are
inventoried again after the build; a change invalidates the report.

Each copied tree is bounded to 250,000 records, 4 GiB per file, 64 GiB total,
128 path components, and 4096 path bytes, and the copy must leave at least 1
GiB free. Special files, hard-linked regular files in writable caller-derived
inputs, absolute symlinks, and symlinks that escape their input root are
rejected. The target must be absent or empty for a cold measurement; pass
`--reuse-target` explicitly for a warm or no-op measurement. A reused target
may not contain hard-linked files. The initial warm-target inventory is
included in the report. The profiler never runs `cargo clean`.

Source snapshots preserve dangling relative links whose complete resolution
stays within the repository. This records missing optional native artifacts
without inventing them; any build needing one still fails. Cache and toolchain
copies require available link targets. Link resolution checks each component
before processing parent traversal, and rejects escaping chains even when the
final target is absent.

The report, adjacent `.jsonl` and `.stderr.log` transcripts, and adjacent
`.state` path must all be absent. Report files are reserved without replacement
before Cargo starts; failed-output and invocation-private-state cleanup uses
atomic quarantine exchange and rechecks the exact inode owned by this
invocation. A foreign replacement is restored when possible; otherwise cleanup
fails with its retained quarantine name instead of deleting it. Cargo
`--target-dir`, `--config`, path-like `--target` values, external
`--manifest-path`, caller-input/cache/tool path-bearing arguments, and other
output-redirection controls are rejected. An allowed relative or absolute
manifest path is canonicalized against the caller checkout and remapped into
the private source snapshot before Cargo starts.

The JSON report binds the Cargo arguments, tracked and non-ignored untracked
source tree (including tracked deletions), Git revision, `Cargo.lock`, initial
Cargo/Rustup/warm-target inventories, selected build environment and PATH, and
the resolved Cargo, Rust compiler, and Git executable paths and byte digests.
Rustup shims, including hard-linked proxies, are resolved to the actual
selected toolchain binaries. The measured Cargo/rustc/Git paths and nested
lookups for those three names select the private copies; other PATH helpers
are neither copied nor byte-authenticated. Those inputs are captured again
after Cargo exits. If any input changes during the build,
`input_validation.stable` and top-level `valid` are false and an otherwise
successful invocation exits with status 3. Never compare a report unless
`valid` is true.

The authoritative report schema is version 4. Each compiler invocation runs
through a private `RUSTC` and PATH launcher, which calls `wait4` for that exact
child. `RUSTC_WRAPPER` is unset: build scripts invoking `RUSTC` directly must also
be measured. The launcher embeds the pinned real compiler and preserves its arguments. Its peak
RSS is recorded in bytes (Darwin reports bytes; Linux reports KiB, which the
wrapper multiplies by 1024). The profiler does not use the parent process's
cumulative child high-water mark. The separate Cargo-process peak includes its
child accounting and must not be interpreted as simultaneous process-tree
memory or as an individual compiler unit's memory.

`result.compiler_measurements.compiled` contains one measurement for each
compiled Cargo artifact. It includes the package, target name/kinds/crate
types, package-relative source path, sorted features, complete Cargo profile,
compiler arguments, elapsed time, CPU time, peak RSS, and SHA-256/size identities
for the compiler and Cargo output files. Rustc's artifact diagnostics are
forwarded unchanged. Matching checks the source/manifest, crate name, features,
codegen profile, and emitted artifact bytes, including Cargo's copies of
executables. A missing or inconsistent Cargo completion message, an empty artifact inventory,
or missing, duplicate, unmatched, or changed evidence invalidates the
report and exits with status 4. The profiler entry point, measurement helper,
private launcher, and Python and shell interpreter bytes are checked for drift.
Their identities remain explicit when `--root` selects a frozen source checkout
separate from the profiler's own checkout.

The wrapper forwards Cargo's inherited jobserver descriptors to `rustc` so
measurement preserves Cargo's concurrency control. It rejects malformed,
conflicting, or unavailable descriptors before invoking the compiler. Raw
compiler records and their digest remain in the report when artifact matching
fails, for diagnosis; only reconciled `compiler_measurements` qualify as
per-unit memory evidence. A failed match does not produce a valid baseline.
Cargo's test profile flag also covers custom benchmarks with `harness = false`.
The recorder recognizes both `--test` and the exact `--cfg test` from rustc's
arguments. A feature named `test` does not set this flag.
Cargo-selected features remain distinct from compiler `cfg` features injected
by a build script. Injected features must match Cargo's `build-script-executed`
record for the exact package and compiler `OUT_DIR`; unaccounted, conflicting,
or differently owned cfg evidence invalidates the measurement.

Compiler discovery and generated-source probes have separate records from Cargo
compilation units. Source probes preserve rustc arguments, stdin and diagnostics;
record schema 3 binds the generated input by byte count and SHA-256, including
stdin, package-source files and generated `OUT_DIR` files. A real negative compiler probe
remains a negative result. An instrumentation failure always leaves a fatal
record, even if a build script ignores its exit status; it cannot qualify a
profile through a fallback configuration. Real compiler tests exercise std
probing under build, check, release and test target selection. Failed Cargo
compiler invocations also retain their own records. Cached
artifacts appear under `fresh` without an invented RSS value. A warm/no-op run
can therefore be a valid observation, but cannot establish a cold compile-unit
memory baseline. Use a fresh target for each baseline/candidate measurement;
require every governed unit to have a successful compiled measurement before
applying its memory budget. The compiler-measurement digest binds the complete
measurement inventory. Other PATH helpers and Python's standard library retain
the existing host-runtime trust boundary; the wrapper is instrumentation, not
an operating-system sandbox.

Keep the report together with its adjacent `.jsonl` Cargo message stream,
`.stderr.log`, and the Cargo timing HTML below the target directory. Compare
reports only when their input manifests differ by the intended change and the
host characteristics are suitable for the metric being compared.

`scripts/profile_cargo_build.py` is the only build-profiling entry point. Its
source and toolchain fingerprints and post-run drift check are authoritative.

The target directory and report bundle are deliberate mutable outputs. Reads
of caller inputs can still update filesystem access times on hosts that track
them. This is a path-isolation boundary, not an operating-system sandbox:
transitive build helpers found through the recorded PATH and hostile processes
with access to unrelated absolute host paths remain outside its guarantee.


## Daemon and Nexus build comparisons

Use a separate empty target for each source cut. Run the daemon first, then
reuse that target for the Nexus harness. Keep the job count fixed across cuts.
These are two Cargo invocations because test-only executor fixtures must stay
out of the production daemon.

For the 20-core Apple silicon measurements with Rust 1.99.1, use seven Cargo
jobs and the compiler allocator settings below. Keep them in a subshell so
unrelated commands do not inherit them. The allocator settings apply to
toolchains built with prefixed jemalloc. Check peak RSS again on other hosts
and toolchains. More concurrent LLVM work can push Core over 13 GiB even
with identical compiler arguments. Record competing CPU use for both builds.

```sh
(
  set -e
  CARGO_TARGET_DIR="$(mktemp -d "${TMPDIR:-/tmp}/iroha-products.XXXXXXXX")"
  export CARGO_TARGET_DIR CARGO_BUILD_JOBS=7 CARGO_FAST_TIMINGS=1 CARGO_NET_OFFLINE=true
  export _RJEM_MALLOC_CONF=narenas:2,dirty_decay_ms:200,muzzy_decay_ms:0
  scripts/cargo_fast.sh --stable-local-metadata --incremental -- \
    build --locked --profile local-release -p irohad --bin iroha3d
  scripts/cargo_fast.sh --stable-local-metadata --incremental -- \
    test --locked --profile local-release -p integration_tests --test nexus_and_streaming --no-run
)
```

Reproduce the earlier four-job runs with `CARGO_BUILD_JOBS=4` and
`_RJEM_MALLOC_CONF` unset. Treat each scheduling configuration as a separate
experiment. Offline builds require the locked dependencies in Cargo's cache.

To measure consistency under load, repeat the entire subshell with a fresh
target each time. Start each pair without a CPU-load threshold. Record every
attempt and compare the slowest command and the largest compiler process
against the budgets. Keep the paired results separate from standalone cold
builds and warm checks.

For everyday rebuilds, keep the ordinary target directory or reuse one
stable target slot for the pair. Omit the `mktemp` assignment above. To
distinguish more compilation from CPU contention, divide summed compiler
CPU seconds by wall seconds for each command. This gives the average number
of CPUs used by its compilers. A job limit does not reserve those CPUs.

The harness uses the daemon library's portable defaults, including SIMD.
On Apple targets Core requests the same `libc` traits as the harness's Unix
process library. The release bundle no longer requests the redundant
`sha2` 0.10 `std` feature. Both products still enable `digest` 0.10's `std`
I/O support. Both builds select the same data model. Core's test chain
uses the model's shared signed fixture builder with the node's committee
admission checks. The model verifier still checks the completed proof.
SCCP, Core and Torii unit tests request the model's additional test
constructors on their own dev dependencies. Those constructors stay out
of both product builds. Check both feature graphs with
`python3 -m pytest scripts/tests/daemon_nexus_reuse_test.py` using an offline
cache populated for `aarch64-apple-darwin`.

Report the second build as a follow-on. Compare Cargo units by profile, features
and dependency artifacts. A package can compile again under the same name.
Use the emitted test executable with `--list` and then `--exact` to check actual
discovery and execution. For independent cold release measurements, use the
isolated profiler with separate targets, `--jobs 1` and the same Cargo selections
with `--release` in place of `--profile local-release`. Record a compiler rejected
by the lockfile as a failed attempt and label any toolchain change separately.
The locked daemon and Nexus graphs include `bytes` 1.12.1, which requires
Rust 1.99.1. Cargo rejects both on the historical Rust 1.93.1 toolchain.
Keep the rejection and report current-toolchain release measurements
separately from the historical architecture qualification below.

Measure compiler work in consumers as well as in the defining crate. Norito
shares frame checks and archived address handling, and selects scalar readers
at compile time. The allocation guard releases its physical owner before one
concrete notification destructor runs. Core owns the block used for a certified
World snapshot while the caller supplies the response callback. Check the
aggregate model, Core and Torii for changes in elapsed time and peak RSS.
For schema registration, compare distinct type keys and replacement behavior.
For State capture, check the two encoding passes and the retained key on retry.
These paths share the map insertion and row writer across concrete types.
Generated code size can help explain a change but cannot establish a speedup.

For ordinary World tables, measure `iroha_world_tables` together with
`iroha_core`. The table crate compiles the concrete current and undo decoders,
writer initialization, resumption, publication and frozen recovery. Core
owns field order, phase checks and release custody. A Core edit can reuse
the concrete operations. Trace the actual model and table artifacts passed
to the Nexus dependencies with `--extern` when measuring follow-on builds.
Compare wall time, per-unit peak RSS and combined compiler CPU for both
products. Check that Core keeps the same field order, error paths, allocation
policies and release order. Run `cargo test --locked -p iroha_world_tables --lib`
and the Core snapshot and acquisition tests after changing the table list.

Stored and ephemeral queries share index selection and sorting by tie-break
key type. The caller still charges each row and constructs the keys before
selection. Check both sort directions, missing metadata, page boundaries
and the ephemeral path beyond the streaming prefix limit.

For model changes, compare the generated adapters in the model archive
and its consumers. The JSON tape reader, string writer and infallible
binary reader delegate to checked implementations. Rust can now instantiate
these adapters at their call sites. Include both byte and non-byte
sequence tests, instruction-pair wire comparisons and resource refusals
when validating the shared Norito paths. Lifecycle dispatch opens the
bounded work scope after wire lookup and keeps it through typed decoding
and exact payload comparison. Verify refusal and subsequent valid input
under prepaid validation.

## Cold architecture qualification

Freeze the intended baseline and candidate input trees before measuring. A
concurrent source, lockfile, toolchain, or caller-cache write invalidates the
run. Use Rust 1.93.1 and the same profiler/helper, interpreter, host architecture,
Cargo arguments, features, job count, and cache/toolchain inputs for both sides.
The refreshed candidate lockfile belongs to the candidate source identity;
it does not need to equal the historical signed lock anchor.

The following surfaces use their ordinary portable production features; Core's
explicit test feature includes the full Core test targets, and the native
privacy bridge uses its production feature. They compile tests without running
them. Set the four external paths below, then run one surface at a time. Give
the baseline and candidate different output roots, and keep every target and
report path absent until its own cold run.

```sh
: "${IROHA_PROFILE_SOURCE_ROOT:?set the frozen source checkout}"
: "${IROHA_PROFILE_OUTPUT_ROOT:?set an external output directory}"
: "${IROHA_PROFILE_CARGO_HOME:?set a private populated offline Cargo home}"
: "${IROHA_PROFILE_RUSTUP_HOME:?set a private populated Rustup home}"

profile_surface() {
  iroha_profile_surface="$1"
  shift
  python3 scripts/profile_cargo_build.py \
    --root "$IROHA_PROFILE_SOURCE_ROOT" \
    --target-dir "$IROHA_PROFILE_OUTPUT_ROOT/$iroha_profile_surface-target" \
    --out "$IROHA_PROFILE_OUTPUT_ROOT/$iroha_profile_surface.json" \
    --cargo-home "$IROHA_PROFILE_CARGO_HOME" \
    --rustup-home "$IROHA_PROFILE_RUSTUP_HOME" \
    --jobs 1 --label "$iroha_profile_surface" -- "$@"
}

profile_surface sdk build -p iroha --lib
profile_surface model build -p iroha_data_model --lib
profile_surface core-tests test -p iroha_core --features iroha-core-tests
profile_surface torii-tests test -p iroha_torii
profile_surface daemon-release build --release -p irohad --bin iroha3d
profile_surface native-bridge-release build --release -p connect_norito_bridge \
  --lib --features privacy-production-enabled
profile_surface javascript-native-release build --release -p iroha_js_host --lib
```

Use a Unix host with `wait4` and enough physical memory for the source being
measured plus Cargo/linker/OS overhead. An initial baseline may exceed the
13 GiB release ceiling; that ceiling is an acceptance limit, not a prediction
of the current build's peak. Reserve sufficient disk for an independent source
snapshot, the selected Cargo cache, the complete Rustup home and each retained
target. The copy limits and mandatory 1 GiB free-space
reserve above are preflight bounds, not a prediction of build-output size;
measure the source/cache/toolchain sizes and reserve additional output space
before starting. Populate all target-specific dependencies and toolchains in
the private homes before the offline run. Cross-target/native SDK release
qualification also requires its actual platform toolchain and target-specific
feature selection; the host bridge commands above do not certify other slices.

Per-unit RSS recording does not itself qualify the redesign or change the
13 GiB release ceiling. Real source-bound baseline/candidate captures, the
comparison against the approved per-unit budgets, and the existing sealed
release artifact/identity gates are still required. Disposable compiler tests
and source inspection cannot substitute for those measurements.

## Measured memory acceptance

`scripts/check_compile_memory_budget.py` compares reports from the authoritative
profiler without running Cargo. `ci/compile_memory_budgets.json` pins complete
baseline report, input and measurement digests. Four surfaces have measured
baselines; Core/Torii tests and daemon release remain explicitly pending because
their frozen builds fail. A pending surface cannot pass complete qualification.

For each retained package/target/source/features/profile identity, the exact
baseline compiler peak is its candidate byte limit. Cargo may compile that
identity through more than one dependency graph; the checker preserves the
invocation count and uses the largest measured peak. Every invocation remains
bound by the profiler's measurement digest. The comparison emits the concrete
byte limit and observed peak for every identity. It rejects cached/missing
measurements, failed builds, unstable seals and unreviewed new units. New
identities need explicit byte limits and compiler controls in `introduced_units`;
these cannot override existing limits. Removed dependencies are reported.

All four model packages must also stay below 75% of the surface's heavy-model
baseline, including newly introduced model crates. The ordinary model surface
therefore requires at most **9,956,524,032 bytes** per model compilation, across
all target kinds. Every release compiler invocation, including successful and
legitimate negative capability probes, retains the **13,958,643,712-byte
(13-GiB)** ceiling. Probes keep their own source identity and are not assigned
invented Cargo units. Model target optimization must remain unchanged; build
scripts retain their separate compiler profile. The comparator also checks
codegen options, cfgs and sysroot settings absent from Cargo's profile fields,
including rustc's long and shorthand option spellings.
Changing optimization requires separate memory/runtime qualification and a
reviewed measurement contract; new-unit limits cannot silently authorize it.

Run both profiles on the policy's pinned runner with the same toolchain,
profiler/helper, interpreter, cache inputs, Cargo selection, environment and job
count. Private toolchain directory locations may differ; their executable and
launcher bytes and version identities must match. The report records platform
identity, but does not attest physical runner identity: the scheduling workflow
must enforce that and supply the runner name. Candidate report hashes must come
from the trusted artifact manifest. Digest validation is not a replacement for
signed release provenance.

For a focused comparison:

```sh
python3 scripts/check_compile_memory_budget.py --surface model \
  --baseline /profiles/baseline/model.json \
  --candidate /profiles/candidate/model.json \
  --candidate-sha256 "$IROHA_CANDIDATE_MODEL_REPORT_SHA256" \
  --runner architecture-macos-arm64-128g-20260906 > /profiles/model-comparison.json
```

Complete qualification uses `--suite /profiles/candidate-suite.json`. Its sole
schema contains `schema_version: 1`, `runner`, `candidate` and `reports`.
`candidate` declares the expected `source_sha256`, `execution_source_sha256`,
`cargo_lock_sha256` and `git_revision`. `reports` maps every surface name in the
policy to `baseline`, `candidate` and `candidate_sha256`; paths are relative to
the suite manifest or absolute. All candidate reports must bind the same source,
execution snapshot, lockfile and revision. Missing/pending surfaces and invalid
reports return exit 2; any measured budget violation returns exit 1. Only a
complete passing comparison returns exit 0. Focused comparisons qualify only
their named surface.

The 43 focused tests use synthetic reports for acceptance logic. Separately,
all four real measured baselines have been passed through the checker as
negative candidates and correctly fail the model/release limits. No measured
candidate improvement or full architecture qualification is claimed. Pinned-runner
CI execution, failed baseline repair and comparable candidate profiles remain
required.
