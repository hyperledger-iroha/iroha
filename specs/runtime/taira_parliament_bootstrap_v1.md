# Certified anonymous Parliament activation on Taira

The deployment scope is the complete chain and genesis pair. Two independent owner
decisions exist, each for one four-seat certificate. Neither authorizes a transaction on
the other deployment. Both are limited to anonymous Parliament and its required
dependencies. Other certified installation paths retain their original genesis checks.

## Public Taira 2536

On 2026-12-26 the owner confirmed the [limited 2536 decision](owner-authorization-parliament-bootstrap-2536-20261226.json).
Its exact SHA-256 is `faabe5d361e065695f1f0592bbae86fe9969ebdfbe7bacdaab61528c1073aa36`.
The model pins the digest, the complete genesis and chain, the predecessor selection
and the SHA-256 of the 50 canonical account ID bytes of the signer of the sole
committed transaction in [block 1,860](https://taira.sora.org/v1/explorer/blocks/1860).
Only that account may exercise the bootstrap proposer authority. The signed notice
is 100 blocks, 86,400,000 ms from scheduling and a 3,600,000 ms approval cushion.
The certified schedule uses a single effective height. A subsequent ordinary runtime
proposal takes its own notice and support window from committed policy.

This owner decision is distinct from the signatures, support attestations and the
activation receipt. Its digest cannot activate `iroha.npos.election.v1`. That addition
requires a separate anonymous runtime-upgrade proposal and a binding Parliament result.

### Committed public Taira receipt

The [instruction in block 2,282](https://taira.sora.org/v1/explorer/blocks/2282)
is a historical receipt. Its four validator signatures cover authorization digest
`1905168a84688aab19aabdc64edc9bb965674cfbf9e5c3e3cec20e30636b8840` and
plan ID `4b517b5da45f210ceaef63cba0b16e0f97bdc9740957714bf65c9f253392d25b`.
The exact plan commits to the same proposer and predecessor and its original notice of
one block and 1,800,000 ms with zero cushion. It activated at 2,291. The original
authorization document for this digest has not been recovered. The published decision
above stays unchanged.

The queue refuses this consumed authorization. During replay the exact height, parent,
block, signed intent and [canonical instruction](../../crates/iroha_data_model/src/runtime/taira_parliament_bootstrap/taira-2536-block-2282.nrt)
must all match. The instruction SHA-256 is
`6e9dae8b5d709e24165d93b28b386157be99585508545c20995a9e1e96519c18`.
The full certificate, roster, original scope, expiry and release-catalog checks
still apply. Later proposals use the original authorization and plan together only
while the authenticated State retains that exact activated schedule. The receipt
cannot authorize another bootstrap, a Time or Ironwood activation, or a pool.

## Original Taira 4978

The network owner authorized one four-seat Taira certificate on 2026-12-02. Its only use is to
activate the anonymous Parliament family `iroha.governance.parliament.anonymous.v1` and what that
family strictly needs. The retained authorization is
`owner-authorization-parliament-bootstrap-20261202.json`, SHA-256
`6b31722aa92491584b0180164c51059ecaf69897691c1a6688e95a2c0752fe20`. The owner's confirmation is
recorded in `owner-authorization-parliament-bootstrap-20261202.confirmation.json`. The release pins
the digest as `TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1`, together with the compiled Taira chain
and network identities.

## Change set

The change set is the release's only activation of the family, `ReleaseCatalog::activation` of the
module, drafted against Taira's authenticated World at its current selection P. Use the node-side
draft, `POST /v1/runtime/upgrades/draft`, with that addition. It contains:

- the composed services profile, P's services plus `parliament_runtime_enactment_result_v1`, which
  selects the G3 result owner;
- one replacement for each active native implementation, with the same code and dependencies and
  the new profile (`Restrict Disabled`, `Deactivate`, `Activate`);
- the family's four interfaces, its implementation and its five tables, plus all bindings;
- `AdmissionClosed` from the effective height on the interfaces that P binds to
  `iroha.governance.parliament.attempt.create.v1` and
  `iroha.governance.parliament.transition.submit.v1`. A deprecated interface takes the closure.
  An effective admission closure or stronger restriction keeps its original height.

The change set contains no election, Spartan, parameter or SCCP change. The release compiles this
composition before Spartan's, so `iroha.kagemusha.spartan.v1` can still be drafted against the
post-bootstrap selection.

## Certificate and boundary

`ScheduleTairaParliamentBootstrapV1` has the tolerant wire ID
`iroha.runtime.taira_parliament_bootstrap.schedule.v1`. Like the other Taira schedules, it is excluded
from the baseline, so registering it changes no historical identity. The canonical
`TairaParliamentBootstrapPlanV1` binds:

- the chain, network and operation identity;
- the complete change set and the frozen notice;
- the ordered four-seat committee and the expiry;
- the owner authorization, release and source-closure digests;
- one runtime proposer account.

Its identity and signing preimage use their own `iroha:runtime:taira-parliament-bootstrap` domains.

A four-seat signature from another plan has no effect. The certificate must be the sole instruction of a direct external transaction on the universal
root. The boundary requires the exact Taira deployment and the scheduled roster. It also checks the
expiry and the notice, and that the proposer account exists. It recomputes the change set from
committed State and refuses any difference. The publication list contains exactly the definitions
missing at P. It is empty if P already holds them all. The handler calls `change_set::enact` and
retains the certificate at `runtime/taira_parliament_bootstrap/certificate`.

The first committed schedule on each deployment consumes its own authorization. No later certificate is accepted, even
after a lapse. Every validator attests as usual, and `activate_due` applies the change set at its
height. `iroha taira parliament-bootstrap prepare|sign|assemble` builds the certificate offline from
the drafted change-set JSON.

## Authority after activation

Core verifies the retained certificate and its deployment-specific digest on Taira’s universal root, then joins its signed change set
and notice to the record activated at the plan’s effective height. Both snapshot cuts check the
plan against their own height and original World rows. Local codec refusals defer the check.

- **Purpose.** An anonymous runtime-upgrade attempt created on the universal root has the purpose
  `NetworkBootstrap { authorization_digest, plan }`. `plan` is the certificate plan's identity. This
  is production authority, not qualification: `PARLIAMENT_BALLOT_QUALIFICATION_V1` stays `None` and
  `parliament_binding_ballot_available()` stays `false`. Other proposal kinds are refused. The
  binding is checked at creation, at retry (a retry keeps its predecessor's purpose), at credential
  registration, at G3 and at restore. Registration accepts the activated certificate in place of the
  candidate-testing selection that Taira's genesis lacks.
- **Proposer.** The named proposer stands in for `CanProposeRuntimeChangeSet`, for
  `CreateAnonymousRuntimeUpgradeAttemptV1` only. Later selections, including Spartan's, do not end
  this. Parliament still decides every proposal.
- **Result owner.** A production attempt is created only while the root selects the G3 result
  owner. A nonterminal production attempt is a live obligation. A change set that would drop the
  family's tables, the result owner, or the unrestricted transition and credential handlers lapses
  instead of activating.
- **Lane rule.** An attestation is accepted on the universal lane without a configured Parliament
  module when it is the sole instruction and attests a change set that a committed G3 receipt
  scheduled. That receipt must be `Enacted` and its attempt `Enacted` with `Schedule(cs)`. The
  attempt's execution anchor must equal the receipt anchor. The current `Scheduled` record must
  contain that exact change set, keyed by `cs.id()`, with the same approval height and timestamp.
  A local read or codec refusal defers the attestation. All four validators must run the
  replay-verified release before the certificate is used.

## Lifecycle witnesses

On Taira’s keyed, scoped-read selection, activation replaces the Time and Ironwood lifecycle
bundle and binds the four anonymous Parliament interfaces to a second native implementation.
Core checks this implementation against its compiled composition when producing a lifecycle
witness. The Python verifier checks the services profile, lifecycle bundle and Parliament owner
against the corresponding compiled identities. The two original single-owner combinations
remain valid for their historical cuts.

After Parliament enacts Spartan and all validators activate it, the wallet ledger and the
three Spartan instructions share a third native owner. Core checks the compiled successor
of the original ledger bundle, its services profile, and all four interface bindings.
The Python verifier pins the complete owner combination and authenticates each cut against
the same selection throughout a trigger's registration and continuation witness.
