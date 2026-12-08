# Registry findings

## Multisig registration rekeys an identity that nobody proved to control

**Reproduced** on 2026-12-01 on a four-validator network (daemon b695c5c55d, same handler): the owner of
the leased alias `victim@repro.universal` was unregistered; an account without any permission
registered a multisig anchored at it. The lease owner became the attacker's multisig. The victim could
register again, but binding the alias back was refused with `alias.owner.conflict`.

`MultisigRegister` names an anchor account and a specification. When the anchor is unregistered,
`execute_register` (`crates/iroha_core/src/smartcontracts/isi/multisig.rs:1702`) registers it for
any signer and then calls `rekey_multisig_account` (`:454`), which moves everything keyed by the
anchor to the identity derived from the specification. No signature, lease or permission of the
anchor is required, and the two identities may differ. Account removal keeps alias leases and
unclaimed bond entitlements of the removed identity by design
(`crates/iroha_core/src/smartcontracts/isi/bond.rs:1503`), and a labelled registration needs a
lease that the identity owns before it is registered, so unregistered identities do hold state.

State: identity V is not registered; a coupon entitlement of 50 units is unclaimed under V, and V
owns an active alias lease that is not bound yet. Mallory signs `MultisigRegister` with anchor V
and a one-of-one specification of her own key. V is registered and rekeyed in one step; the
entitlement and the lease now belong to Mallory's multisig, and V can be registered again only if
no alias continuity was recorded. `MultisigRegister.fresh_permissionless` proves that a fresh
registration never consults its signer, and `MultisigRegister.takeover_counterexample` that every
successful one with a different derived identity applies the entitlement, ownership and lease
migrations of the anchor. The four-validator run confirmed the lease transfer. The entitlement
transfer is covered by the model.

**Fixed** by the release addition `iroha.multisig.derived_registration.v1`
(`crates/iroha_core/src/runtime/multisig_registration.rs`, `specs/runtime_upgrades.md`). Under it the
anchor must be the identity derived from the specification, so a registration never rekeys:
`MultisigRegister.anchor_derived`, `foreign_anchor_refused` and `fresh_moves_nothing` prove that a
successful registration names the derived identity, that any other anchor is refused whoever signs,
and that a fresh one moves no entitlement, ownership or lease. The baseline handler is frozen and
unchanged: a root stays exposed until its governance activates the addition.

## Any account may change the TTL of an existing multisig registration

The branch of `execute_register` for an existing account requires the same signatories, quorum, home
domain and universal identity, but not the same transaction TTL, and consults no signer. Any
account can set the TTL of any multisig account to one millisecond. A proposal may not outlive that
TTL, so no new proposal can be approved until somebody sets it back.
`MultisigRegisterExisting.existing_permissionless` states the missing check; the test
`only_the_account_changes_its_ttl_under_the_successor` shows the change on the baseline.

**Fixed** by the same addition. `MultisigRegister.replay_ttl` proves that a successful replay
by another account retains the existing TTL. The catalog witness
`registration_and_owner_replay_succeed` registers the derived account, replays as its owner,
and reads the stored TTL before and after the update.

## Initial executor denies issuer-only retail enrollment

**Reproduced** by `isi_findings::initial_executor_denies_issuer_only_retail_enrollment` on 2026-12-02 in the shared checkout at `46bf38daa8`. The issuer predicate succeeded for the wallet's primary alias. The Initial executor then refused the metadata write and left the wallet unenrolled.

The Initial executor applies two admission checks to a boxed account metadata write.
The first check admits the `retail_fee_enrollment` key for native issuer validation.
The second requires account ownership or an exact `CanModifyAccountMetadata` token
on every account metadata write. The native enrollment handler specifically requires
the issuer and wallet to be distinct accounts. See
`crates/iroha_core/src/executor_initial_permission_authority.rs:2477`,
`crates/iroha_core/src/executor.rs:9426` and `crates/iroha_core/src/retail_fee.rs:885`.

For example, take block height 2 with committed genesis history. Account 1 is an issuer
with exactly `CanRegisterAccount` for domain 7 and no assigned roles. Existing account 2
has its primary alias in domain 7. On a boxed write of `retail_fee_enrollment = true`
for account 2, the second check refuses account 1 before the native handler can read
the enrollment record or fee policy. The theorem `issuer_enrollment_counterexample` in
`Iroha/Isi/Registry/MetadataAccount.lean` proves this refusal of the model's admission
checks for every ledger satisfying the stated permission conditions.

Apply the same key-specific set exception in the second check, or route the boxed write
through one shared admission decision. Keep the native issuer, retirement, treasury and
policy checks. Keep removals of the enrollment key prohibited. A regression test should
exercise the full Initial executor with the issuer capability alone.

## First direct permission insertion reports pre-existing membership

**Helper evidence** on 2026-12-02 from `isi_findings::first_direct_permission_insertion_reports_pre_existing_membership` in the shared checkout at `46bf38daa8`. The helper reported prior membership on an absent row. The boxed grant succeeded once, refused a duplicate and left one token. The grant handler discards the Boolean, so these instruction results cannot expose the helper defect. [Grant handler](../../../crates/iroha_core/src/smartcontracts/isi/account.rs#L940)

**Corrected on 2026-12-09.** The first grant now reports an absent prior membership. Revoking the final direct grant removes the empty row, restoring the original permission commitment. A storage-level regression exercises a first grant, a duplicate, partial revocation, last revocation and a missing revocation. Certified signed transactions separately check the instruction outcomes and charged fees. [Storage regression](../../../crates/iroha_core/tests/isi_findings.rs)

The Lean model proves that the return bit equals membership before insertion for every
prior set, and that revoking the only token leaves no direct row. The state transition
uses the resulting membership to determine physical presence. [Permission table model](../Iroha/Isi/Registry/PermissionTables.lean)

## Domain retirement retains asset-definition aliases

**Reproduced** on 2026-12-02 by `isi_findings::domain_retirement_retains_asset_definition_aliases` in the shared checkout at `46bf38daa8`. After the domain owner retired the domain, the applied transaction had removed the domain and definition. Resolving the alias still returned the old definition ID, and looking up the binding by that ID returned the same alias. [Run](../../../artifacts/isi-findings-20261201/current-test.log)

Take one definition in the domain with an alias recorded in both indexes. The domain's
per-definition loop removes the definition and leaves both alias entries. The resolver checks the
binding and its expiry without checking that the definition still exists.
`LifecycleUnregisterDomain.dangling_alias_counterexample` proves for the complete instruction
model that every successful teardown keeps both directions of the alias of each definition it
deletes. `LifecycleDomainRetirement.alias_integrity_counterexample` exhibits a concrete state for
the loop.

See `crates/iroha_core/src/smartcontracts/isi/world.rs:17668`,
`crates/iroha_core/src/state.rs:8802` and `crates/iroha_core/src/state.rs:23416`.
Call `clear_asset_definition_alias` for each definition in the same transaction, as the
individual retirement does in `crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs:2754`.

## Account removal keeps escrow parties and native multisig rows

`Unregister<Account>` (`domain/asset_alias_scope.rs:1408`) refuses escrow custody accounts and
active VPN clients. It neither checks nor rewrites the seller and buyer of a live native escrow,
the native multisig state, the signatory index or live proposals, and it deletes the transaction
sequence (`:2251`). `AccountRemoval.retained_rows_counterexample` proves for the complete model
that a successful removal leaves the seller and buyer indexes and the multisig and proposal rows
of the account exactly as they were, and its sequence absent.

State: account A is the seller of an open escrow and unregisters itself. Cancellation and expiry
then credit an absent account and are refused until somebody registers A again, which any signer
may do. A multisig account with an unexpired proposal that has one of two approvals can be removed
through its quorum and registered again as a bare account; the old approval still counts. After
the same steps the per-account sequence accepts a signed transaction with a lower sequence number
that the old account had already passed, when the transaction itself was never committed.

Refuse removal while the account is a party of a live escrow or has a live proposal, remove the
native multisig rows with the account, and keep the sequence row, or refuse re-registration.

## A universal identity belongs to whoever registers it first

`Register<Account>` (`domain/asset_alias_scope.rs:1268`) accepts any UAID that no account holds.
Nothing ties the UAID to the registered controller, and any signer may register any identity.
Publishing a data space manifest does not require the UAID to be bound
(`crates/iroha_core/src/smartcontracts/isi/space_directory.rs:24`). The insertion rebuilds the
memberships of the UAID.

State: the publisher of data space 7 has an active manifest for UAID u and no account holds u. A
signer registers a fresh account of its own with UAID u. That account becomes the member of data
space 7, and the intended holder can no longer bind u.
`AccountCreation.uaid_claim_counterexample` proves the membership for every successful
registration with such a UAID.

Require proof of UAID control at registration (for example a signature of the manifest issuer or
an authenticated claim), or require a bound UAID before a manifest can become active.
