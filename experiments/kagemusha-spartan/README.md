# KAGEMUSHA Spartan experimental backend

> The [historical output index](LOCAL_ARTIFACTS.md) identifies the original local files cited here. The checkout excludes those files.

This crate implements the KAGEMUSHA proof engine, Payment codec and native
custody integration used by the Iroha Swift and Kotlin wallets. The registered
five-family profile covers Bootstrap, Control, Send, Receive and ArchiveSent.
Control covers Load, RefreshTimeAnchor and Unload. ArchiveSent removes a
confirmed outgoing Payment from the payer’s pending set and preserves its
balance. The app opens the generation selected by its signed installation.
Existing funded wallets retain the generation and custody already bound to them.

The profile uses the future 532-byte credential body (596 bytes with its signature)
and 30-field monetary Core. The installed credential generation remains separate.
An authenticated experimental credential and program bundle are required; installing
public verifier programs cannot convert an existing credential or wallet state.

[DESIGN.md](DESIGN.md) consolidates the construction, its assumptions and the
source-bound validation status. This README covers the current implementation and
how to run it; historical research measurements do not establish complete-backend
or physical-device performance.

## Complete proof path

Each operation produces a linked Pallas/Vesta Spartan pair under a fixed program
for its operation kind. The primary relation authenticates the credential,
certificate, hardware receipt, exact state and monetary transition. The secondary
relation completes the cycle's recursive checks. Send irreversibly debits the
amount plus fee and binds one receiver. Receive binds the original incoming
Payment and derives credit or Burn from its actual total proof-verification result.
Fresh Receive admission requires credit before hardware selection. Recovery verifies
the recorded outcome of an already selected Receive, including a historical Burn.
Load additionally verifies canonical Sumeragi finality against the installed
signed genesis and exact ordinary Load receipt.

Acceptance checks both scalar/point proofs, both accumulated matrix claims, and
both own and inherited generator claims. A linked proof alone is insufficient.
The five-family compiler stabilizes ten public programs, one per family on
each curve. It then proves a fresh monetary history and reimports the published
programs against their registered digests. The four-family profile has eight
programs. Both profiles bind proof verification to the installed manifest.

Native proof masks and pair-binding masks use fresh OS entropy. Explicit test
replay can supply deterministic entropy. The public program format contains
verification instructions and constants, excluding private witness arrays and
witness-producing closures. The installer authenticates the selected program digests
against a manifest signed by the root-certified Artifact key. Manifest v4 selects
two full-width LogUp challenges and the bounded program encoding. Its source and
conditional security budget are described in the [Control soundness review](research/CONTROL-SOUNDNESS.md).

Private commitments (witness rows, sumcheck round values, the IPA opening's L/R
vectors and the generator-claim folds) use iroha_pasta's variable-time secret
Pippenger MSMs. The owner accepted on 2026-11-24 that their timing and memory
accesses follow the private values; proof bytes are unchanged ([TODO G8](TODO.md)).

The first streamed inner sumcheck contracts its corner-product matrix one
coordinate at a time. At grid coordinates 0 and 1 it reads the diagonal
quadrants. At 2 the multilinear weights are `(-1, 2)`, so the third grid
value is `Q00 - 2(Q01 + Q10) + 4Q11` for the four matrix quadrants. The private
round openings are wiped as soon as they have been incorporated into the IPA
witness. The native verifier evaluates each public IPA fold as
`u (P + u L) + R`, using the Pasta curve endomorphism for both public
scalar multiplications. It checks the Schnorr response before checking the
folded generator against the installed basis.

An installed verifier can unmount its matrix tape between uses. Its in-memory
backing folds signed operand deltas before compression. On remount the engine
checks the expansion length, frame checksum and digest of the reconstructed
register instructions. This encoding is local to the process. Signed program
bundles and stored Payments keep their canonical encodings.

## Payment and SDK integration

`payment_wire.rs` encodes and strictly decodes the complete IPM1 Payment, including
its Norito envelope, complete linked proof, reconstructible public inputs,
statement, Request, receipt and credential/certificate companion. The exact
original proof bytes remain bound even when total decoding selects a canonical
invalid candidate. A caller cannot supply an authoritative validity Boolean.

`NativeEngine` and the canonical `FutureRuntime` integrate the proof engine with
the existing A0–A12 provider. Hardware signing follows durable selection. Pending
work resumes the same frozen capsule, and released operations retain and return
their exact original bytes. Account admission checks the actual retained enrollment,
future credential, hardware key and selected journal state, then verifies the
existing Ed25519 account's signature over a fresh Native challenge.

Swift and Kotlin expose installation, account admission, prepare/review/execute,
complete Payment verification, and exact retained-output recovery through the same
native owner. The installed Spartan runtime refuses Send and Unload without
protected authorization of the exact review. The isolated two-wallet fixture
uses its own authenticated test scheme. The SDK and Native contracts are in
[NATIVE_BACKEND.md](NATIVE_BACKEND.md).

The physical device fixture uses the real Android/Apple platform adapters and
canonical EnrollmentOwner. Its independently issued test parameters and separate
app namespace cannot be selected by a production wallet. The iPhone fixture uses
production App Attest evidence and the Secure Enclave; the Android fixture uses
actual hardware key attestation. Hardware-only probes are distinct from a complete
native payment and restart test.

## Validation

In a Mac release-build comparison, the public IPA opening equation at 13
and 18 rounds took 0.92–1.26 ms of CPU time across Pallas and Vesta. The
original fold took 2.95–4.06 ms on the same inputs. The medians cover 31
alternating measurements per case. The ten verifier tapes from the signed
five-family bundle with SHA-256
`1353a03a6fe5ba0beb5f42f563c890d42fabc56cc79d60f946ebb632290338c7`
used 5,523,472 bytes of compressed in-process backing, down from 7,425,128.
The release tests `measure_public_opening_glv`, `measure_corner_product_grid`
and `five_kind_signed_delta_backing_sizes` reproduce the component comparisons.

The two-wallet release test compares complete operations under fixed entropy. On
the signed bundle above, all eight completion lengths and digests at
`521f7d5565` matched `a2ba6e9e8c`. The control lifecycle reproduced all 21
reference completions in order, including both 10,231-byte Payments.

The primary prover writes each field element directly into its slot in the
public witness layout. Its first-phase preview copies only rows touched by
masks. ArchiveSent retains the payer and receiver generator decisions until
the fold, including when the signed receiver status comes from a later Send.
Recursive point checks batch the inverses for each coordinate column. The
matrix evaluator uses only the occupied lanes in its last group.

Across the eight instrumented finalizations, the baseline retired 3.179 trillion
instructions and the optimized prover retired 3.066 trillion.
Medians on the signed Receive primary matrix tape over 17 points were
603 ms and 526 ms of worker CPU time over five interleaved runs.

The test models warm-phone live memory by adding peak live allocation growth
and stored tapes to a 410,636,288-byte starting footprint. The test ceiling
is 686,335,360 bytes.

| Modeled live peak | `a2ba6e9e8c` | `521f7d5565` | `9f22fe3d1e` |
| --- | ---: | ---: | ---: |
| Bootstrap | 592,566,439 B | 542,601,991 B | 542,601,991 B |
| Control | 587,273,905 B | 544,456,488 B | 544,456,488 B |
| Send | 550,824,415 B | 495,618,486 B | 495,618,486 B |
| Receive | 601,314,644 B | 553,912,492 B | 551,590,615 B |
| ArchiveSent | 633,346,071 B | 613,936,345 B | 597,966,767 B |

Fresh-process replays used the same retained capsule, signed bundle and
entropy, with eight Rayon workers. Each number is the mean of four runs per
binary. Each binary ran first twice for each operation. Finalization wall
time starts at the end of resume and includes completion encoding. Process
CPU also covers installation and resume. The shared Mac's load varied across runs.

| Operation | Finalization wall, s | Whole process CPU, s | Kernel peak footprint, MB | Sampled peak RSS, MB |
| --- | ---: | ---: | ---: | ---: |
| Receive | 53.24 → 49.23 | 84.50 → 84.38 | 616.62 → 545.66 | 739.26 → 670.11 |
| ArchiveSent | 54.22 → 47.00 | 106.72 → 98.50 | 757.81 → 641.67 | 933.20 → 847.70 |

Each pair compares `a2ba6e9e8c` with `521f7d5565` in that order. The
730,144,440-byte physical phone limit requires a measurement on the device.

The placement change in `9f22fe3d1e` uses two properties of the public layout.
Copies of a constraint block have identical occupied offsets, so each copy
can continue the aligned search where its predecessor stopped. For witness
rows, tightening the row budget preserves the earliest admissible placement
or rules out every placement at that step. The builder therefore tries each
geometry once, combines adjacent stripe masks as the width doubles, and
releases the placement buffers before allocating indexed witness rows.

With the same compiler settings and dependencies as the `521f7d5565`
measurement, the eight finalizations retired 2.999 trillion instructions,
down 2.18%. BLAKE3 digests of the primary and secondary proof bytes matched
at all 17 logged proof pairs. All eight wallet completions and all 21
lifecycle completions matched the reference lengths and digests.

In the allocation trace, primary construction fell from 137.8 to 122.1 MB
of live growth for Receive and from 197.8 to 175.7 MB for ArchiveSent.
Live memory now peaks during the secondary proof for
Receive and the primary proof for ArchiveSent.

A separate set of four sequential pairs per operation compared
`521f7d5565` with `9f22fe3d1e` under the same replay protocol. The table
reports means. Every pair retired fewer process instructions, averaging
2.67% fewer for Receive and 2.41% fewer for ArchiveSent. Elapsed time and
resident memory varied with the shared Mac's load. ArchiveSent finalization
ranged from 9.45% faster to 59.84% slower across pairs.

| Operation | Finalization wall, s | Process wall, s | Process CPU, s | Kernel peak footprint, MB | Sampled peak RSS, MB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Receive | 31.51 → 30.81 | 38.49 → 37.50 | 77.455 → 77.645 | 537.19 → 526.78 | 697.50 → 650.44 |
| ArchiveSent | 33.40 → 35.67 | 41.52 → 43.76 | 89.358 → 88.785 | 601.66 → 625.98 | 849.95 → 871.43 |

To compare under simultaneous load, eight further pairs per operation
ran both binaries together, each with eight workers. The harness launched
each binary first four times. All 32 completions matched. Finalization and whole-process
wall time fell in every pair. Median paired reductions were 4.37% and 4.04%
for Receive, and 4.11% and 3.25% for ArchiveSent. Mean kernel peak footprint
rose from 435.57 to 437.29 MB and from 523.26 to 534.81 MB respectively.
The live allocation savings therefore give no reliable estimate of the
change in physical footprint.

The original timing fixture binds its signed manifest to the test network
whose ID starts with `F6F003A5`. At `b8a14c8a12`, the explicit-parameter
fixture creates network `3573757E…`. Both placement implementations reject
the original manifest on that network. For the merged comparison,
`qualify_wallet_program_release_from_compiled_bundle` produced a separate
software fixture for the new genesis using the same program bundle. With
network, manifest, wallet inputs and entropy fixed within each comparison,
both placers reproduced the same primary and secondary proof digests, all
29 completion digests and both 10,231-byte Payments on each network.

The five-family bundle used for the November 23 device run was 6,973,167 bytes and had SHA-256
`968f70cceba4ca9e7b249ffbb69f559d2a5d0bbc77179ee74effa8c14ee4f980`.
On 2026-11-23 the iPhone 17 Pro Max passed all five launches of development
fixture `2026.11.27`. The holder confirmed Send. Cold Receive authenticated
the return Payment and restored the balance to 100. Restart recovered all four
operations and both 10,231-byte Payments. ArchiveSent returned the same 29,763
completion bytes at sequence 4 after restart.

Normal Receive took **45.484491 s**, including 40.518284 s in Execute. The
process reached **864,616,448 bytes peak RSS**. The release limits are 3 s
and 730,144,440 bytes. The Pixel 6 result below covers the earlier v4 bundle.
[Five-launch verifier](device/ios/verify-returned-launches.py)

The previous five-family compiler reproduced the registered 9,263,339-byte bundle with
SHA-256 `844b031c4b19448f46f52080e00ca4b3c846b4d8e58d83be20e3a9b3ece084a3`.
The complete host wallet credited the 10,615-byte Payment and recovered both
original Payments after a cold restart.

On 2026-11-22 the iPhone 17 Pro Max completed all five launches with this bundle
and development fixture build `2026.11.25`. The holder confirmed Send with the
hardware-backed key. Cold Receive took **71.433612 s**, including 4.602389 s in
Prepare and 65.957400 s in Execute. The process reached **1,169,113,088 bytes**
peak RSS. These exceed the 3 s and 730,144,440-byte release targets. A fresh
process recovered all four operations and both 10,615-byte Payments. ArchiveSent
produced a 30,147-byte completion at sequence 4 and returned the identical bytes
after restart. The complete soundness bound and retail issuer authorization
remain open. [Five-launch verification](device/ios/verify-returned-launches.py) ·
[Five-family compiler procedure](#bootstrap-the-five-kind-monetary-compiler) ·
[Security assumptions](research/CONTROL-SOUNDNESS.md)

The manifest-v4 compiler produced identical canonical bytes for all eight public
programs on passes four and five. A fresh Bootstrap → Load → Send → Receive
chain then passed, including its checked balances, exact Payment recovery,
RefreshTimeAnchor and Unload. The Payment envelope was 9,862 bytes, the complete
IPM1 message was 10,711 bytes, and the public program bundle was 5,663,732 bytes.
One valid host Receive took 92.017 s across preparation, resume, finalization
and completion recovery, including 55.50 s in finalization. With the signed v4
shapes, Native requires at least 939,524,096 available bytes before it will
start any of the four proof kinds. A phone reporting the target allowance of
730,144,440 bytes would be refused at that check. The separate accounting for
the Receive primary prover estimated 741,937,508 bytes from retained capacity
and projected workspace. The v4 chain did not record process RSS.
[Full v4 chain](LOCAL_ARTIFACTS.md#run-production-20261119-chain-v4-final-log)

On 2026-11-21 the physical Pixel 6 completed a holder-confirmed Send, received
its counterparty’s 10,711-byte return Payment, and recovered both Payments after
restart. The fresh-process Receive took **323.318487 s** from retained incoming
bytes to verified durable output. Execute accounted for **309.055566 s**. Both
its phase peak and the process-lifetime peak were **1,078,714,368 bytes RSS**.
The third launch recovered all four operations with zero executions or prompts.
The authenticated fixture APK was `a3812a9c…9a31`. The 3 s and 730,144,440-byte
targets remain open on this device.
[Pixel measurements and original report digests](LOCAL_ARTIFACTS.md#run-production-20261119-pixel6-v4-protected-result-json)

A separate three-launch v4 custody fixture measured the software counterparty on
the first Mac launch. Its valid Receive took 263.666 s in finalization alone
and reached 1,557,184,512 bytes RSS during that phase. Both Payments were
10,711 bytes. In a fresh process the first wallet credited the return Payment and
recovered its exact Send and Receive outputs. Its normal Receive flow took
630.233 s and the process peaked at 1,055,408,128 bytes RSS. These timings
were collected alongside other builds. [Counterparty measurements](LOCAL_ARTIFACTS.md#run-production-20261119-device-host-current-v4-attempt2-device-measurements-launch-1-json) · [Fresh-process Receive](LOCAL_ARTIFACTS.md#run-production-20261119-device-host-current-v4-attempt2-device-measurements-launch-2-json)

The Payment envelope has 172 bytes of room under the 10,034-byte limit. The three
layouts available in the fixture keep the same primary witness size and fail the current
phone memory admission. Opus 5.5 projected that shrinking the rows enough to
address latency would exceed the envelope budget with the current construction.
The measured Pixel Receive exceeds the 3 s target. A different commitment layout or recursive
construction would require new signed programs and a new soundness review.

The authenticated manifest-v3 three-mode Mac chain produced a 10,780-byte Payment envelope
and an 11,629-byte complete IPM1 message. The envelope exceeds the production
10,034-byte limit by 746 bytes. The message fits the experimental 12,000-byte
QR budget. Device latency, peak memory, and protected debit confirmation still
require physical qualification. [Measured chain](LOCAL_ARTIFACTS.md#run-takeover-20261118-recursive-control-result-json)
and [wallet wire limits](../../specs/kagemusha_wallet_wire_v1.md).

Re-encoding that signed historical Payment under future peer schema 3 yielded
a 9,862-byte envelope and a 10,711-byte complete message. The decoder recovered
the exact proof pair and the 749-byte credential companion. Encoding the eight
historical public programs produced a 5,678,766-byte bundle with every instruction
preserved. These historical measurements cover the saved v3 originals.
[Payment measurement](LOCAL_ARTIFACTS.md#run-production-20261119-historical-payment-v4-encoding-log) ·
[Program round trip](LOCAL_ARTIFACTS.md#run-production-20261119-compact-program-bundle-log)

On November 19 the preserved v3 host wallet received the retained return
Payment in a second process. The measured flow took 670.188 s and peaked at
1,482,604,544 bytes RSS, including 623.57 s in Execute. This concurrent-build
measurement used software custody and exceeded the 0.68 GiB phone budget. The
third process recovered all four completed operations. The host test passed
all three launches. [Restart result](LOCAL_ARTIFACTS.md#run-production-20261119-two-wallet-retry-log) ·
[Host Receive measurements](LOCAL_ARTIFACTS.md#run-production-20261119-host-custody-gk4tld-device-measurements-launch-2-json)

The heavy `backend_chain_tests::complete_recursive_bootstrap_load_send_receive`
test compiles the fixed programs, proves the fresh monetary chain, measures the
actual complete Payment, imports and verifies the public programs, exercises native
prepare/resume/finalize, and proves malformed-proof Receive/Burn. The device fixture
then uses those authenticated programs with real protected custody, account
admission, hardware receipts, fresh device confirmation and restart recovery.

RefreshTimeAnchor verifies the certified time signer and advances the floor to
the greater of the previous floor and the signed time. The v4 Bootstrap starts
with lease and quota controls disabled. Its signed programs preserve that policy
and the original Bootstrap credential. Enabling those controls or renewing a
credential on the same funded lineage requires additional recursive relations.
The outstanding release criteria are in [TODO.md](TODO.md).

## Reproduce

Run from this directory and preserve the warm target across iterations:

```sh
export CARGO_TARGET_DIR="$PWD/target"
../../scripts/cargo_fast.sh -- test --manifest-path "$PWD/Cargo.toml" --locked --offline --release --lib -- --test-threads=1
run_dir="$PWD/output/full-backend-run-$(date -u +%Y%m%dT%H%M%SZ)"
KAGEMUSHA_SPARTAN_TEST_LAYOUT=p18-s17 \
  KAGEMUSHA_SPARTAN_TEST_OUTPUT="$run_dir" \
  ../../scripts/cargo_fast.sh -- test --manifest-path "$PWD/Cargo.toml" --locked --offline --release --lib \
  full::backend_chain_tests::complete_recursive_bootstrap_load_send_receive \
  -- --ignored --exact --nocapture --test-threads=1
```

A full-chain run reserves a new output directory and refuses to overwrite an
earlier run. It writes the authenticated device bundle under `native-device/`.
The test-only layout choices are `p18-s17`, `p17-s17` and `p18-s16`; the selected
layout must pass complete validation. The separately named
`measure_recursive_layout_candidate` test records candidate costs and runs the
actual monetary chain, but does not run the fifteen-case native containment gate.

The four-family build uses `full::backend_chain_tests::compile_wallet_program_bundle`
with the same layout and a fresh output directory. Once two successive compiler
passes agree on all eight canonical programs, it writes `program-bundle.norito`.
The artifact tool's `--verify-spartan-sources` command checks that bundle against
the installed carrier and reimports each program against the signed manifest.

The saved bundle can independently drive fresh native proof and containment
checks with `KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS="$run_dir/native-device"` and
the ignored test
`native::engine::adversarial_tests::authenticated_native_containment_from_bundle`.

A fresh checkout may need an initial dependency fetch before `--offline` works.
The isolated physical fixture lives under `device/runtime`; the iOS runtime UI is
`device/ios/RuntimeFixture.swift`. Build from this canonical checkout. Keep generated
proof artifacts, device packages, signing scratch and logs in ignored outputs.

### Bootstrap the five-kind monetary compiler

The five-kind compiler starts with an actual signed four-kind software-wallet history. The [compiler runner](fixtures/compile_five_kind.py) builds those inputs locally, compiles ArchiveSent on both curves, then runs the five-kind fixed-point test on the two canonical warm Cargo targets. Its demo genesis, test Artifact certificate and software payment key are public. It needs no phone or operational issuer credentials.

From the repository root, choose a new output directory under an existing parent.

```sh
exp="$PWD/experiments/kagemusha-spartan"
mkdir -p "$exp/output"
python3 "$exp/fixtures/compile_five_kind.py" --output "$exp/output/five-kind-build"
```

If a public four-kind `program-bundle.norito` is already available, pass `--four-kind-bundle /absolute/path/to/program-bundle.norito` or set `KAGEMUSHA_SPARTAN_FOUR_KIND_BUNDLE`. The software issuer checks its schema and all eight independently compiled pins. Without that input, the runner first creates the public bundle with `full::backend_chain_tests::compile_wallet_program_bundle` at the p18-s17 layout.

To reuse a completed demo bootstrap, supply all four directories below. Keep the wallet and raw originals from the same host run. Its public software holder generates fresh operation IDs and signatures.

| Environment variable | Producer and contents |
|---|---|
| `KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS` | `issue_software_device_fixture_from_public_bundle` emits the isolated issuer's program bundle, manifest and signature under the explicit fixture genesis. |
| `KAGEMUSHA_SPARTAN_DEVICE_ROOT` | `host_tests::two_wallet_device_flow_on_host` starts with an empty owner-only directory. Launch three recovers all four operations. |
| `KAGEMUSHA_SPARTAN_ARCHIVE_RAW_ORIGINALS` | [The exporter](fixtures/export_compiler_originals.py) pairs the host’s checksummed capsule and completion frames by selected generation and preserves its digest-checked peer originals. Run it with the completed software wallet and a new destination as positional arguments. |
| `KAGEMUSHA_SPARTAN_ARCHIVE_PREVIOUS` | `compile_completed_archive_programs_group_four` verifies the retained signed history, proves both receiver forms and requires identical canonical programs. Its successful output contains `archive-primary.program` and `archive-secondary.program`. |

The final `compile_five_kind_wallet_program_bundle_group_four` run requires three identical consecutive written ten-tape generations. After the first equality, one confirming round must reproduce it under fresh entropy and the previous round's proof history. The run then checks that generation against a fresh monetary history. Only its successful output becomes `--output`, containing `program-bundle.norito` and `public-program-profile.json`. On failure the runner identifies its private working directory so completed fixture stages and diagnostic tapes are available for investigation. A tape with an `.unqualified` filename is a compiler diagnostic.

## Design and research records

[CERTIFICATE.md](CERTIFICATE.md), [CREDENTIAL.md](CREDENTIAL.md),
[BOOTSTRAP.md](BOOTSTRAP.md) and [MONETARY_COMPONENTS.md](MONETARY_COMPONENTS.md)
record the authentication and monetary relations. [A2-UNIFORM.md](A2-UNIFORM.md)
describes the uniform compiler, recursive layout and deferred matrix checks.
[research/DESIGN-100X.md](research/DESIGN-100X.md) and
[research/CONSTRUCTION.md](research/CONSTRUCTION.md) retain the design and review
history, including unresolved soundness obligations.

Earlier census-sized Send/Receive benchmarks, the 126-test research checkpoint and
the synthetic eight-hop results remain historical evidence under
`output/kagemusha-100x-20261108/spike/runs/codex-20261112/`. Their pair sizes and
performance are not measurements of this complete backend. The source was moved
from the old ignored spike directory into this canonical crate without retaining
a duplicate source tree.
