# Kotodama direct payment reconciliation

The [source verifier](kotodama_verification.md#81-explicit-fee-and-settlement-scenarios)
checks a conditional projection. After execution,
[`iroha_core::executor::kotodama_settlement::verify_payment`](../crates/iroha_core/src/executor/kotodama_settlement.rs)
checks the actual Network result against the two World views bracketing the input.

## Evidence and trust

Use the authenticated executed block, its canonical Network input index, and the
authoritative pre- and post-execution World views. The original committed fee policy
must be visible in the pre-state. Whole-block views work only when no other operation
changes these ledgers. For a busy block use the exact views from ordered replay.
The caller must verify consensus, finality, State provenance and the deployment's
reviewed source report independently. The checker validates the block's commitment
structure. Any substitute snapshots or unauthenticated block can invalidate the conclusion.

Independently specify the outer signed input hash, complete image hash
(`subject.image_hash` from `koto verify --bytecode`), single physical route, exact
source and destination asset IDs with their balance partitions and positive principal.
These expectations come from the reviewed payment. Inferring a claim from observed
deltas would defeat the check.

## Reconciliation

The audit binds the invocation and the committed route, checks the active instance,
contract subject and complete image on both sides, and reads the exact output with
`network_execution_output_at`. This preserves the selected result family and handles a
governance prefix in the output tree.

For a nonzero charge it checks the [Nexus receipt](nexus_fee_model.md#execution-receipts)
against the signed input, payer or sponsor revision, cap, height, encoded length,
route and original schedule. The authenticated receipt supplies actual gas. The audit
requires zero native instructions for a direct call. It checks the authority against
the bound witness in both views and accounts for the [first-use controller
record](account_id_commitment.md) separately. Only that record can add gas outside
the signed contract limit. The audit rechecks fee arithmetic and applies principal
debit and credit
only on success, then subtracts the burn from the payer's physical balance and total
supply. This ordering also handles the fee asset as principal and the receiver as payer.
It checks every unrelated balance and supply, including insertions and removals.
A sponsor must also lose exactly the burn from its program vault, with matching block,
program-epoch and beneficiary-epoch counters and no unrelated sponsor movements.
For a charged private call the audit rechecks the active root selection, signed
revision, enrollment, exact contract rule, budget and restricted custody. Only
the deterministic [expired counters](nexus_fee_model.md#independent-private-data-spaces)
may disappear.

| Verified outcome | Principal | Fee |
| --- | --- | --- |
| `Applied` | Exact transfer | Actual burn, or zero when all applicable rates are zero |
| `ChargedRejection` | Rolled back | Actual burn |
| `UnchargedRejection` | Rolled back | No burn |

A direct contract call has zero billable native instructions, including when the
guest queues a transfer. A global schedule that prices only native instructions
therefore permits a successful direct payment without a Nexus receipt. A nonzero
base, byte or gas rate still requires a receipt on success.

Only `Applied` confirms payment. A rejected call can reconcile successfully.
`unused_limit` is the unspent signed ceiling. It does not establish that a particular
queue held or released a reservation. Reconciliation checks net economic effects,
without proving which internal instruction produced a matching net movement.

## Boundaries and tests

This read-only audit scans the monetary ledgers outside consensus. It covers one
direct, externally signed contract payment on one route. It rejects callbacks,
independently settled legs and separate pipeline gas charges.
It cannot attest arbitrary durable state, predict inclusion or establish finality.

[Core tests](../crates/iroha_core/src/state/output_kotodama_settlement_tests.rs) compile
a contract, seed the existing deployment and funds, sign the invocation and seal actual
Network output. They compare receipt gas with the single-input block's gas
counter on success, failure of the second transfer and exhaustion of a one-unit
VM limit. When the first opcode cannot start, both counters include exactly
the retained first-use controller record. The tests check the exact charge and
the unused unit for both the signer and the sponsor. An uncharged refusal for
a stale sponsor revision leaves both the record and its gas absent. Other cases
cover a receiver paying fees, sponsored success and failure, and mismatched evidence.
Run `cargo test -p iroha_core --lib -- kotodama_settlement` with the repository toolchain.

The [four-validator fixture](../integration_tests/tests/threshold_escrow/settlement.rs)
checks certificates, receipts and balances on all four validators. After shutdown,
[the escrow audit](../integration_tests/tests/threshold_escrow/replay.rs) copies one
validator's stopped store and runs Strict replay from the original signed genesis to
the exact certified tip. It retains World views immediately before and after each
single-input block for deposit, release and rejected duplicate release. The audit
checks the original signed input and image, ten units from Alice to Bob, ten from
Bob to Carpenter and zero principal on rejection. All three calls burn Alice's
metered fee. The unused portion of each signed cap plus that burn must equal the
cap. A different image fails all three audits. A nine-unit claim also fails on
either successful transfer. The fixture uses permissioned consensus, disabled
snapshots and a maximum of 32 blocks. Run
`cargo test -p integration_tests --test core_api paid_progress_and_escrow_settle_on_four_validators -- --nocapture`
with matching daemon binaries. A skipped network or a missing `KOTODAMA_REPLAYED`
line provides no evidence of settlement.
