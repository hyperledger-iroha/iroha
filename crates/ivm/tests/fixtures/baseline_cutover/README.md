# Baseline replay after the account commitment change

The sibling `baseline_v1` directory holds the immutable capture from
`77600a4840`. Its manifest, scripts and 499 oracle cases still describe that
anchor. This directory holds only the test inputs and reviewed differences
needed to run those same cases under the recovery ABI and committed account IDs.

## Derivation

The replay checks every original artifact against its recorded SHA-256.
It substitutes the ABI in the baseline header and the embedded contract
interface, recomputing the interface checksum. It derives each code hash
from the complete resulting artifact and the original domain separator.
Fault frames use the anchor's bare bytes with that hash substituted and
the frame checksum recomputed. The two deliberate ABI mismatch tests keep
their malformed inputs and compare the new runtime hash in the errors.

`accounts.tsv` maps the four I105 spellings found in the captured Kotodama
sources to their commitments under the same public keys and network.
Thirteen sources use these spellings. Four still fail compilation with
the original diagnostics. Of the nine remaining sources, `051.ko.txt`
reproduces the independently rebound artifact. `literal_artifacts.tsv`
pins the complete Iroha hash of each of the eight other recompiled artifacts.
The argument encoder also rebuilds the thirteen calls that pass the fixture
signatory's account to an entrypoint.

## Replay differences

The differential test indexes `replay.jsonl` by the original case ID. Each
row carries an explanation and exact replacement values at existing field
paths. The following counts come from the committed-account replay.

| Reason | Cases | Source of the difference |
| --- | ---: | --- |
| `interface` | 159 | The VM loads the embedded interface, changing the final memory root. |
| `account-literal` | 21 | The eight programs with changed literals move code positions and account data. |
| `account-argument` | 13 | The argument records carry commitments. |
| `account-host` | 19 | The host returns or accesses a committed account. |
| `contract-address` | 2 | Contract addresses derive from the committed owner. |
| `self-summary` | 1 | The assembler program reads its own execution summary and observes its new code hash. |

Changes in account payload sizes affect byte charges, pointer positions,
registers, memory and syscall traces. In `state_name_map_runtime/009`
the raw pointer to the returned integer moves by 64 bytes. The 180-byte
return record and rendered value `7` remain unchanged. The other 284 records need no
replay row. Admission decisions, outcomes, faults apart from code identity,
instruction counts and return values remain equal to the original capture.
A missing, stale or unexpected field fails the replay.

Run `cargo test -p ivm --test ivm_group_01 baseline_v1_` and
`cargo test -p kotodama_lang --test kotodama_integration baseline_v1_`.
Review any divergence by case ID before changing these files. Leave the
anchor directory and its capture program unchanged.
