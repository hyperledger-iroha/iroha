# Parliament ballot resource accounting after field acceleration

The [input comparison](review.json) binds 86 Rust files and six build inputs to
`024ed32596c9ed8169c2dcd72a6081e45d940988211a5c789a4b7b829dd0fbe8`.
The comparison uses the working files over `4e8a17f1b71d6eac8fc46a7ee1da504546a50ae5`
and the [November 18 reference](../parliament_ballot_resource_bindings_20261118/README.md).
The file hashes identify the candidate even when the branch advances.

## Scope of the change

The workspace manifest and lock changed. The parsed production dependency
selectors, 54 reachable lock rows excluding local development edges and the
ten-package AES provider projection agree. Including development edges changes
the graph. The VOLE manifest change is a comment. This comparison establishes
neither compiled feature selection nor a new provider layout measurement.

The VOLE crate permits unsafe code locally for the CPU-feature-checked call.
The [field source comparison](field-source-delta.json) records the exact
changes to the parent module. PMULL on AArch64 and PCLMULQDQ on x86-64 each
replace one portable carry-less word product. Every implementation uses the
same limb pairs, XOR destinations and reduction. Inputs and output stay in
fixed-size arrays. Dispatch depends only on public CPU capabilities. Native
feature detection, compiler transformations, spills and stack use remain
outside the source allocation trace. The node selects this path through
`iroha_core/simd` and `iroha_parliament_ballot/accel`. Targets without the
required instructions take the portable path.

## Reproduction and limits

Run the following from the repository root with Python 3.11 or later.

```sh
python3 scripts/check_parliament_ballot_resource_accounting.py
python3 scripts/parliament_ballot_frontend_accounting.py
python3 scripts/check_parliament_ballot_arena_sufficiency.py --rustdoc-root "$(rustc --print sysroot)/share/doc/rust/html/src"
python3 scripts/check_parliament_ballot_resource_accounting.py --require-complete
```

The final command must exit 1 while the full certificate is missing. The
[standalone model](../../../specs/parliament_ballot_b6_standalone_resources.md)
checks the fixture lengths and derives a symbolic upper bound. The
[all-seat comparison](all-seats.json) evaluated `standalone_case` for each
row, one maximum registration and each vote size from 3 through 1,000.
All 1,998 cases matched the previous model. For each phase the comparison
adds 960 bytes per live provider box to requested bytes, takes the phase
maximum, and adds the exact-capacity record. The largest candidate vote
uses 4,069,654 modeled bytes. The separate arena replay covers 135,064
retained-layout classes and assumes the stated source allocation policy.

## Measured heap boundaries

The [release measurements](charged-peaks.json) distinguish the two executable
paths on aarch64-apple-darwin with Rust 1.99.1. The
[charged worker](../../../crates/iroha_parliament_ballot_proof/examples/resource_contract/budget.rs)
decodes the statement inline. The [timing runner](../../../crates/iroha_parliament_ballot_proof/examples/qualification/mod.rs)
allocates a `Box` for it and starts its measurement with the input record
already live. In both builds the linked proof library's `size_of` was 424
bytes for `RegistrationStatement` and 480 bytes for `VoteStatement`.
These are measured target layouts, with no cross-target ABI guarantee.

For 1,000 seats the timing runner recorded 3,708,538 incremental bytes,
including the 480-byte box. The charged worker requested 3,708,058 verifier
bytes and 361,596 record bytes, exactly 4,069,654 bytes in both modes for
valid and late-invalid calls. The timing runner uses maximum registration
fields, while the charged worker's public registration vector uses shorter
fields. Its input length is retained separately. The canonical Norito worker
has a different envelope, context and allocation boundary.

The [regression](../../../scripts/tests/check_parliament_ballot_resource_accounting_test.py)
compares the recorded peaks with all eight source schedules in each mode.
To reproduce the charged observations, build the `resource_contract`
example with `--release --features diagnostics` and then
`--release --features diagnostics,accel`. Keep each executable and the
before/after source and binary hashes. Run the [worker campaign](../../../scripts/check_parliament_ballot_resource_contract.py)
with those executables and their build receipt. The 120 invocations form 60
matched pairs. The separate timing measurements cover 31 valid and 31
late-invalid candidate calls per shape per mode.

## Remaining evidence

The [sampler](ideal_sampler_accounting/receipt.json) and
[oracle log](oracle_log_circuit/receipt.json) receipts bind their current
inputs. Their numerical fields agree with the preceding reports. Each
qualification request still refuses. Historical captures remain historical.

TODO: Complete production framing and authentication accounting, the whole
verifier operation schedule, compiled allocation correspondence, native
workspace and stack bounds. Obtain named-device measurements, independent
review and the authorized qualification record. These checks grant no
authority to activate binding elections or SCCP.
