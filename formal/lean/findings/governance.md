# Governance findings

Each finding names the Rust location, a concrete state, the theorem that shows it and a proposed
fix. The theorems are about the models in `Iroha/Isi/Governance`; no live network was tested.

## 1. A juror of an anonymous Parliament attempt can take its citizenship bond back

`UnregisterCitizen` consults `parliament_member_reference_counts` and the plain conviction locks
(`crates/iroha_core/src/smartcontracts/isi/world.rs:10817`, `ensure_citizenship_bond_releasable`).
The counts are derived from `world.parliament_attempts` only
(`crates/iroha_core/src/state.rs:3989`). `store_attempt` of the anonymous family
(`crates/iroha_core/src/state/parliament_anonymous_tables.rs:62`) maintains no count, and account
unregistration (`smartcontracts/isi/domain/asset_alias_scope.rs:2152`) and multisig rekey
(`smartcontracts/isi/multisig/parliament_rekey.rs:158`) read the same counts. The ballot design states that bond
retention depends on draws, seats and attempt state (`specs/parliament_private_ballot_design.md`,
incentives paragraph at line 1234).

State: candidate testing is selected, an anonymous attempt is nonterminal, its Policy Jury election
is drawn and citizen C registered its credential (an accepted seat). C submits
`UnregisterCitizen`: the bond is released and C stays seated, votes, and may fund a second citizen
with the same units. `Iroha.Isi.Governance.Findings.seated_member_unregisters_counterexample`.

Fix: count the drawn candidates of open elections and the seats of nonterminal anonymous attempts
into the retention check (in `store_attempt`, or by reading the due index in
`ensure_citizenship_bond_releasable`), and use the same predicate in unregister and rekey.

## 2. Bond and citizenship custody is an ordinary account, and citizen records do not retain it

The numeric debit checks protect native escrow, SoraFS, SCCP, FX, KAGEMUSHA, game and privacy
custody (`smartcontracts/isi/asset.rs:813`, `:2251`, `:2280`, `:2294`, `:2318`, `:8378`). No check
protects `gov.bond_escrow_account`, `gov.citizenship_escrow_account` or
`gov.slash_receiver_account`, so a signer that controls one of them can move bonds with an ordinary
`Transfer`. The defaults use one account for all three roles, with a public key that also appears in
`demo/alice.toml` (`crates/iroha_config/src/parameters/defaults.rs:4334`); the Taira runbook
requires a fresh, discarded key instead. `RegisterCitizen` also accepts the escrow account itself as
owner: the movement is escrow to escrow, adds nothing and records an unbacked bond (`lock_voting_bond`
refuses its own custody accounts; `world.rs:10734` does not).
`Findings.custodian_bond_counterexample`. The solvency theorem `Public.reachable_covered` therefore
needs the explicit `custodian` hypothesis.

`CitizenshipRecord` stores only the amount and height. `UnregisterCitizen` releases from the
configuration of the executing block (`world.rs:1883`, `citizenship_asset_ids`), so after a change of
`citizenship_asset_id` or `citizenship_escrow_account` every earlier bond is claimed from an escrow
that never received it. `Findings.config_change_uncovers_counterexample`. Conviction locks already
retain their custody identities.

Fix: refuse user debits of the configured governance custody accounts (a source policy like the SCCP
one), refuse those accounts as bond owners, and store the custody asset and account in
`CitizenshipRecord`.

## 3. One juror can veto any proposal by withholding its ballot (plain timed-OVN path)

A hidden ballot seals only with one record per surviving registered participant
(`crates/iroha_core_timed_ovn/src/evidence.rs:1866`, `seal_ballots`; model theorem
`Parliament.chunk_complete`), and only the participant itself can declare a dropout
(`world.rs` `RecordBallotDropout`, before the freeze). A juror that registers and then submits
nothing leaves the ballot in `TimedCommitment`; after the commitment deadline anyone submits
`FailBallotNoResult`, and on the last permitted sequence the attempt becomes `Rejected`
(`crates/iroha_core/src/governance/parliament/reducer_ballot.rs:576`).
`Parliament.withholding_veto_counterexample`. The source already marks this path for retirement
(TODO at `reducer_ballot.rs:60`, specs 12.2 step 4).

Fix: until the path is retired, exclude a survivor that produced no record from the next ballot
sequence of the body.

## 4. Musubi Parliament instructions cannot succeed

**Source review** on 2026-12-02 at `46bf38daa8`. The plain attempt creator looks up an
already-admitted proposal by its typed fingerprint. The historical exact-due test passed after its
fixture inserted a proposed Musubi record and supplied a certificate. It establishes the enactment
step. Creation of the initial record through an instruction remains **Pending**.

The historical log
`../../../artifacts/continuation-20261114/r-phase4/runs/core-head-rerun.log#L1671`
is outside the tracked checkout. The review cited `world.rs:9318` and `world.rs:21574`.
See the current [proposal lookup](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L9305),
[certificate fixture](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L21720)
and [Musubi enactment test](../../../crates/iroha_core/src/smartcontracts/isi/world_parliament_due_effect_tests.rs#L181).

`verify_parliament_decision` needs an enacted `ProposalKind::MusubiRegistryGovernance` record in
`governance_proposals` (`smartcontracts/isi/musubi.rs:4020`). The production callers of
`put_governance_proposal` are the `Propose*` handlers (eight call sites, `world.rs:2961` to `:3960`);
none builds that kind, and the anonymous family stores its own attempts and enacts runtime proposals only. Package recovery,
alias retarget, artifact takedown and registry policy changes are therefore refused in every
reachable state. `Findings.no_other_kind_counterexample`,
`Findings.musubi_unreachable_counterexample`.

Fix: add an admission instruction for the typed Musubi action, bound to its proposer, or remove the
four instructions.

## 5. Anonymous attempt creation is free and takes a capped slot

`CreateAnonymousParliamentAttemptV1` reads no permission, bond or fee of the signer
(`smartcontracts/isi/parliament_anonymous.rs:230`), and creation is refused while
`max_nonterminal_attempts` attempts are nonterminal. One signer can create that many attempts for
arbitrary proposal content; an attempt whose sortition nobody registers never becomes terminal, so
the slots can be held and every further creation refused. `Anonymous.CreateAttempt.create_permissionless`
and `starved_counterexample`. The design lists capacity exhaustion as an availability risk but gives
junk attempts no expiry.

The same handler does not compare the signer with the operator bound in the content
(`Kind.operator`): an attempt for a `DeployContract` naming another operator is stored
(`operator_unbound_counterexample`), while the plain family requires the exact operator and its
permission. Only runtime proposals execute today and they use their own checked creator, so this is
latent until other effects are enabled.

Fix: require a bonded citizen (or the plain proposer rule of the kind) and the bound operator, and
end an attempt whose sortition is not registered within a frozen window.

## 6. A committed provenance policy does not bind runtime-upgrade proposals

`ProposeRuntimeUpgradeProposal` passes `provenance = None`, for which `admit_proposal` skips
`check_provenance` (`crates/iroha_core/src/runtime/change_set.rs:964`). A committed
`RuntimeProvenancePolicyV1` is enforced only for the endorsed instruction, so a holder of
`CanProposeRuntimeChangeSet` bypasses it by submitting the baseline one.
`Proposal.ProposeRuntimeUpgradeProposal.provenance_not_checked`. The source documents this as the
frozen baseline; the policy is effective only once governance retires the baseline instruction
definition.

Fix: retire the baseline definition in the same governed change that commits a provenance policy, or
check provenance at enactment for both instructions.

## 7. The unlock sweep destroys restitution claims

The block-start sweep removes an expired lock with its `slashed` counter
(`crates/iroha_core/src/state.rs:31430`). `RestituteGovernanceLock` needs the lock
(`world.rs:2356`), so a restitution decided after expiry is refused although
`governance_slashes` still records the slash. `Findings.restitution_lost_after_unlock_counterexample`.

Fix: keep a lock with `slashed > 0` (amount zero) until the slash ledger is settled, or pay late
restitutions to the owner directly.
