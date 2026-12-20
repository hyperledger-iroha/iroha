# Original domain-owner relation

`authority_registry/domain_ownership.rs` owns the single sealed relation used by
retained committed readers and `complete/frozen_domain_ownership.rs`. The index
stores one `(owner, DomainId) -> ()` row per membership. Both current and exact
predecessor contain the same storage-key/membership rule: every domain key has a
row under its stored `owned_by()`, and every row names a domain key stored under
that owner. MissingDomain and ForeignDomain retain their exact current/predecessor
categories; an empty owner group cannot be represented. The rule adds no
account existence, embedded Domain id, authentication or execution authority
predicate. It never repairs either native image.

Each physical current or undo row is prepaid before its iterator advances.
Empty iterators consume no work. Predecessor masking scans all original undo
candidates by equality, including every candidate after an equal key, then
visits all undo entries including absent preimages. Domain comparisons prepay
the full UTF-8 lengths of the name and data space labels for both operands.
Owner comparisons prepay `ACCOUNT_ID_LEN` (50) per operand through
`borrowed_controller_work::prepay_account_id`. Single-key, multisig and protocol
owners all cost 100 per comparison, even when their classes differ. Equality
uses the stored commitments directly, without key parsing, member traversal,
tree lookup, cloning, sorting or scratch allocation. An unknown commitment
must still match its recorded membership exactly.

Every domain scans every original membership row, funding both complete owner
and domain comparisons even when one differs. Every membership row scans every
original domain with both comparisons funded before combining results. A complete
match boolean is retained until each scan ends. Checked conversion/subtraction
refuses with WorkLimit before unadmitted work, without a validity verdict.

One domain and its membership row cost `8 + 8 * (50 + D)` over both images
without undo, where `D` is the combined byte length of the two domain labels.
The `live.universal` fixture costs 512 with `D = 13`. Rewriting both rows with
equal values costs 824. Inserting both with absent preimages costs 414. Two
otherwise empty maps each retaining one absent undo row cost 2. Allocation-free
tests check `WorkLimit` one unit below each exact cost and success at the boundary.
The committed per-row reference of 1,416 uses two maximum 63-byte labels.
Runtime funding uses actual borrowed lengths. Multiple rows and quadratic
predecessor scans can require a larger local allowance without changing gas,
codec limits or ledger validity.

Committed capture keeps both original readers through validation, checks both
original publication identities before returning success, corruption or work
refusal, and consumes the same canonical rows with the original State execution
pool. Equal-value publication counts as change. The existing State generation
fence and both identity checks precede any paired-encoding outcome.

Frozen capture accepts only the actual StateBlock with a fully frozen World, two
still-live original images belonging to that State's exact domain and owner-index
storage targets, and equal original modes. It checks both images with the shared
relation and encodes current original Domain rows through the existing paired
encoder using the original State pool. Incomplete, foreign, released and mixed
sources return None. Work/pool/row/payload refusal leaves the same original owner
available for retry; the last paired-snapshot owner refunds its retained capacity.
Later target publication cannot refresh either frozen original. Actual Replace
mode keeps the rewound cut and original modes.

The closed 217-output frozen catalog contains 192 native callbacks and five
completed checked outputs, with 20 explicit adapters still missing. Counts are
scoped encoder coverage only. This group returns no aggregate State success,
State publication, complete root, private-row disclosure or finality authority.
TODO: retain and validate every remaining group, canonical cell, membership
frontier and authenticated history in the sole StatePublication owner before any
complete predecessor coherence or release/finality claim.
