# Original account identity relation

`authority_registry/account_identity_ownership.rs` owns the single closed relation
used by committed account capture and `complete/frozen_account_identity.rs`.
Both current and exact predecessor preserve the original six categories:
OpaqueWithoutUaid, UaidBinding, OpaqueBinding, ForeignUaid, ForeignOpaque and
DuplicateOpaque. Implicit accounts with no UAID and no opaque identifiers remain
valid. Every explicit stored UAID has its exact inverse account, each opaque
member has its exact inverse stored UAID, and both indexes have complete reverse
membership. Only after those directions pass does unequal source-member/index
cardinality prove duplicate opaque members. Identifiers remain stored protocol
values; no AccountId hash relation, controller validation, alias, PII, metadata,
permission, signature or execution predicate is added. Neither map is repaired.

The sealed RawStorageImages inputs are only original committed or frozen native
maps. Every actual current/undo/member advance is prepaid before next; empty
iterators are free. Predecessor masking scans all undo candidates, including those
after a match, then every undo row including absent/no-op preimages. Each lookup
scans its whole original logical image. The full reverse opaque slice is scanned
and paid even after a match. No native get/contains/Ord, key parse, clone, sort,
filtering predecessor iterator, allocating error conversion or scratch map occurs
in the production relation.

Each comparison prepays both complete operands before equality. UAID and opaque
identifiers cost `Hash::LENGTH` (32) per operand. The shared
`borrowed_controller_work::prepay_account_id` charges `ACCOUNT_ID_LEN` (50) per
account for every class. It reads no key, member list or controller record. A
single-key commitment with an unassigned curve byte remains comparable without
admitting a signing algorithm.

For one account with one UAID and one opaque member, each image requires ten
physical advances, three account comparisons and six identifier comparisons.
The forward scan costs 296, the UAID reverse scan 166 and the opaque reverse
scan 232. Without undo rows the two images cost 1388 for every account class.
Adding one implicit account raises this to 1794. A single account with two
opaque members costs 2632, including the tail after a reverse match.

The committed capture allowance uses 1388 per permitted row. Tests exercise
exact admission, refusal one unit below the boundary and capture with a
one-row limit. Longer vectors and quadratic scans can require a larger local
allowance. The work limit is local to capture and does not change ledger validity.

Committed capture retains all three original readers. All three native identity
Result probes are evaluated before applying any error propagation or boolean
combination; original typed failures retain source order. Native publication wins
before success, corruption or work refusal. The account encoder captures its
result, checks all originals, releases readers, then checks the existing State
generation fence before exposing encoding success or its exact refusal.

Frozen capture accepts only actual StateBlock fields, a fully Frozen World,
unreleased original accounts/UAID/opaque images belonging to their exact State
storage targets, and equal actual Ordinary/Replace modes. All target probes are
evaluated before combination. It validates both images and encodes only original
current accounts through the existing paired encoder with that State's original
ivm_execution_budget. Incomplete, foreign, released and mixed sources return None.
Local work/pool/row/payload refusal leaves the same original block available for
retry. Last snapshot owner refunds retained charges after final backing retirement.
Later target publication cannot refresh any original; Replace keeps rewound images.

The frozen adapter checks `world.accounts`. It returns no complete State root,
joint predecessor coherence, private disclosure, execution anchor, finality or
release qualification.
Existing paired schema-name/selection/serializer scratch funding remains open.
TODO: join every remaining checked output, canonical cell/frontier and authenticated
history with all original owners/modes/predecessors in the sole StatePublication
owner and durable Kura publication/recovery before any complete authority claim.
