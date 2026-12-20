# Original asset-balance relation

Committed `CheckedAssets` and the scoped frozen `world.assets` adapter share one sealed `validate_original_assets`. It retains ten
native sources. These include direct homes and registration incarnations, balances,
definitions, domains, four membership indexes (definition, domain, holder and
nonzero holder) and the per-definition asset count. Both images use the original
rows without rebuilding or repairing indexes.

Definition membership comes first. The canonical `assets` account range supplies
account lookup. Direct-home transitions and rows are checked before balance
references. Restricted definitions require an owning domain or a direct home
bound to their live incarnation. Each image also checks the domain, holder and
nonzero holder inverses, followed by exact asset counts. A count inconsistent
with its definition rows is ForeignMember. Partition existence ignores scope.
A zero partition cannot erase another nonzero partition. The relation imposes no
new account existence, definition-body embedded ID, quantity arithmetic,
issuer permission or confidential-policy predicate.

Each physical advance, predecessor mask, final undo tag and complete lookup,
membership or partition scan is prepaid. Both comparison operands are funded
before equality. Each definition ID costs 16 and each account commitment costs
50 for every class. An unassigned curve byte remains comparable without
resolving an algorithm. A Global asset ID adds one scope byte for a total of
67. A data space scope adds another eight for 75. Domain labels use their
retained lengths. Local work includes policy and owning-domain tags and the
quantity-zero check. It does not determine allocation size or gas.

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
