# Original asset-balance relation

Committed `CheckedAssets` and the scoped frozen `world.assets` adapter share one sealed `validate_original_assets`. It borrows the caller's actual balance, definition and domain owners, the four `(key, member) -> ()` membership indexes (definition, domain, holder and nonzero holder) and the per-definition asset count without acquiring fresh readers, reconstructing rows or repairing indexes. Definition membership Current/Predecessor comes first; no account group exists because the canonical `assets` account range owns that lookup. Each image then checks balances/references/domain/holders/nonzero, domain inverse, holder inverse and nonzero inverse. MissingMember/ForeignMember membership mismatches and missing-definition/restricted-domain/missing-domain sources retain their meanings; a count that disagrees with its definition rows is ForeignMember. Partition existence ignores scope; a zero partition cannot erase another nonzero partition. No account existence, definition-body embedded ID, quantity arithmetic, issuer/scope permission or confidential-policy predicate is added.

Before inspection the balance-local work owner prepays each physical iterator
advance, complete current×undo masking and every final undo Option, all full
lookup/membership/partition tails, both Eq operands, policy/owning-domain tags
and the existing quantity-zero metadata predicate. Shared helpers charge
16 bytes per definition ID and 50 bytes per account ID for every account class.
Domain bytes and Global/Dataspace asset tags follow actual retained fields.
No native Ord/get/contains/range, normalization, parse, clone, sort or collection
growth remains in the production relation. Comparing a commitment establishes
no controller authority. Local source work is separate from physical backing
and protocol gas.

The single-row Global reference uses a 67-byte asset ID and a 126-byte domain.
Each image costs 168 for the definition source, 168 for its inverse, 943 for
references, 422 for the domain, 134 for the holder, 135 for the nonzero holder
and 69 for the count. The two images cost 4078. The smaller fixtures cost 1954
without an owning domain and 2770 for balances/universal (8+9 bytes).
The Restricted check inspects the owning-domain Option before the unconditional
source check inspects it again. A valid Restricted reference costs 4080.
A missing Restricted domain still stops at the first error.

One additional absent Global undo row costs 137 per predecessor balance visit.
This adds 685 for the five visits without an owning domain or 822 for the six
visits with a domain. A masked Global row with absent Global and Dataspace(7)
preimages costs `1 + 135 + 143 + 4 = 283`. The exact-minus-one controls and
the 4078 per-row capture reference leave row limits and ledger validity unchanged.
Dense histories may require more local work.

All eight native currentness Results are materialized before propagating the original first refusal or Changed outcome. Committed paired encoding holds its actual Result through those probes, reader release and final State generation fence. The frozen adapter retains actual targets/equal Ordinary or Replace modes from the caller's frozen StateBlock and borrows the immutable original State allocation pool. Work refusal precedes leaf allocation; encoding refusal retains the same block/pool for retry. Later native publications do not refresh original rows. Paired roots/bytes and original charges remain live until the last output borrower drops. Executing, partial, foreign, mixed-mode and released originals refuse.

This adds only the scoped balance output: the actual composed catalog is192 raw,10 checked and15 explicitly missing outputs out of217 after integration. TODO: remaining relations/cells/frontiers/authenticated history and joint originals must join sole StatePublication and durable Kura publication/recovery. Native reader/control, paired schema/serializer, restore/rebuild and complete State physical funding remain open. Scoped balance checks and component tests do not establish private/native proof, AXT, State completeness, settlement, consensus, hardware, network or release qualification.
