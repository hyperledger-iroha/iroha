# Certified keyed State transition on Taira

Taira adopts the keyed State commitment (`iroha.keyed-state.radix-blake3.v1`) through the two
governed change sets of `specs/live_runtime_upgrades.md` §5.1: the kernel adoption, then the profile
cutover. This document covers only how those two change sets are scheduled and attested on Taira,
where the governed route has no proposer. It applies only to chain
`fc56984b-2be7-431d-840e-21514d1883f0` and its existing genesis-derived network identity. It is not
permission for a reset, a general Parliament, runtime-proposal, executor-upgrade or
role-management grant, a chain parameter change, or a third change set.

The Time and Ironwood authorization excludes a second transition
(`specs/runtime/taira_time_ironwood_v1.md`), so this one needs the owner's own retained
authorization, covering both ordered steps. Each plan names its SHA-256 in `authorization_digest`.
This release pins no digest: the record is written when the owner gives the go for signing, and all
four validators sign the digest with the rest of the plan. Implementation is not deployment
qualification, and the roll, each signing and each submission need the owner's separate go.

## Why certificates

Taira's selection is `fa2c1273…`: the compiled Time and Ironwood composition on the repair kernel
`iroha.kernel.taira_sorafs_repair.v1`. No account holds `CanProposeRuntimeChangeSet` or
`CanManageParliament`, the lane policy refuses every runtime-upgrade instruction without a
Parliament module, and the keyed drafter accepted only the baseline kernel. The Time and Ironwood
certificate is spent and admits only its own change set.

## The two change sets

`runtime::keyed_state::next_change_set` now also drafts the kernel adoption from exactly Taira's
Time and Ironwood selection. The repair kernel executes as the baseline kernel does; a second repair
stays refused under the adoption kernel, because the repair requires the baseline kernel and an
unconsumed bootstrap record. Every other selection with an unknown kernel is refused as before.

1. **Kernel adoption.** Publishes `adoption_kernel(&catalog.keyed_storage)` and sets it. Nothing
   else changes: the World commitment, services, bindings and storage stay.
2. **Profile cutover.** Installs every State-level storage owner, sets the keyed commitment profile
   and activates `CanReadStateRow`. Its predecessor is exactly the adoption's successor.

`runtime::keyed_state::taira_next_change_set` names the step from the committed selection and
refuses every selection but those two. The keyed selection is no predecessor, so there is no third
step.

## Certificate and boundary

`ScheduleTairaKeyedStateV1` has the new tolerant wire ID
`iroha.runtime.taira_keyed_state.schedule.v1`. No selection binds it. Its certificate contains a
canonical `TairaKeyedStatePlanV1` signed independently by every member of the exact four-seat
committee scheduled for the executing height, under its own signature domain. The plan binds the
chain, network, operation identity, one complete change set, frozen notice, committee, expiry, and
the owner authorization, release and source closure digests. Swapped, repeated or missing
signatures fail. Each step has its own certificate.

The certificate must be the sole instruction of a direct external signed transaction on the
universal root. The boundary validates the deployment, roster and expiry, and computes the only
allowed change set from the release catalog and the committed selection: the selection alone names
the step. An invalid certificate stays the unbound envelope it is on a release that kept this
payload opaque, so old and new validators commit the same rejection. A valid certificate requires
all four validators, and every observer that follows the chain, to run this release first: a
release that keeps the payload opaque rejects the schedule this release applies.

The handler calls `change_set::enact`, the path Parliament enactment uses, and retains the complete
certificate as the step's once-only receipt, at
`runtime/taira_keyed_state/kernel_adoption/certificate` or
`runtime/taira_keyed_state/profile_cutover/certificate`. Normal signed-transaction admission,
resource metering and fees remain mandatory. Scheduling selects nothing. The receipts carry
authority and only this handler writes them, as for the two earlier receipts.

`iroha taira keyed-state` prepares each certificate offline and contacts no node:

1. `draft-change-set` writes the exact change set of the next step from the selection that
   `GET /v1/runtime/upgrades` returns, and prints the step, the successor, and the count and digest
   of the definitions it publishes. With `--after-kernel-adoption` it drafts the cutover that follows
   the adoption of the pinned selection, so both plans can be signed in one sitting; the cutover's
   certificate is valid only once that exact adoption is selected.
2. `prepare` writes the unsigned canonical plan.
3. `sign --signer-index N --private-key-file PATH` writes one seat's public signature share. It
   runs once per validator and step, reads the key from an owner-private file and never prints it.
4. `assemble` verifies all four shares and writes one instruction for `iroha tx stdin`.

The tool derives the published definitions from this release; the boundary refuses any difference
from real State.

## Activation

Every current validator attests each change set with the ordinary `AttestRuntimeSupportV1`, drafted
and signed by its own node (`POST /v1/runtime/upgrades/attest/{id}`). At the start of the effective
height `change_set::activate_due` activates the change set if all four attested, its notice elapsed
and it still applies; otherwise it lapses and never applies. Every existing activation rule stays:
a live obligation that needs the predecessor kernel or commitment profile makes the step lapse
(§7.2), and so does a direct `CanReadStateRow` grant that predates the cutover.

The lane policy admits an attestation whose change set a retained keyed State certificate
scheduled, and nothing else. Before a certificate is retained every release refuses the same way.

A lapse selects nothing, so it leaves that step open: a new certificate, with a later height and
all four signatures again, replaces the lapsed receipt. While a step's change set is scheduled,
activated or cancelled, every other certificate for it is refused, and once its successor is
selected the exact-predecessor rule refuses too. A lapsed adoption does not open the cutover, and a
lapsed cutover leaves the adoption selected. Lapsed attempts leave their records and are ignored by
the lineage.

Each height must leave room for four attestation transactions and for traffic to reach it: idle
chains create no blocks.

## The cutover block

The block at the cutover's effective height captures the complete State twice, the execution image
and the published image, synchronously on every validator, charged to the execution pool. The
capture commits the node's effective policy cells with the rest of State, so the four seats must
agree on them or the block gets no quorum.

The local pool `pipeline.ivm_execution_max_bytes` defaults to 2 GiB. Startup requires at least
1,980,760,064 bytes for a maximum-depth public VM chain. State capture demand depends on World
size and sits outside that floor. The execution policy digest excludes this setting. A seat whose
pool cannot hold the two images defers the cutover block and withholds its vote.
Measured on this release with 160,000 World rows, a development build and synthetic values, the
two captures peak at 335,783,719 charged bytes and take about 3.2 s each with 256-byte values,
at about 704 MB with 1 KiB values, and at 1,195,943,719 bytes with 2 KiB values. These synthetic
captures fit within the default pool in isolation. Rehearse each seat's own peak before scheduling
the cutover and leave room for concurrent users of the pool.

`iroha3d --check-replay --rehearse-taira-keyed-state` takes both steps on a copy of a seat's store
in a discarded overlay, with throwaway keys, through the certified handler and
`change_set::activate_due`. For each step it reports whether it activated or the rule that made it
lapse, and the lane policy's verdict on the schedule and on an attestation before and after the
certificate is retained. Once the keyed profile is selected it captures the complete State twice,
the first image retained through the second as in the cutover block, and reports the keyed root,
the schema digest, a digest of every State-level cell, both capture times, and for each pool the
captures charge its limit, the bytes held with both images and the peak charged. A capture the
pool refuses is reported: that cutover block could not execute. Run it on every seat's copy with
that seat's configuration; seats whose reports differ in the root would not agree on the cutover
block, and the cell digests name the cell. The rehearsal skips transaction admission and the real
signatures and roster.

The same command serves a State the certificate does not cover, such as public Taira's
(`2536F596…`). Its report says `"route": "parliament"`: it drafts the ordinary governed change set
of each step and records it through the enactment of an approved SORA Parliament proposal, under
the notice and support window the network committed. The votes, the endorsements and the admission
of attestations are not rehearsed, so there is no plan size and the lane policy verdicts read
`not rehearsed`. A network whose Parliament cannot enact proposals is refused.

After the cutover the root's State commitments are keyed roots, and World-profile readers need the
keyed path.

## Qualification before each step

- All-four native replay of retained histories on the release that will activate, and the
  copied-State rehearsal above on each seat's copy, with equal roots.
- The four-peer campaign `integration_tests/tests/taira_keyed_state_campaign.rs`, against a daemon
  that differs from the release only in the deployment identity check, as for Time and Ironwood.
  Four peers, each with the 2 GiB pool, take the real repair and the certified activation. A
  stopped seat's store rehearses both steps, and the certified steps must select what the rehearsal
  selected. Both keyed State steps then go through the signing tool and the validators' own
  attestations, with one peer restarted across the cutover. The committed parameters stay what
  they were, and neither `pipeline_validity_policy_v1` nor `zk_validity_policy_v1` is written. A
  core test covers the seat whose pool cannot hold the captures: it defers the cutover block and
  commits the same proposal once the pool is raised. The stopped store then restores a keyed
  snapshot below its tip and reproduces the certified blocks above it with `--check-replay`, with
  this release and, when `TAIRA_KEYED_STATE_CAMPAIGN_SUCCESSOR_IROHAD` names it, with the release
  that follows.
- The decoder gate: every block and snapshot consumer decodes the new wire ID, the adoption kernel
  and the keyed selection before the certificate is submitted.
