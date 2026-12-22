# Taira dual host profile: the original VM beside C10

Status: implemented and dormant. No root selects this state, no certified step leads to it, and
nothing in this document authorizes one.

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

`runtime::keyed_state::draft_baseline_host_profile_restoration` composes the change set: it activates
`d50c38a8…` and changes nothing else. It is a draft. `taira_next_change_set` names no such step, and
every validator refuses to schedule it. Activation would need, in this order:

1. the network owner's own authorization for a further change set, which
   `taira_keyed_state_v1.md` does not give;
2. a release that accepts that exact step, running on all four validators;
3. the certificate signed by all four committee seats, and all four support attestations.

A validator still running a release without this engine would diverge at the first baseline call after
the activation, so step 2 must be complete before step 3.
