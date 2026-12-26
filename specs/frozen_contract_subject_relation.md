# Original frozen contract subject relation

`state/contract_subject_validation.rs` is the sole subject-ledger predicate used
by committed `CheckedContractSubjects`, exclusive startup restore and frozen
`complete/frozen_contract_subjects`. The shared original wrapper preserves source
Current/Predecessor before inverse Current/Predecessor. Subject derivation uses
the protocol account under `CONTRACT_SUBJECT` over the canonical address bytes
(`specs/account_id_commitment.md` §6.10). It preserves the lifecycle version/revision, pending-owner,
Parliament owner/delegation/origin and emergency-hold invariant; exact subject and
current/pending owner account existence; exact optional active-code/instance
membership; and both inverse directions. Inactive/Parliament bindings and absent
historical deployer/proposer accounts keep their original accepted semantics.
No artifact, permission, alias, activation, execution effect or AXT predicate is
added. Capture never reconstructs or repairs an index.

The existing Images surface is closed to native CommittedStorageView,
FrozenStorageImages and exclusive startup History. Each exact-size physical
advance is prepaid before next. Empty exhaustion is free. Predecessor masking
and lookup scan every original candidate after a match, retaining None/no-op
preimages and a found borrow until traversal finishes. Complete key equality is
paid before Eq; no native get/contains/Ord, key parse, filtered predecessor
iterator, copied row or allocating scratch occurs in bounded validation.

Account comparison prepays both 50-byte commitments, regardless of controller
type. Address comparison prepays both complete spellings. Before comparing a
stored subject with `address.subject_id()`, validation admits its commitment
and the full address. The derived protocol account has no controller.

Lifecycle validation admits the original owner tags and account IDs, optional
hashes, delegation, origin, hold and their inspected contents. It does not
inspect historical origin accounts. With no active or retained code hash, a
direct account-owned lifecycle costs 67 units. Adding a pending account owner
costs 51 more. A hold adds 112 units plus the original reason bytes. Each
optional code hash costs one unit when absent or 33 when present. The committed
allowance of 16,384 units per row is local to capture. Startup work is unbounded.
TODO: finite startup work and reconstruction allocation custody remain open.

Committed capture computes all four native currentness Results before propagation
or combination and preserves original typed refusal/source order. Currentness
precedes success, semantic rejection or work refusal. Existing grouped encoding
retains the Result through native fences, reader release and the State generation
fence before exposing either outcome.

Frozen capture accepts only the actual Frozen StateBlock bindings/reverse/accounts/
instances fields. Every original must be unreleased, belong to its exact State
storage target and share the same actual Ordinary/Replace mode. All four target
probes are computed before combination. Both images validate before original
current binding rows enter the unchanged canonical paired encoder under that
State's original ivm_execution_budget. No fresh State/World view, target refresh,
caller rows or replacement pool is acquired. Incomplete/foreign/released/mixed
sources return None; local work/pool/row/payload refusal leaves the original block
retryable. Later target publication cannot change its borrows. Existing snapshot
charges refund after final backing retirement; paired schema-name/selection/
serializer scratch funding remains open. Native committed reader/control
retention still has its existing separate resource-admission gate.

This scoped capture does not
supply a complete State root, joint predecessor coherence, private disclosure,
artifact/entrypoint permission, execution effects, AXT issuer/asset/replay/proof
authority, consensus finality, deployment or release qualification.
TODO: complete the remaining adapters, canonical cells/frontiers, authenticated history,
joint original owner/mode/predecessor/currentness custody and the sole
StatePublication plus durable Kura publication/recovery before claiming closure.
