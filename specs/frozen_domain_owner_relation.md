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
key, then visits all undo entries including absent preimages. Full DomainId name
and dataspace UTF-8 bytes for both operands are funded before equality. Both
AccountId operands are funded before equality. Every account ID is the fixed
50-byte commitment (`ACCOUNT_ID_LEN`), so a single-key, multisig or protocol owner
costs one 50-unit prepayment and reads no key or member list. No fallible key
parse, tree lookup, allocating Ord, clone, sort or scratch allocation occurs.
An ID that commits to no known controller preserves exact membership semantics and
error categories; measuring it grants no key validity or authority.

Every domain scans every original membership row, funding both complete owner
and domain comparisons even when one differs. Every membership row scans every
original domain with both comparisons funded before combining results. A complete
match boolean is retained until each scan ends. Checked conversion/subtraction
refuses with WorkLimit before unadmitted work, without a validity verdict.

One domain/membership row with owner geometry A and domain geometry D costs
`8 + 8*(A+D)` over both images without undo. The `live.universal`
fixture costs 512 (A=50,D=13); an equal no-op pair costs 824; an inserted pair with
absent preimages costs 414; two otherwise empty maps each retaining an absent undo
row cost 2. Tests bind exact-1/exact and allocation-free results to those formulas.
The named committed descriptor is 1416=`8+8*(50+126)`, for one 50-byte owner ID
and the two existing maximum 63-byte DomainId components. Runtime funding uses
actual borrowed bytes. Multiple rows and quadratic predecessor
scans may defer for a larger admitted local allowance. This changes no controller,
ledger row, codec, gas, execution or validity limit.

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
