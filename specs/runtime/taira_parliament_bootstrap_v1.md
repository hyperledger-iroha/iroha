# Certified anonymous Parliament activation on Taira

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
  `iroha.governance.parliament.transition.submit.v1`.

The change set contains no Spartan definition, parameter or SCCP change. The release compiles this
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

The certificate must be the sole instruction of a direct external transaction on the universal
root. The boundary requires the exact Taira deployment and the scheduled roster. It also checks the
expiry and the notice, and that the proposer account exists. It recomputes the change set from
committed State and refuses any difference. The handler calls `change_set::enact` and retains the
certificate at `runtime/taira_parliament_bootstrap/certificate`.

The first committed schedule consumes the authorization. No later certificate is accepted, even
after a lapse. Every validator attests as usual, and `activate_due` applies the change set at its
height. `iroha taira parliament-bootstrap prepare|sign|assemble` builds the certificate offline from
the drafted change-set JSON.

## Authority after activation

The following holds only while the retained change set is `Activated`, and only on this chain:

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
  record must still be `Scheduled` and approved at the receipt's height. The rule does not depend on
  node configuration. All four validators must run this release before the certificate is used.
