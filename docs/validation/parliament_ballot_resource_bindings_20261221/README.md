# Parliament V1 engineering resource inventory

The [main checker](../../../scripts/check_parliament_ballot_resource_accounting.py)
joins the five source calculations below. Run it with Python 3.11 or later.
`--require-complete` still exits 1. No production authority, physical certificate
or independent review is encoded in these records.

| Scope | Result and limits |
|---|---|
| [Canonical ballot](../../../scripts/parliament_ballot_envelope_accounting.py) | The 40-byte header includes layout flags, lengths and checksum. Public choice occupies four Norito bytes and one proof byte. The full envelope is 233,455 bytes, including 443 bytes outside the proof. This leaves 28,689 bytes under the envelope cap. The signerless entrypoint is 233,474 bytes. |
| Chain, window and work stamp | Network and sealed body identify the scope. The block opening and exclusive closing time belong to the board. The payload uses the 233,418-byte projection without the nonce and the full context. At the maximum this costs 5,062 SHA3-512 permutations, followed by two for one nonce check. Mining is separate. |
| [Registration and seal](../../../scripts/parliament_ballot_registration_accounting.py) | The direct registration frame is 160,469 bytes. An Ed25519 signed example with its specified fee is 160,990 bytes. Signer policy, signature witness and optional fields belong to transaction admission. The largest list, positioned publication and typed context are 130,184, 130,631 and 130,995 bytes. Roster and mapping preimages are charged at sealing. Neither signature geometry nor frame length authenticates a chain. |
| [Operations](../../../scripts/parliament_ballot_verifier_schedule.py) | The largest candidate vote has 762 logical SHA3/SHAKE calls, 26,021 Keccak permutations and at most 2,750,672 AES input blocks. One backend plus one entry path applies. The checker reconciles the frame widths and provider calls. Counts overlap, use different units and cannot be summed as cycles. |
| [Storage](../../../scripts/parliament_ballot_workspace_accounting.py) | The native mapping including the fatal page reserves at most 43,253,760 bytes on supported page sizes. The 1,048,575-byte buddy tree fits in the separate metadata partition. Each 960-byte provider box occupies one 1,024-byte block. A normal candidate vote fits the mapped heap if retained frontend blocks stay below 20 MiB and the source and layout assumptions hold. Per-call maximum occupied ends distinguish that hypothesis from the simultaneous live-byte peak. |

The 92 standalone source and build inputs include the workspace manifest
and lockfile. The new `iroha_world_tables` and `iroha_payment` members leave
the standalone dependency edges and proof, field and AES sources unchanged.
The parameter JSON refactor preserves the committed transaction floor and
signature fields used in registration accounting. The 467-byte calculation in
the standalone cases is a test statement estimate. Canonical capacity comes
from the complete V1 layout above.

The updated [sampler accounting receipt](ideal_sampler_accounting/receipt.json)
and [dependent receipt](oracle_log_circuit/receipt.json) record the change in
identity of the imported standalone helper. The input sets have 62 and 66
members. The arithmetic functions and numerical results match the preceding
[engineering record](../parliament_ballot_resource_bindings_20261220/README.md).
Only provenance fields changed in these two reports. Their qualification
requests still refuse. The dates on engineering records do not assert an
independent review date.

## Local observations

The [optimized verifier measurements](optimized/README.md) compare the
same proofs and public stamps after in-place AES batches, tiled transpose
and inlining of degree checks and field additions. The comparison retains
the 14 original misses and an additional intermediate miss. The
[resource contract](../../../specs/parliament_ballot_resource_contract.md)
records the separate placement assumptions and unresolved native paths.

The [refreshed inventory](inventory/README.md) binds the subsequent
lockfile and JSON schema edits. Its runner also checks reported Cargo
features and local source hashes before and after measurement. Both sets
of results remain available, including all misses.

### Initial campaign

The [receipt](cold.json) includes all 186 canonical timings in launch order,
separate process intervals, both release build commands, digests of the six
mined public cases and per-sample standalone times. The [source
list](runtime.sha256) identifies 166 checked files on the modified
`e630e776f93b805b8e20623706024b19128663ee` checkout. The records
also identify the overlay, removed paths and Cargo artifact source manifests
by digest. None is a signed source attestation.

On the shared M1 Ultra the accelerated runner launched 31 fresh processes
per fixed public fixture. All three pairs were mined at the standard difficulty
and reverified after the manifest change. Each pair has the same context and
authorization apart from one coefficient bit. The nonce and CRC can differ.
The following cells give the maximum valid and late-invalid times in ms.
Canonical calls use the release worker. Standalone runs decode fresh inputs
in a warm process. The 31 distinct proofs per shape, their retry counts and
both verdicts match across the release run and all three deploy runs.
Registration has no canonical worker.

| Input | Canonical | Standalone release | Standalone deploy |
|---|---:|---:|---:|
| Registration | — | 132.150 / 102.698 | 123.351 / 118.961 |
| 3 seats | 128.675 / 121.312 | 222.679 / **318.512** | 159.923 / 232.440 |
| 500 seats | 128.468 / 118.306 | 174.097 / 207.434 | 238.073 / 225.908 |
| 1,000 seats | 166.190 / 148.884 | 158.956 / **280.761** | 158.920 / 193.269 |

**The combined timing check fails.** Two of 248 release cold-input calls
missed the 250 ms target. All 744 calls with the existing ThinLTO deploy
profile met it. The receipt retains both misses and each separate run.
Scheduling on this shared machine varied. The difference cannot be attributed
to the build profile alone.

The canonical median was 92.746 ms and p95 was 121.953 ms. The maximum
supervised interval in that run was 202.666 ms. In a separate 55-case
correctness run, the first accelerated process took 337.765 ms including
launch. That run did not enable the verification timer. The six portable
calls took 455.508 to 510.870 ms and matched the corresponding accelerated
results, debit, workspace and cleanup. Every measured canonical call stayed
within a 6 MiB heap prefix. These observations use normal OS caches.

The [heap comparison](charged-peaks.json) covers 120 standalone worker
observations across both modes. The charged worker holds the statement inline.
The timing runner retains an extra 424-byte box for registration or 480-byte
box for a vote. A separate accelerated standalone run launched 248 fresh
processes across eight fixed cases. The longest took 189.142 ms including
process launch.

Reproduce with the [probe instructions](../../../crates/iroha_parliament_ballot/examples/canonical_resource_probe/README.md)
and 31 samples per fixture. Build the standalone `parliament_ballot_qualify`
example from `iroha_parliament_ballot_proof` with `--release` and again with
`--profile deploy`. Both builds use
`--features diagnostics,accel`. Select `--row candidate --case all --samples 31`
and supply the actual source and run identifiers. A result on a different
machine requires its own build and measurement records.

## Remaining evidence

The source inventory does not establish compiled-provider or exceptional-path
costs, universal coverage of typed allocation lifetimes, stack sufficiency
or runtime/TLS allocations. The 64 MiB target covers a single serialized
cold invocation. A named validator, physical phones, thermal and cancellation
conditions and independent review remain required. Per-block registration
enforcement and its relation to outer block limits require separate node
evidence under `proof.anonymous_ballot_verifier_budget` in the
[resource contract](../../../specs/zk_resource_contract.json).
These calculations supply no service latency for SCCP and authorize no
production change.
