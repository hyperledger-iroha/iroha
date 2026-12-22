# Taira dual host profile: the original VM beside C10

Status: implemented and dormant. No root selects this state. The certified step that leads to it is
implemented and has never been authorized, signed or submitted; nothing in this document authorizes
it.

## Purpose

Taira's certified host profile cutover (`taira_keyed_state_v1.md`) retired the ABI V1 host profile
the network was founded on, `d50c38a8…` (ABI `7531b45d…`, metering `af5a27f5…`). Contracts admitted
under it stay stored and are refused, and the documented path is that their owners redeploy them for
the profile this release executes, `ab5db8aa…` (ABI `bdd5188f…`). This release also carries the
original VM as a second, frozen engine, so that the network's owner has the option of selecting the
original profile again *beside* the current one, without changing any signed artifact.

## Selection rule

The profile of an artifact is resolved from the authenticated root selection and one fixed-position
comparison, before any header field is parsed (`smartcontracts::ivm::profile::resolve_artifact`):

1. The artifact advertises a profile by the 32-byte ABI hash of its fixed header, read at the
   position of that profile's own engine: bytes 16..48 for C10, 17..49 for the baseline.
2. The baseline resolves only while the selection activates both `d50c38a8…`, by exact definition
   identity, and `ab5db8aa…` (`runtime::retired_host_profile::restored`).
3. Everything else resolves to C10's ABI V1 profile, whose parser refuses a foreign header.

No byte string advertises both layouts. The two windows overlap in 31 bytes, and neither C10 hash
shifted by one byte equals the baseline hash there (`no_program_declares_both_layouts` in
`ivm_abi::profile`). No path tries a second decoder after a refusal.

## Replay

| Selection | Taira | Baseline artifact | C10 artifact |
| --- | --- | --- | --- |
| `d50c38a8…` alone | genesis to cutover | refused (`REFUSAL`) | refused (`REFUSAL`) |
| `ab5db8aa…` alone | since the cutover | refused, `unsupported IVM program ABI version 0` | executes |
| both | never | executes on the baseline engine | executes |

The first two rows are the results of the release that certified those blocks. The third state is in
no certified block. The gate is the committed selection itself, so there is no activation height to
configure and no validator-local switch: two validators with the same state answer identically, and
cache warmth does not change an answer.

## Scope of the baseline engine

- Self-describing contracts only, called by address, nested from another baseline contract, as a
  contract trigger, or as a read-only view. Raw IVM transactions, raw trigger programs and executor
  upgrades name C10 and stay C10.
- The original header rules, instruction set, gas schedule, cycle budget and fault semantics. The
  wire error enums are unchanged: a baseline reason they cannot name is carried by its text.
- A nested call between the two engines is refused with `PermissionDenied`, metered as any refused
  call and before any effect.
- `d50c38a8…` is an ordinary selected definition: a restriction on it is enforced on every
  invocation, and deactivating either definition ends the state.
- While both are selected, new baseline artifacts can be registered under the ordinary permissions.

## Activation

The state is reached by one certified step, `baseline_host_profile_restoration`, scheduled and
attested exactly as the four steps of `taira_keyed_state_v1.md` ("Certificate and boundary",
"Activation"): the same plan and certificate types, signature domain, boundary, handler, lane rule and
activation path. There is no other route and no new trust.

- **Predecessor.** A keyed selection this release supports that installs the anonymous Parliament
  family and whose host profiles are exactly the ones this release founds roots with. Taira's current
  selection, `1699284d…`, is the one its lineage reaches.
- **Change set.** Activate `d50c38a8…`. Its descriptor has been published since genesis, so nothing is
  published. No kernel, commitment or services profile, storage, binding, restriction or other
  definition changes.
- **Receipt.** `runtime/taira_keyed_state/baseline_host_profile_restoration/certificate`, once only.
- **Successor.** No certified step follows it, so no certified step undoes it either.

The step needs, in this order:

1. The network owner's own written authorization for this change set. `taira_keyed_state_v1.md` does not
   give it, and implementing the step does not either. The plan carries the record's SHA-256 in
   `authorization_digest`, which all four seats sign. As for the earlier steps the release pins no
   digest: it rejects a missing one and cannot judge what the record says, so the signers must read it.
2. This release on all four validators and on every observer that follows the chain, before the
   certificate is submitted. A release without the step rejects the schedule this one applies, and a
   release without the baseline engine refuses all VM code under the successor. An attestation does not
   show this: such a release retains the original descriptor and would attest support for the
   successor. Compare each seat's reported build and binary digest instead.
3. One certificate signed by all four committee seats in roster order, prepared offline with
   `iroha taira keyed-state`, before its expiry.
4. All four support attestations, recorded before the effective height. With fewer, or with an
   obligation that blocks it, the change set lapses, selects nothing, and a new certificate needs all
   four signatures again.
