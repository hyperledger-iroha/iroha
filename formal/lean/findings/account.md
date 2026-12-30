# Account instruction model findings

The theorems below are about the Lean models of the handlers. They cover the complete
instruction unless a section says otherwise; none was reproduced in a running node.

## Controller replacement moves a permanent reserve out of its custody protection

**Source review** on 2026-12-02 at `09fb4c9460`. The existing Orchard reserve test covers a separate custody type. The three reserve types in this finding still lack a recorded executor result. [Reserve-specific guard test](../../../crates/iroha_core/src/smartcontracts/isi/multisig.rs#L5819)

`rekey_account_id` (`crates/iroha_core/src/smartcontracts/isi/multisig.rs:508`) carries every
balance of the old identity to the new one. Account removal refuses a SoraFS reserve custody
account, a KAGEMUSHA reserve account and an SCCP route escrow
(`crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs:1429`, `:1532`, `:1543`).
The identity change runs none of these checks. The debit protections are keyed by the account of
the source bucket (`crates/iroha_core/src/smartcontracts/isi/asset.rs:2280` and `:2294`), and the
change moves no marker.

State: account R signs the registration of a KAGEMUSHA reserve
(`crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs:59` requires the authority to be the reserve
account) and its bucket holds 1000 units of D. R has no outstanding multisig proposal. R submits
`ReplaceAccountController` to a fresh single key. Afterwards R is absent, the marker still names
R, the new identity has no marker and holds the 1000 units, which an ordinary transfer can spend.
Offline payouts look for a bucket that no longer exists. The same steps apply to a SoraFS reserve
policy whose `custody_account` is a controlled account, and through `AddSignatory`,
`RemoveSignatory`, `SetAccountQuorum` and account recovery, which share the routine.
`Rekey.Whole.reserve_escape_counterexample` and `Registry.Signatory.stranded` prove this for the
models. Whether a deployed reserve account has a usable controller was not examined.

Fix: in `rekey_account_id`, before any write, refuse the accounts that account removal refuses
for custody (`is_reserve_custody_account`, `kagemusha_wallet_v1::custody::is_reserve_account`,
`sccp::escrow::is_escrow`), or migrate the markers under the rules of their owners. Add a
regression test for each custody kind and each of the five instructions.

## Controller replacement strands accounts named by committed policy or configuration

**Partly corrected**, by source review on 2026-12-24 at `57aec3dbba`. `rekey_account_id` now refuses
the root fee sink, the sponsor vault custody, the stake escrow and the slash sink of both parameter
cuts (`ensure_account_rekey_preserves_monetary_policy`, `domain/asset_alias_scope.rs:1162`).
`Rekey.Whole.replace_keeps_payees` proves this for the model. The rest of this finding is open.

Account removal also refuses fee-exempt authorities
(`domain/asset_alias_scope.rs:1128`), the governance bond, citizenship and slash accounts, the
custody accounts of governance locks, the viral pool and escrow, the oracle pools, the SoraFS
telemetry submitters and configured provider owners, and the payout account of an open fee
sponsor program. `rekey_account_id` checks none of these and migrates none of them
(`multisig.rs:508` to `:1066`). Parliament bindings are checked separately and cover enacted
fee proposals only.

State: a governance lock names account S as its custody; S is a single-key or multisig account. S
submits `ReplaceAccountController` to a fresh key. The lock keeps naming S, S is absent, and the
lock can no longer release from S, whose balance moved. A movement that credits S is refused by the
model ledger. A root fee policy that exempts S from claim fees keeps naming S in the same way.
`Rekey.Whole.exempt_authority_counterexample`, `stranded_counterexample` and
`removed_account_refuses_credit` prove these steps.

Fix: run the exemption check of `ensure_account_not_retained_by_monetary_policy`, the governance,
viral, oracle and storage configuration checks and the fee sponsor check of `Unregister<Account>` in
the identity change as well, in one shared helper, or migrate the mutable references.

## Controller replacement leaves escrow parties with the predecessor

Retained escrows refund `record.seller` and release to `record.buyer`
(`crates/iroha_core/src/smartcontracts/isi/escrow.rs`), and viral escrows refund their sender.
The identity change rejects custody accounts only (`multisig.rs:576`) and rewrites no escrow row
or party index. The typed native movement admits an existing destination account.

State: account A is the seller of an open escrow and has no account alias. A replaces its
controller after a key compromise. The escrow still names A, which is absent, so cancellation and
expiry refuse. Anyone can register A again as a bare account, because only identities with
retained alias continuity or a retained retail wallet are refused; the refund then belongs to the
replaced key. With alias
continuity A can never be registered again and the escrow cannot close toward it.
`Rekey.Whole.stranded_counterexample` and `removed_account_refuses_credit` cover the frame and
the refused credit. The re-registration step is `Registry.AccountCreation.unlabelled_permissionless`.

Fix: refuse the change while the account is a party of a live escrow, or rewrite the seller and
buyer columns and both indexes in the same transaction.

## Controller replacement leaves RWA ownership with the predecessor

The object-migration loops in `multisig.rs:976` to `:1028` update NFTs, domains, asset definitions
and providers. They do not update an RWA lot or its owner index. The unregistration handler treats
an outstanding RWA as a reason to retain the owner at `domain/asset_alias_scope.rs:2164`.

For example, suppose lot 7 names account A as owner and the owner index lists lot 7 under A. After
a successful replacement of A by a single key, the lot still names A and A is absent.
`Rekey.Ownership.rwa_owner_counterexample` proves the object phase and
`Rekey.Whole.stranded_counterexample` the complete instruction.

Apply the RWA retention check before controller replacement removes the old account, or explicitly
migrate each eligible lot and its owner index under the RWA transfer rules. Test the chosen
behavior for an account that owns a lot.

## Checked: no balance is overwritten

`rekey_account_id` near `multisig.rs:945` removes and inserts without reading the destination. The
destination preflight, the absent successor account and the account check of every intervening
maintenance collection make an overwrite impossible in the model: every snapshotted key of the
successor is empty when checked and still empty when written, each stored balance moves once, and
every total is unchanged (`Rekey.Whole.replace_balances`, `Rekey.Whole.relocated`). The theorem
assumes that the enumerated balance keys are complete and distinct, as the account range of the
table is.
