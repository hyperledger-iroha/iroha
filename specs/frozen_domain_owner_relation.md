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

Each physical current/undo row is prepaid before its actual iterator advance. Empty iterators consume no work. Predecessor masking scans all
original undo candidates by equality, including every candidate after an equal
key, then visits all undo entries including absent preimages. Before equality,
both operands pay for the full UTF-8 bytes of the domain name and data space
and the full 50-byte account commitment. Every account class costs the same.
Even a single-key ID with an unassigned curve retains its exact membership
semantics. Comparison uses no key parsing, controller lookup, cloning, sorting
or scratch allocation and grants no signing authority.

Every domain scans every original membership row, funding both complete owner
and domain comparisons even when one differs. Every membership row scans every
original domain with both comparisons funded before combining results. A complete
match boolean is retained until each scan ends. Checked conversion/subtraction
refuses with WorkLimit before unadmitted work, without a validity verdict.

One domain and its membership row cost `8 + 8*(A+D)` over both images without
undo, where A is 50 and D counts both domain components. For `live.universal`,
D is 13 and the pair costs 512. An equal no-op pair costs 824. An inserted pair
with absent preimages costs 414. Two otherwise empty maps each retaining an
absent undo row cost 2. Tests check allocation-free success at the exact cost
and refusal one unit below it.
The committed per-row allowance is 1,416 units, or `8+8*(50+126)`, for two
maximum 63-byte domain components. Multiple rows and predecessor scans may
need a larger local allowance. This changes no gas or ledger validity rule.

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

The frozen adapter checks `world.domains`. It returns no aggregate State success,
State publication, complete root, private-row disclosure or finality authority.
TODO: retain and validate every remaining group, canonical cell, membership
frontier and authenticated history in the sole StatePublication owner before any
complete predecessor coherence or release/finality claim.
