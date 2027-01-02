# Intel arithmetic execution

On 2026-10-31 the current shared `iroha_fhe` kernels executed AVX2 on the Intel
Core i7-11800H under WSL2 (Linux `6.18.54.1-microsoft-standard-WSL2`, Microsoft
hardware virtualization). Rust was `1.99.1 (58cf8f9c3 2026-10-13)`, host
`x86_64-unknown-linux-gnu`, LLVM 23.1.1. The host exposes AVX2 and SHA-NI.

These are component correctness results. They do not refresh the separately
recorded native Windows/MSVC images, qualify bare-metal operating-system behavior,
replace the Xeon Silver 4310 or Xeon Gold 6430 baselines, or qualify a shipping
release, Metal/CUDA or whole-node determinism.

The checkout baseline was `54f4c647e9` plus the current working tree. After the
shared Norito/schema cleanup settled, the focused commands below were rerun.
The 56-file FHE owner/build-input inventory has SHA-256
`55453b176fd498a24743fd1a315575706af897f600fd0d4dc987f1a91ff766a1`;
the 938-file IVM inventory has SHA-256
`5ac544927ea9181cb7049972cf50d63c7faba6a04903b754dbe3cac0e8d4c66d`.
Each covers that crate's owned source/tests/fixtures (including added sources),
root build manifests/configuration and the local build wrapper. These are not
complete transitive-dependency custody inventories. Digests use sorted
`relative-path + NUL + file-sha256 + newline` records.

Full inventories, compiler/host identity, command logs, terminal results and
binary/log digests remain untracked under
`dist/intel-platform/current-20261031/`, in `fhe-evidence.json` and
`ivm-evidence.json`. They are local execution evidence, not signed release pins.

Each command used the prefix
`scripts/cargo_fast.sh --target-slot intel-platform --stable-local-metadata --incremental --jobs 2 --`.

| Cargo command | Result |
| --- | --- |
| `test --locked -p iroha_fhe --lib accel::tests::required_avx2_execution -- --ignored --exact --nocapture` | 1 passed; requires selected AVX2 before executing direct kernel parity checks. |
| `test --locked -p iroha_fhe --lib --test canonical_vectors --test clearing --test rns_chain_vectors` | 171 unit, 9 canonical-vector, 7 clearing and 4 RNS-chain tests passed; the explicit hardware qualifier is ignored in this ordinary suite. |
| Same suite with `--no-default-features` | The same 191 tests passed with scalar production dispatch. |
| Explicit qualifier with `--no-default-features` | Expected rejection: `Scalar != Avx2`, Cargo exit 101. Scalar-only builds cannot qualify AVX2. |

Direct checks cover addition, subtraction, products, scalar products and cyclic
NTT, including modulus boundaries, zeroes, carries, non-lane-aligned tails and
transform lengths through 1,024. Independent arbitrary-precision arithmetic
backs the canonical vectors. The mandatory test refuses a portable lane model
or scalar fallback. Logs use `final-required-avx2.log`, `final-simd.log`,
`final-scalar.log` and `final-required-avx2-scalar-refusal.log`.

## IVM SHA-NI execution

The final-source production-path gate also passed:

```sh
scripts/cargo_fast.sh --target-slot intel-platform --stable-local-metadata --incremental --jobs 2 -- test --locked -p ivm --lib vector::sha256_cpu::tests::required_x86_sha_ni_executes_production_path_and_matches_scalar -- --ignored --exact --nocapture
```

Its isolated child emitted `IVM_NATIVE_SHA256_RECEIPT architecture=x86_64
completed_blocks=462`. The test counts actual native completions, compares
compression states and padded messages against scalar/independent references,
and checks scalar and file-policy opt-outs. The passing binary has SHA-256
`e3101ab6df66c63130a9492a09fddba9d389c9f54e9b4f9ad25439e9268f088a`.
The current log is `final-ivm-sha-ni.log`; compiler warnings were retained, so
this is not a strict IVM lint result.

The native workflow now uses the repository's Rust version, triggers on IVM
changes, requires a nonempty AVX2 result, and requires the SHA-NI receipt on its
Linux/Windows runners. Missing instructions fail that gate. Intel Mac runners
retain their AVX2/scalar scope; SHA-NI support is not assumed.

## Benchmark policy controls

The existing IVM policy is exercised through a benchmark-only helper shared by
the IVM and ISI gas benches. Three grouped integration controls pass, including
invalid-setting refusal in an isolated process. Both the scalar and runtime IVM
smokes pass all 37 cases and emit identical arithmetic gas denominators. The
scalar receipt selects `Scalar` with SIMD/Metal/CUDA disabled; the runtime
receipt selects `Avx512` on this host. Selection is not evidence that the
arithmetic workloads executed vector instructions, and the helper controls only
IVM, not other libraries' dispatch. See the [calibration ledger](../../specs/confidential_assets_calibration.md)
for the exact scope and remaining neutral-profile requirements. These concurrent
development-host smokes provide no timing baseline.

The current ISI fixture also passes all eight Criterion smoke cases under both
policies, with identical per-case gas quotes. Its five `bench_repro` regressions
pass, including immutable genesis authority, domain-owned asset registration,
role delegation and one-shot callback rollback. The command is
`cargo bench --locked --profile dev -p iroha_core --features bench,iroha-core-tests --bench isi_gas_calibration -- --test`,
run once for each policy. The component invocation owner grants no Network or
block-publication authority. Exact commands, executable hashes and emitted
quotes are retained in
`dist/linux-native-consumers-20261031/iroha-linux-isi-gas-final-result.json`.
The final run binds one unchanged image (`8eaaf28e…`) and 2,447 selected inputs;
the eight gas quotes total 33,979 under either policy.
These development-profile checks leave the named Xeon timing baselines open.
