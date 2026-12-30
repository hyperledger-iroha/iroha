# Asset instruction findings

## A payment fee can have the wrong local post-balance when its two keys coincide

**Source review** on 2026-12-02 at `09fb4c9460`. Retail enrollment rejects the current treasury. That guard constrains which wallets can enroll under a given policy. The balance after transaction finalization with coincident keys remains unverified. [Enrollment guard](../../../crates/iroha_core/src/retail_fee.rs#L912)

The customer fee finalizer reads both balances before its two assignments. It writes the payer's pre-balance minus the fee, then the treasury's pre-balance plus the fee. When both keys denote the same holding, the second assignment replaces the first. For example, in the local arithmetic model a shared balance of 10 minor units and a fee of 1 leave 11 units where a self-movement should leave 10. The checked bounds permit both assignments. [Rust fee assignments](../../../crates/iroha_core/src/retail_fee.rs#L1298)

`Payment.fee_key_alias_counterexample` proves this local disagreement for every positive, funded fee whose credited balance fits in `u64`. `Payment.disjoint_fee_writes_conserve` gives the conservation equation on distinct keys. These results concern the balances at the assignment ports. Acceptance of a transaction with coincident keys through contract execution, reward processing, and the block evidence checks remains unproved. [Lean proofs](../Iroha/Isi/Asset/FeeWriteOrder.lean)

Use a single checked transfer operation with explicit self-transfer semantics. Keep the corresponding receipt, treasury credit and transcript consistent with the actual net movement. If the policy excludes self-collection, enforce that exclusion before queuing any output.

## Daily-limit delegation can clear weekly and monthly controls

The permission `CanSetAssetTransferDailyLimit` authorizes daily outbound-limit changes. The setter checks that a delegated request contains only a daily entry, then replaces the complete limits vector and removes usage for every window omitted from that vector. The previously configured weekly and monthly controls are outside the scope of the delegate's permission. [Permission definition](../../../crates/iroha_executor_data_model/src/permission.rs#L705) · [Control authorization and replacement](../../../crates/iroha_core/src/smartcontracts/isi/asset.rs#L10036)

`Controls.delegated_day_scope_counterexample` exhibits the local transition. A record with a weekly limit of 50 and weekly usage of 40 loses both fields when the authorized daily update writes a daily limit of 10. Preserve the other limits and their accumulated usage when the daily delegation authorizes the change. Reserve full replacement for the definition owner or genesis authority. [Lean counterexample](../Iroha/Isi/Asset/ControlsScope.lean)

## The fee hooks in ordinary transfer application preserve the prepared balance

Both endpoints settle before the ordinary transfer computes its delta. Within the subsequent fee window, payment observation changes only transaction bookkeeping. The first settlement advances the calendar cursor, and a second settlement at the same ledger clock cannot collect a second receipt. `Numeric.Transfer.no_stale_fee_delta` follows a successful registered transfer through transcript reservation and both hooks to the actual principal call. It proves equality of the entire model ledger and agreement with the prepared debit and credit, including self-transfers. Its premise requires each protected wallet record to identify the account under which it is stored. `Maintenance.history_keyed` proves this premise for histories of the protected writer starting from an empty table. [Transfer preparation](../../../crates/iroha_core/src/smartcontracts/isi/asset.rs#L7110) · [Transfer application](../../../crates/iroha_core/src/smartcontracts/isi/asset.rs#L283) · [Payment observation](../../../crates/iroha_core/src/retail_fee.rs#L1152) · [Registered transfer theorem](../Iroha/Isi/Asset/NumericTransfer.lean) · [Fee-window lemmas](../Iroha/Isi/Asset/NumericFeeFrame.lean) · [Wallet histories](../Iroha/Isi/Asset/RetailCursor.lean)
