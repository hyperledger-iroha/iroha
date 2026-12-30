# Original account alias relation

The committed and scoped frozen alias owners use one allocation-free
`account_alias_ownership::validate_original_account_aliases` over sealed original
CommittedStorageView/FrozenStorageImages native current/undo iterators. It grants
no account, name, scope, authorization, State publication or finality authority.

The exact existing pass order is Current accounts/primary labels, Current aliases,
Current reverse buckets, then the same three passes for Predecessor. A primary
label must pass the unchanged `account_label_is_pii` rule and resolve to that
same account. An alias must pass the same PII rule, target a live account, and be
in that account's reverse bucket. Every reverse bucket must be nonempty, and
each member must resolve to its bucket account. The six mismatch kinds remain
PrivateLabel, PrimaryLabel, MissingAccount, MissingAlias, EmptyBucket and
ForeignAlias. WorkLimit is a local refusal, never a validity verdict.

Account identity remains domainless. Alias equality covers the label bytes,
optional alias-domain segment and numeric data space ID. This relation adds no
name normalization or parsing, DomainId or data space catalog lookup, controller
admission, account identity hash, lease, permission, scope-directory or rekey rule.
Accounts without primary labels remain valid. Existing PII acceptance/rejection,
including its UTF-8/early-character behavior, remains unchanged.

Every nonempty physical iterator advance is admitted before next. Predecessor
masking scans every original undo candidate even after a match, then every undo
entry including None and equal/no-op preimages. Lookup and reverse membership
scan all original candidates/members after matches. Bounded validation uses no
native get/contains/Ord, clone, parsing, source reconstruction or sorting scratch.

Each equality check prepays both operands. An alias costs its label bytes, one
byte for the domain option, the domain name bytes when present and eight bytes
for the data space ID. `borrowed_controller_work::prepay_account_id` charges
50 bytes per [account ID](account_id_commitment.md#23-binary-parser) for every
class. Comparing two IDs costs 100 units regardless of the controller or its
availability. The primary-label option and empty-bucket guard each cost one unit.
Every PII check prepays the entire label even when the predicate returns early.

The two-account fixture with one `merchant` alias costs 978 units across both
images. An absent `transient` preimage adds 37 units to the predecessor alias
pass and another 37 to its reverse lookup, bringing the total to 1,052. Each
scan charges `1 + 17 + 18` for the mask and one final undo advance. Tests require
refusal one unit below the complete cost and success at the exact cost.

`ACCOUNT_ALIAS_WORK_PER_ROW` schedules one account with a 255-byte primary
label, a 255-byte domain and its reverse member. The alias occupies 519 bytes.
Per image, accounts cost 1,396 units, aliases 1,497 and reverse membership
1,142. The two images without undo cost `2 × 4,035 = 8,070`. Tests compute
the reference independently and check the exact boundary. Extra accounts,
larger member sets and quadratic predecessor scans can require more local
work. This allowance changes no name, account, row, gas or ledger validity limit.

Committed capture retains all three original readers. Their Result currentness
probes materialize before propagation, in accounts/aliases/reverse error order,
for success, WorkLimit and mismatch. Native publication refusal/change wins over
those outcomes. Paired encoding holds its Result through all native probes, reader
release and the existing State generation fence, including encoding refusal.

The frozen owner requires the actual StateBlock World AggregatePublication::Frozen,
three unreleased original images, all three belongs_to probes against the actual
State accounts/aliases/reverse targets and equal actual acquisition modes.
Ordinary and Replace use their real native histories. It borrows only the original
fields.state_ref.ivm_execution_budget, validates both images before allocating,
and encodes original current aliases through the existing canonical paired encoder
with literal world.account_aliases. Incomplete, foreign, mixed or released sources
return None. Local work/pool/row/payload refusal leaves the same block available
for retry; later equal/changed target publication cannot refresh originals. Output
charges remain owned until actual final snapshot drop.

The frozen adapter checks `world.account_aliases`. Encoder coverage alone
does not establish complete State closure or authority.

TODO: joint table capture, canonical cell/frontier capture, authenticated
history, joint original owner/mode/predecessor/currentness custody, sole
StatePublication and durable Kura publication/recovery remain required. Existing
native committed reader/control allocation admission, paired schema-name/selection/
serializer scratch and alias restore/rebuild funding are open physical gates.
Work admission is not physical allocation funding. Account scope/rekey/history,
SNS lease/permission, Musubi/AXT issuer/asset/replay/proof/consensus/deployment/release
readiness and private-row disclosure remain outside this relation.
