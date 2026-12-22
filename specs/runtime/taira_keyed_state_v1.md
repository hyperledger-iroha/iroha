# Certified keyed State transition on Taira

Taira adopts the keyed State commitment (`iroha.keyed-state.radix-blake3.v1`) through the two
governed change sets of `specs/live_runtime_upgrades.md` §5.1: the kernel adoption, then the profile
cutover. A third certified change set, the host profile cutover, moves the keyed selection off the
host profile Taira was founded on, which no current release executes, onto the one this release
executes. A fourth then activates the anonymous Parliament family
(`iroha.governance.parliament.anonymous.v1`), whose retained certificate is Taira's testnet ballot
authority (`specs/parliament_private_ballot_design.md`, "Taira testnet ballot profile"). The release
serving Taira takes the first two; this release takes the last two. This document covers only how
those change sets are scheduled and attested on Taira, where the governed route has no proposer. It
applies only to chain `fc56984b-2be7-431d-840e-21514d1883f0` and its existing genesis-derived
network identity. It is not permission for a reset, a runtime-proposal, executor-upgrade or
role-management grant, a chain parameter change, or a fifth change set.

The Time and Ironwood authorization excludes a second transition
(`specs/runtime/taira_time_ironwood_v1.md`), so these need the owner's own retained authorization.
The keyed State authorization covers its two ordered steps; the host profile cutover and the
Parliament activation each need the owner's authorization too, the activation because it is what
makes Taira's anonymous ballot binding under the testnet profile. Each plan names the SHA-256 of the
authorization that covers it in `authorization_digest`, whichever record the operator supplies. This release pins no digest: the record is written when the
owner gives the go for signing, and all four validators sign the digest with the rest of the plan.
Implementation is not deployment qualification, and the roll, each signing and each submission need
the owner's separate go.

## Why certificates

Taira's selection is `fa2c1273…`: the compiled Time and Ironwood composition on the repair kernel
`iroha.kernel.taira_sorafs_repair.v1`. No account holds `CanProposeRuntimeChangeSet` or
`CanManageParliament`, the lane policy refuses every runtime-upgrade instruction without a
Parliament module, and the keyed drafter accepted only the baseline kernel. The Time and Ironwood
certificate is spent and admits only its own change set.

## The change sets

`runtime::keyed_state::next_change_set` now also drafts the kernel adoption from exactly Taira's
Time and Ironwood selection. The repair kernel executes as the baseline kernel does; a second repair
stays refused under the adoption kernel, because the repair requires the baseline kernel and an
unconsumed bootstrap record. Every other selection with an unknown kernel is refused as before.

1. **Kernel adoption.** Publishes `adoption_kernel(&catalog.keyed_storage)` and sets it. Nothing
   else changes: the World commitment, services, bindings and storage stay.
2. **Profile cutover.** Installs every State-level storage owner, sets the keyed commitment profile
   and activates `CanReadStateRow`. Its predecessor is exactly the adoption's successor.
3. **Host profile cutover.** From a supported keyed selection that does not install the family
   and activates the retired Taira host profile (below): publishes this release's host profile
   unless it is published, activates it, restricts the retired profile `Disabled` and deactivates
   it. Nothing else changes: no kernel, commitment profile, services profile, storage, binding
   (`iroha.grant` included) or other definition.
4. **Parliament activation.** The release catalog's activation of the anonymous Parliament family
   from a supported keyed selection that does not install it, and whose host profiles are exactly
   the ones this release founds roots with, so only after the host profile cutover. The family is
   composed with the native bundle the
   selection binds `iroha.grant` to: its implementation touches what that bundle touches plus the
   family's four tables, emits, checks and reads parameters as the bundle does, and runs under the
   bundle's services profile; its interfaces emit the bundle's events. The release compiles this
   composition for the baseline, trigger-lifecycle, Ironwood and Ironwood-with-lifecycle bundles
   (Taira's Time and Ironwood activation selected the last), and the baseline composition is
   exactly the family as compiled against the baseline. The step installs the family's storage,
   activates its interfaces and implementation, binds its three wires and changes nothing else.

`runtime::keyed_state::taira_next_change_set` names the step from the committed selection and
refuses every other selection. A keyed selection of the retired profile drafts only the host profile
cutover, and its successor only the Parliament activation, so neither the activation before the
cutover nor a second cutover is ever drafted. A selection that installs the family is no
predecessor of these four, and nothing here authorizes a fifth. The release also implements one
further step from exactly that selection, the restoration of the original host profile beside this
release's own (`specs/runtime/taira_dual_host_profile.md`), which needs its own authorization from the
owner and is otherwise scheduled and attested as described here.

## The retired host profile

Taira was founded by the release it started on, whose ABI V1 host profile is
`HostProfileDescriptorV1 { abi_version: 1, abi_hash: 7531b45d…61a7, metering: af5a27f5…731f }`,
identity `d50c38a8d0d0a229f54a43f9f7568fd45561774cb58f40668eb703ae79611b99`. This release's VM has
another ABI hash and metering schedule, so its own ABI V1 profile (`ab5db8aa…`) is another
definition, and the one it founds new roots with. The release catalog keeps the retired descriptor
as a definition only so that a selection naming it is supported: State loads, the lineage reads
back and the certified steps take it. `runtime::ironwood::taira_repaired_chain` and the Time and
Ironwood composition reconstruct Taira's selections on it (`fa2c1273…` stays exact). Taira's
founded selection, `runtime::retired_host_profile::founded`, is this release's baseline with the
retired profile in place of its own; a root's committed activation lineage begins there or at the
baseline.

While a selection activates the retired profile, this release admits and executes no VM code. One
predicate, `smartcontracts::ivm::retired_host_profile_selected`, gates every path, with the same
refusal on every validator: raw, proved and contract-call transactions and batches with a contract
call (`tx::validate_ivm` and the prepared-execution policy every program passes), contract
deployment, code registration and artifact verification, executor upgrades, VM trigger
registration and every trigger or callback execution, nested calls and read-only views, and the
dynamic access prepass. Native instructions, the certified steps and attestations are unaffected.
There is no compatibility execution of old bytecode and no alias of the old profile to this VM. The
frozen baseline engine of `specs/runtime/taira_dual_host_profile.md` runs only while a selection
activates both host profiles, which none of these steps selects.

The cutover does not revive old artefacts. Stored code admitted under the retired profile carries
its ABI hash `7531b45d…` in its header, for which this VM has no syscall policy, so after the cutover
it still neither verifies, prepares nor executes; its owners redeploy it under the new profile.
Triggers that run such code fail as they fire.

A node that replays a certified block in which an earlier release executed VM code under the
retired profile cannot reproduce it. Replay then stops with a terminal error that names the
profile and the height, instead of retrying: restore from a snapshot at or above that block.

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
`runtime/taira_keyed_state/kernel_adoption/certificate`,
`runtime/taira_keyed_state/profile_cutover/certificate`,
`runtime/taira_keyed_state/host_profile_cutover/certificate` or
`runtime/taira_keyed_state/parliament_activation/certificate`. Normal signed-transaction admission,
resource metering and fees remain mandatory. Scheduling selects nothing. The receipts carry
authority and only this handler writes them, as for the two earlier receipts.

`iroha taira keyed-state` prepares each certificate offline and contacts no node:

1. `draft-change-set` writes the exact change set of the next step from the selection that
   `GET /v1/runtime/upgrades` returns, and prints the step, the successor, and the count and digest
   of the definitions it publishes. With `--after-kernel-adoption` it drafts the cutover that follows
   the adoption of the pinned selection, so both plans can be signed in one sitting; the cutover's
   certificate is valid only once that exact adoption is selected. Given a keyed selection of the
   retired host profile it drafts the host profile cutover (step `host_profile_cutover`), and given
   that cutover's successor the Parliament activation (step `parliament_activation`).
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

The pool is `pipeline.ivm_execution_max_bytes`, 1 GiB by default, and it is local: it is not part
of the execution policy digest. A seat whose pool cannot hold the two images defers the cutover
block; it does not reject it, so it loses its vote at that height and the network keeps one chain.
Measured on this release with 160,000 World rows, a development build and synthetic values, the
two captures peak at 335,783,719 charged bytes and take about 3.2 s each with 256-byte values,
at about 704 MB with 1 KiB values, and at 1,195,943,719 bytes with 2 KiB values, which the default
pool refuses. Taira's World averages about 1.17 KB an entry, so the default leaves little margin.
Raise `pipeline.ivm_execution_max_bytes` to 2 GiB on all four seats in the restart that installs
this release, and confirm each seat's own peak with the rehearsal below before the cutover is
scheduled. The release does not change the default.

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

After the cutover the root's State commitments are keyed roots, and World-profile readers need the
keyed path.

## The testnet ballot authority

`runtime::taira_keyed_state::taira_testnet_parliament_authority` is `Some` exactly when the chain and
network are Taira's, the Parliament activation's certificate is retained, its change set is
`Activated`, and the committed selection installs the family. Its value names the testnet ballot
profile digest, the activation plan identifier and the owner authorization digest; anonymous
attempts created under it carry the binding purpose `TairaTestnet` with that value, and their
certificates enact only while it is still the chain's authority. Every other chain, and Taira
before this step, keeps the strict rule: no binding ballot without the release's qualification.
The keyed State rehearsal below rehearses the two keyed steps only; the host profile cutover
installs no storage and captures nothing.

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
