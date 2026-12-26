# Nexus fee sponsors, endorsements, Musubi, identity and space directory: findings

The Lean theorems are about the models in `Iroha/Isi/{Nexus,Musubi,Identity}`. Rust lines are those read on 2026-11-30. Each entry was confirmed by reading the named Rust code; none was executed against a node.

The first five findings concern Global sponsorship. The private selection on an
independently signed data space root refuses relay leases, reserves the restricted
fee currency balance for the sponsor ledger, excludes custody as sponsor,
returns withdrawals only to the sponsor, and permits closure from staging.
[FeePrivate](../Iroha/Isi/Nexus/FeePrivate.lean)
checks the principal postings and additional guards. The full private lifecycle,
queue reservations, and execution fee debits still need a composed solvency proof.

## A fee-sponsor spend lease has no maximum lifetime and cannot be removed

`RegisterVerifiedFeeSponsorVaultAllocation` only requires `expires_at_height >= height` (`crates/iroha_core/src/smartcontracts/isi/world.rs:15534`). A lease with `expires_at_height = u64::MAX` is admitted whenever some shorter lease is. `locked_fee_sponsor_vault_capacity` (`world.rs:1085`) counts it at every height, no instruction removes a lease, and no production path writes the usage rows that would reduce it. A delegated manager (`CanManageFeeSponsorProgram`, which deliberately may not withdraw) can therefore lock the sponsor's whole vault: every `WithdrawFeeSponsorProgram` fails at `world.rs:16831`, and every later revision is refused because the lease "never drains" (`state.rs:22017`).

State: one active program, vault 100, one lease of 100 with expiry `u64::MAX`, usage 0. Withdrawing 1 fails at every height.

Theorems: `Fee.Register.unbounded_expiry_counterexample`, `Fee.Withdraw.locked_forever_counterexample`, `Fee.Activate.blocked_forever_counterexample` ([FeeLeases](../Iroha/Isi/Nexus/FeeLeases.lean)).

Proposed fix: bound the lease lifetime by a root parameter at registration, and add a sponsor-only release of a lease without unsettled usage. Until then, reserve lease registration to the sponsor itself.

## Sponsored fee charges ignore capacity locked by live leases

Registration and withdrawal keep `locked <= vault`, but `evaluate_fee_sponsor_capacity` (`executor.rs:2973`, vault check at `executor.rs:3086`) only keeps the reserve floor, and `debit_fee_sponsor_program` (`executor.rs:5716`) subtracts from the same vault row. State: vault 100, live lease 100, budget 60 per transaction and reserve 0. A charge of 60 is admitted and leaves 40 behind a lease of 100, so the lease is no longer funded.

Theorems: `Fee.Charge.ignores_leases_counterexample`, `Fee.Charge.overdraws_lease_counterexample` ([FeeDebit](../Iroha/Isi/Nexus/FeeDebit.lean)).

Proposed fix: require `vault >= amount + max(reserve_floor, locked)` in the capacity check, or move leased capacity out of the spendable row when a lease is registered.

## The pooled sponsor custody balance has no source guard

SoraFS reserve, SCCP, FX, native escrow, bond-vault and KAGEMUSHA balances are refused as sources of ordinary movements. The `User` branch of `ensure_resolved_numeric_asset_transfer_policies` (`smartcontracts/isi/asset.rs:8752`) does not refuse `sponsor_vault_custody`, whose default is an ordinary Ed25519 account (`iroha_config/src/parameters/defaults.rs`, `sponsor_vault_custody_account_id`). A holder of that key, or of `CanTransferAssetWithDefinition` for the fee asset (`asset.rs:2100`), can move the pooled balance with a plain transfer while every `fee_sponsor_vaults` row stays. The solvency theorem `Fee.Reachable.solvent` therefore needs the assumption `Env.balance` that nothing else debits custody; `Fee.custody_drain_counterexample` shows that the assumption is necessary ([FeeCatalog](../Iroha/Isi/Nexus/FeeCatalog.lean)).

Proposed fix: add `ensure_not_fee_sponsor_custody_source` to every user movement and burn path, with `FeeSponsorCustody` as the only exception.

## A program whose sponsor is the custody account can be funded from nothing

`CreateFeeSponsorProgram` (`world.rs:16247`) accepts any existing sponsor. If the sponsor is the custody account, `FundFeeSponsorProgram` (`world.rs:16668`) transfers custody to itself: the vault row grows by the amount, the balance does not. A later withdrawal pays real custody funds of other programs to the payout account. It needs the custody key or a manager and transfer permission for it, so it is defence in depth, but it breaks the coverage invariant without any other error.

Theorem: `Fee.Fund.self_sponsor_counterexample` ([FeeSolvency](../Iroha/Isi/Nexus/FeeSolvency.lean)).

Proposed fix: refuse `sponsor == sponsor_vault_custody` (and `payout_account == sponsor_vault_custody`) at creation.

## A funded program that cannot activate keeps its vault forever

A program is created `Staged` and can be funded in that state. Only an active program can be paused (`world.rs:16481`), only a paused or closing one can be withdrawn from (`world.rs:16760`), and a staged revision cannot be replaced (`world.rs:16305`). If the one staged revision has a budget the vault cannot meet (for example a reserve above what the sponsor holds, or an asset that is later unregistered), then pause, begin-close, close, withdraw and stage all fail, and activation of that revision fails. The funds have no exit.

Theorem: `Fee.stranded_counterexample` ([FeeStranded](../Iroha/Isi/Nexus/FeeStranded.lean)).

Proposed fix: allow `BeginCloseFeeSponsorProgram` from `Staged` (and clear the staged revision), or let the sponsor unstage a revision.

## Anybody can spend the endorsement of a pending domain registration

**Admission checked** on 2026-12-02 by `isi_findings::standalone_domain_endorsement_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused standalone endorsement submission before it consumed an endorsement.

`SubmitDomainEndorsement` (`world.rs:15428`) is permissionless and records the body hash of a valid endorsement; the domain need not exist. `Register<Domain>` verifies the endorsement in its metadata through the same helper (`world.rs:14967`), which refuses an already recorded body (`world.rs:15165`). A party that sees the registration transaction submits its endorsement first and the registration fails; the committee must sign a new body each time. The endorsement also does not name the registrant.

Theorem: `Endorsement.Submit.front_run_counterexample` ([EndorsementSubmit](../Iroha/Isi/Nexus/EndorsementSubmit.lean)).

Proposed fix: bind the endorsement body to the registering account and consume it only in `Register<Domain>`, or accept a recorded, unexpired body there.

## A revoked manifest's AXT policy can stay in force

`rebuild_axt_policies_from_space_directory` (`state.rs:24926`) keeps every policy of an active lane when no binding is derivable but some manifest is still active. State: data space 1 has a lane and the active manifest of UAID 5; data space 2 has no lane and the active manifest of UAID 6. Revoking (or expiring) the manifest in data space 1 leaves no derivable binding, `had_active_manifest` is true because of data space 2, and the policy of data space 1 keeps the revoked root. Handle issuer resolution still fails closed (`resolve_axt_issuer_binding` finds no active manifest), but code that compares only with the policy snapshot, such as the fee-sponsor lease registration at `world.rs` ("manifest root does not match the frozen AXT policy"), still accepts the revoked root.

Theorem: `Identity.Space.Revoke.stale_policy_counterexample` ([SpaceCatalog](../Iroha/Isi/Identity/SpaceCatalog.lean)); `rebuild_rooted` proves that the ordinary branch is sound.

Proposed fix: in that branch also remove every policy whose data space has no active manifest with that root, or delete the branch.

## Publishing a manifest ignores its activation and expiry epochs

`PublishSpaceDirectoryManifest` marks the record activated at once (`smartcontracts/isi/space_directory.rs:42`, `nexus/space_directory.rs:472`); `is_active` never looks at the epoch. A manifest scheduled for a future epoch immediately binds its account to the data space, supplies lane identity tags (`extract_lane_identity_metadata`, `nexus/space_directory.rs:155`) and becomes the AXT policy root; one whose expiry has passed is active until the next block-start pass. The asset-permission evaluation itself (`AssetPermissionManifest::ensure_epoch_active`) does check epochs.

Theorem: `Identity.Space.Publish.ignores_epochs_counterexample`.

Proposed fix: refuse a past expiry, and either refuse a future activation epoch or add a scheduled state that the block-start pass activates.

## A revoked or superseded manifest can be published again

Publication replaces the stored record unconditionally (`space_directory.rs:44`) and clears expiry and revocation, with no monotone activation epoch or revision. Any publisher of the data space can replay a revoked manifest unchanged, or replace a newer manifest by an older one.

Theorem: `Identity.Space.Publish.revives_counterexample`.

Proposed fix: require the activation epoch (or issue time) to exceed that of the stored record, and refuse a manifest hash that was revoked.

## Account registration can squat opaque identifiers

`Register<Account>` stores a self-asserted UAID and `opaque_ids` and inserts `opaque_uaids` rows without a receipt or a claim row (`smartcontracts/isi/domain/asset_alias_scope.rs:1362`). `ClaimIdentifier` then refuses the identifier for every other UAID (`identifier.rs:270`); the eviction path looks only at claim rows, and `RevokeIdentifier` needs one, so neither the policy owner nor the rightful account can clear it. An observer of a pending claim can front-run it this way.

Theorem: `Identity.ClaimId.squatted_counterexample` ([Catalog](../Iroha/Isi/Identity/Catalog.lean)).

Proposed fix: refuse opaque identifiers at registration and rekey unless a verified claim is presented, so that `opaque_uaids` rows exist only with claim rows.

## Revoking an identifier does not consume its receipt

`RevokeIdentifier` deletes the claim (`identifier.rs:327`) and nothing records the receipt, so the claimed account can replay the same receipt and is bound again while the receipt is valid (at most two minutes after opening). A revocation by the policy owner is therefore not effective inside that window. For the same reason every claim's own expiry is at most two minutes after opening, after which the identifier can be claimed by another account.

Theorems: `Identity.Revoke.replay_counterexample`, `Identity.ClaimId.lease`.

Proposed fix: keep a tombstone with the receipt hash until the receipt's expiry, and store a claim lifetime that is not the resolver lease.

## `phone#retail` belongs to whoever registers it first

Registering a RAM-LFE program and an identifier policy needs only that the authority is the declared owner (`ram_lfe.rs:21`, `identifier.rs:22`). The first account to register the program `phone_retail` and the policy `phone#retail` supplies its own resolver, opener and attestor keys and thereby controls the network's phone identifiers, and names cannot be re-registered. The independence check between the keys does not help, because one party chooses all of them.

Theorems: `Identity.RegisterProgram.permissionless`, `Identity.RegisterPolicy.permissionless` ([Policy](../Iroha/Isi/Identity/Policy.lean)).

Proposed fix: require a governance permission, or genesis registration, for the reserved phone program and policy.

## Removing a Musubi package member leaves its invitations open

**Admission checked** on 2026-12-02 by `isi_findings::musubi_package_member_removal_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused maintainer removal before it could change membership or invitations.

`RemoveMusubiPackageMaintainerV1` (`smartcontracts/isi/musubi.rs:1518`) deletes the member row and nothing else. `plan_package_governance_advance` rebinds every pending invitation to the new governance revision (`musubi.rs:2241`), so the compare-and-set on the invitation never fails. Consequences: an account that was invited twice, accepted once and is then removed can accept the second invitation and is a member (or owner) again; and an owner who issued owner invitations to its own other accounts before being removed keeps them open until they expire.

Theorems: `Musubi.Remove.rejoin_counterexample`, `Musubi.Remove.offers_survive_counterexample` ([Invitations](../Iroha/Isi/Musubi/Invitations.lean)).

Proposed fix: on removal (and on demotion of an owner) revoke the pending invitations addressed to the member and those it issued.
