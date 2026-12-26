# Original asset-balance relation

Committed `CheckedAssets` and the scoped frozen `world.assets` adapter share one sealed `validate_original_assets`. It retains ten
native sources. These include direct homes and registration incarnations, balances,
definitions, domains, four membership indexes (definition, domain, holder and
nonzero holder) and the per-definition asset count. Both images use the original
rows without rebuilding or repairing indexes.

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

The independent Global reference uses a 126-byte domain. Per image the
definition group costs 168 in each direction, references 943, domain inverse
422, holder inverse 134, nonzero inverse 135 and count 69. Both images cost
`2 * (336 + 943 + 422 + 134 + 135 + 69) = 4078`. The Restricted fixture checks
the domain option twice and costs 4080. The simpler fixtures cost 1954 without
an owning domain and 2770 for `balances/universal` (8+9 bytes).

One additional absent Global undo row costs 137 per predecessor balance visit.
Five and six visits add 685 and 822 respectively. A masked Global row with
absent Global and data space 7 preimages costs `1 + 135 + 143 + 4 = 283`.
Tests require admission at each boundary and refusal one unit below it.
Denser histories and additional home rows can need a larger local allowance.

All ten native currentness results are obtained before propagating the first
refusal or change. Committed encoding retains its result through the probes,
reader release and final State generation fence. Frozen capture requires the
actual StateBlock targets, matching Ordinary or Replace modes and the original
State allocation pool. Work refusal precedes leaf allocation. Encoding refusal
retains the same block and pool for retry. Later publications cannot refresh
the original rows. Output charges remain live through the last borrower.
Executing, partial, foreign, mixed-mode and released sources refuse.

The frozen adapter checks only the `world.assets` output.

TODO: remaining relations/cells/frontiers/authenticated history and joint originals must join sole StatePublication and durable Kura publication/recovery. Native reader/control, paired schema/serializer, restore/rebuild and complete State physical funding remain open. Scoped balance checks and component tests do not establish private/native proof, AXT, State completeness, settlement, consensus, hardware, network or release qualification.
