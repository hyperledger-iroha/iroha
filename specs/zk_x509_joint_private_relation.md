# X509 joint original-polynomial relation

This source contract describes the first-release MAIN/CA continuation in
`crates/iroha_core_privacy/src/privacy_engines/zk_x509`. The required nonce-scoped
framing needs current native controls, authentic profile fixtures and a complete
maximum proof with fresh verification. Earlier source12 evidence predates this
framing and failed time and literal address-space limits. Independent relation,
transcript and zero-knowledge qualification remain required; activation stays
unavailable. Current evidence is recorded in [the goal tracker](zk_first_release_goals.md).

The credential has no public intermediate terminal products. MAIN uses the local
SHA relation with 594 constraints and the local RFC relation with 2,179
constraints. CA uses 1,363 local constraints. The full reference evaluators remain
algebraic test oracles; they are not independent proof acceptance paths.
The omitted terminal equations are replaced by 108 quotients in the original
MAIN composition. Those quotients bind all thirteen SHA input/digest endpoints
and the RFC governed-root consumer to the original masked CA auxiliary columns.
They use multiplication identities without division by a private bus product.

The RFC fixed compiler selects exactly the producer and consumer rows of the
certificate-slot activity channel. Its existing degree-three equation binds each
output byte to the global Boolean certificate-slot column, including when that
Boolean is zero; required output-row activity prevents disabling the equation.
The MAIN key plan separately joins that output to I/O and the global column to
optional P256 sink 2. All five real Qx/Qy inputs remain original-column links;
optional selection occurs only after that binding. The corrected fixed schedule
changes the relation/profile identity. Earlier proofs and measurements are not
current-profile evidence. This local correction does not establish the complete
credential H-cover, Fiat–Shamir reduction or joint zero knowledge.

The consuming protocol stages enforce this order:

1. After successful preflight, sample the required public 32-byte nonce from the
   existing checked RNG, before any mask or base commitment. Bind original MAIN and CA base roots through the shared X5B1 pre-auxiliary
   challenge schedule, then commit both original auxiliary roots.
2. Bind both auxiliary roots before the active local and cross-relation
   composition coefficients. Construct the original MAIN composition including
   the 108 cross quotients and the original CA local composition.
3. Bind both transcript checkpoints, both composition roots and both independent
   FRI-mask roots before deriving one point admissible for every original
   polynomial, native translation and key/digest power map.
4. Bind both current/next local DEEP records and MAIN's 36 key, signature-scalar, Projection and digest values.
   Bind the canonical ordered 24 MAIN and 108 CA original auxiliary values into
   both local transcripts before sampling either local DEEP mix.
5. Include the 24 and 108 supplemental divided differences in each respective
   original FRI relation. Both joint verifiers must finish successfully before
   credential acceptance. The producer self-verifies the complete credential.

The canonical version-one envelope remains exact and rejects trailing bytes,
truncations, noncanonical Fp4 coordinates and retired terminal frames. X5M1 is
4 magic bytes, 2 version bytes, 36 Fp4 values and one 4-byte inner length: 1,162
framing bytes. X5C1 has 4 magic bytes, 2 version bytes and one 4-byte inner
length: 10 framing bytes. X5S1 has 108 public-header bytes, 132 Fp4 values
(4,224 bytes) and two 8-byte section headers: 4,348 framing bytes. The header is
`X5S1 || version:u16be || count:u16be || nonce[32] || consensus_context[32] ||
governed_ca_root[32] || channel:u32be`. The source-derived MAIN and CA inner maxima are 7,931,808
and 1,498,816 bytes, yielding 9,436,144 bytes overall with 1,040 bytes remaining
under the unchanged 9,437,184-byte cap. This is a source-derived bound; the actual maximum canonical encoding still requires native validation. The partitioned MAIN section cap is
7,934,010 bytes; CA keeps its original independent cap. No legacy decoder is
retained.

CA pads 104 active rows to 4,096 native rows (log 12), uses a log-16 LDE and
2,100 hiding coefficients. MAIN retains its six native groups, original masks,
joined roots and log-22 LDE. Both retain 136 distinct post-grinding queries,
20 grinding bits, the existing FRI caps and 137 independent adjacent Fp4
composition-mask coefficients. Mask-count arithmetic alone does not establish
joint hiding or transcript simulation.

The public preallocation forecast narrows each ordinary MAIN quotient cache
before admission. It reserves the retained original CA coefficients and metadata,
charges the late MAIN24 owner only after ordinary registration caches are dropped,
and reserves the 640 MiB CA working ceiling. Actual allocation capacities, Merkle
trees and FRI owners are checked in addition to this forecast. Auxiliary replay
holds private CA boundary products under clearing owners across errors and
unwinding; boundary storage is reserved before private copies are written.

Validation order is compilation, genuine compiled-profile field capture and
independent digest recomputation, native profile pin adoption, genuine IO and
projection proof capture, native control/mutation tests, then an isolated maximum
credential proof and fresh verification. Capture prints are observations, not
permission to update a pin without reviewing the changed protocol. The maintained
`scripts/check_zk_x509_proof_geometry.py` checks source-derived framing and bounds
in pull-request CI and `make guards`; its mutation controls exercise omitted
openings, altered widths, framing disagreement and changes to the fixed cap.
Neither source geometry nor CA component proofs establish full credential
soundness, zero knowledge, 300-second performance, 12 GiB RSS or literal 32 GiB
address-space compliance.

## Candidate interactive algebraic ledger

The following argument requires independent review for the current profile. It does not install a soundness certificate or establish the round-by-round/Fiat–Shamir lift. The activation pin remains zero.

Primary references: Haböck, *A summary on the FRI low degree test*, December 17 2024, https://eprint.iacr.org/2022/1216.pdf, Theorem 2/Remark 3 for affine FRI and Section 5.2 for the DEEP-ALI configuration method; Ben-Sasson et al., *DEEP-FRI*, https://arxiv.org/abs/1903.12243. The former theorem uses L−1/2, replaced by 3/2 for affine batching. Its reduction arities are those of every FRI fold. These references motivate the proof method; the mixed-domain and power-map argument below is a new application under review, not a theorem quoted from either source.

## Actual stages and distributions

One immutable public proof instance scopes every dynamic commitment and transcript
hash. Its effective length-prefixed profile label is
`base_profile || b"\0X5I1" || family:u8 || nonce[32]`, with verifier-fixed
`Joint=0`, `MAIN=1` and `CA=2`; a proof cannot supply a family tag. Static compiled
profile and fixed-schedule identities keep their deterministic unscoped frames.
The nonce is separate from the statement-derived public binding, so changing it
leaves that binding unchanged but changes the dynamic verification context.
All 32-byte values, including zero, are canonical. There is no absent-nonce
fallback. Honest generation consumes 32 disjoint checked-stream bytes before
any masks, preserves the RNG's existing health-failure coupling, and never
serializes or replays private entropy. Original phase owners retain and compare
the instance; CA receives it from the original MAIN pre-auxiliary token.

This framing separates distinct honest nonce/family functions in the concrete
multi-target mask search. It adds no secret entropy to a disclosed leaf, does not
prevent malicious nonce reuse or a failed RNG, and does not establish a general
quantum random-oracle privacy theorem. Earlier transcript and zero-knowledge
arguments require review against this changed source and framing.

Both base roots precede the shared bus challenges. Both original auxiliary roots precede all active local/link alphas. Both local checkpoints and both composition/FRI-mask roots precede the shared z. Both complete local DEEP records, MAIN36 key/digest values and all canonical MAIN24/CA108 values precede either local batching vector. Engine acceptance requires both original FRI verifiers to finish.

Every Fp4 alpha/mix uses four canonical big-endian u64 coefficients from a uniform 384-bit ideal-oracle response, with rejection instead of reduction; zero is allowed. Attempt identifiers distinguish each of at most sixteen draws. For z the predicate is deterministic and public at the sampling stage. Conditional on success the accepted value is uniform on the admitted set. Exhaustion rejects. This local distribution statement does not treat adaptive Fiat–Shamir calls as fresh interactive coins.

The rejected z count is at most E=1+741*(2^19+2^22)+110*(2^12+2^16)=3,504,136,193. MAIN native subgroups and all 24 translated MAIN multipliers lie in H19, preserving both H19 and generator·H22. The original point and six power2, nine power8 (five keys and four signature-scalar pairs), one power16 and twenty power32 maps have summed degree741. A nonzero scale times X^k has at most k preimages of any forbidden point. CA has two local and 108 translated linear maps. Collisions only reduce the union. SDK independent review confirmed the census before the power16 map and the four signature-scalar power8 maps were added. `deep_point_census_counts_the_actual_opening_maps` derives the changed map multiset from the actual plan, and `profile_descriptor_records_the_joint_ledger_values` checks that the profile descriptor records this E; the changed census has had no independent review. Therefore the sampling support has size at least |Fp4|−E.

## Restored degree and paired configurations

The original local affine batch contains each current and next divided difference, every composition divided difference, and every supplemental divided difference; the independent mask oracle is its affine offset. MAIN has 5,831 original columns, six composition chunks and 60 extra values (36+24), yielding 11,728 independently weighted functions. CA has 823 original columns, four composition chunks and 108 extras, yielding 1,758 independently weighted functions. The mask is one affine offset per batch. These are independent weights, not powers of one batching scalar. The affine FRI commitment term accounts for this batch without a width-dependent scalar-power factor; adding a separate 1/|F| per extra opening would double-count that batching step.

The accepted FRI coefficient caps are K_MAIN=144*2^12=589,824 and K_CA=144*2^6=9,216. A candidate divided-difference polynomial has degree at most K−1; multiplying its linear denominator and adding its claim restores a polynomial of degree at most K. This is the adversarial recovered degree, not the smaller honest masked-column degree. The actual query evaluator uses the same original f(x) value for both (f(x)−v_current)/(x−z) and (f(x)−v_next)/(x−omega*z), and for every supplemental denominator. It does not query an independently shifted f(omega*x) codeword. On the single common correlated-agreement set, all restored representatives of a given original column therefore coincide; no intersection of shifted agreement sets is assumed. Since that set has more than K points, their differences vanish identically, including repeated or coinciding supplemental points. All fields of each original trace/composition configuration are thus consistent. An original trace codeword is Fp-valued; its recovered polynomial is also over Fp because coefficientwise Frobenius difference vanishes on more than K base-field points.

For each domain, take agreement a≥7/16 and pairwise intersection bound r=K/N=9/64. For L distinct complete vector configurations, any pair agrees on at most K points (choose one differing component). L=1 is trivial. For L>=2, the normalized incidence mean is at least L*a>=7/8, where the function mu^2−mu is increasing, so replacing the mean by its lower bound in the next inequality is valid. If s_x counts configurations agreeing with the oracle vector at x, Cauchy gives sum s_x(s_x−1) >= N*(L^2*a^2−L*a), whereas pairwise intersection gives <=L(L−1)K. Hence L <= (a−r)/(a^2−r). At a=7/16, r=9/64 this is 76/13<6. Using eight per domain and 64 pairs is conservative. This is a list of complete jointly agreeing vector configurations, not independent choices per column. If using only the coarser r<=1/7, the ratio is <=528/87≈6.07, still below eight; the '<6' statement specifically uses 9/64.

Take the entire lists defined by the committed words at three points.
The base lists precede the bus challenges, the base and auxiliary lists
precede alphas, and adding composition and mask words gives the lists before z.
Each Cartesian product has at most 64 pairs. The common z imposes the
cross identity on candidate polynomials even if the local agreement
sets are disjoint.

Immediately after the paired openings and **before either mix**, fix the
predicate on each domain that its component words lack correlated agreement.
Starting at this prefix with fresh verifier coins, acceptance on a deficient
domain requires a later lucky move on that domain. Joint acceptance implies
local acceptance, so one can add the two local error bounds without assuming
independent acceptance. At later prefixes the event may already have occurred.
Only the probability of the **first** flag at the next move is bounded there.
The weighted invariant below gives that stronger, conditional statement.

## Explicit degree census

Let D=589,824 and C=9,216 be the restored degree bounds. All public fixed polynomial degrees are below their native row count, hence below D/C. All translations below are nonzero constants from native root groups.

| Contribution | Actual form | Numerator degree bound | Divisor roots |
|---|---|---:|---|
|49 MAIN local AIR registrations|fixed-aware degree at most7, only X and native-root*X|7D|native subgroup in H19|
|192 terminal links|f(X)−g(X), or f(X)−1|D|one point in H19|
|17 key blocks|f(X)−g(scale*X^k), k=1,2,8,16|16D|at most1,357 distinct points in H19|
|5 digest blocks|f(X)−sum of four public weights*g(scale_j*X^32)|32D|eight distinct points in H19|
|2 authoritative CRL digest blocks|f(X)−P7(X), public interpolation of retained-record digest words|D|eight distinct points in H19|
|2 authoritative CRL timestamp blocks|f(X)−public_timestamp|D|one point in H19|
|24 SHA union links|difference of products with at most four unpowered factors|4D|one point in H19|
|108 CA cross links|f_MAIN(X)−public*g_MAIN(gamma*X)*h_CA(eta*X)|D+C|one point in H19|
|MAIN six-chunk recomposition|sum X^(j*(D−137))*q_j(X)|D+5(D−137)|none|
|CA local AIR|fixed-aware degree at most3|3C|H12|
|CA four-chunk recomposition|sum X^(j*(C−137))*q_j(X)|C+3(C−137)|none|

No power32 evaluation occurs inside a product. Every active MAIN divisor is square-free and divides V_MAIN=X^(2^19)−1; the CA divisor is V_CA=X^(2^12)−1. Consequently conservative cleared relation degrees are B_MAIN=32D+2^19=19,398,656 and B_CA=4C+2^12=40,960. Honest cross quotient degree 532,297 is deliberately not used as an adversarial extraction bound.

For a fixed invalid pair, choose a residue N that fails modulo its active
divisor d. Since d divides V, divisibility of `N·(V/d)` by V would imply
divisibility of N by d, a contradiction. After fixing the other alphas,
two distinct canceling choices for this coefficient would force their
nonzero scalar difference times that residue to vanish modulo V. Thus
at most one choice cancels. Charge `64/|F|` per chain over all pairs.
Outside cancellation at least one cleared identity is nonzero. The
shared-z charge is at most `64·(B_MAIN+B_CA)/(|F|−E)`. Using
`|F| > 2^252`, `E < 2^64` and `64·(B_MAIN+B_CA) = 1,244,135,424 < 2^31`,
both chains together cost less than `2^-245` for cancellation and
`2^-220` for z. Their sum fits `2^-219` without independent point checks.

## RFC mixed-domain copy normalization

The shared RFC copy product uses `1 + sum(theta_i * tuple_i)` over
`(domain, key1, key2, value, source_start, generalized)`, with the remaining
coordinates zero. Domains90,98,99,102,103,104 share the same four lane products.
The fixed affine offset makes distinct nonzero typed tuples nonassociate linear
factors, so unequal tuple multisets give a nonzero product-difference polynomial.
Its degree is at most the number of physical factor rows; start-one, continuous
multiplicative recurrences and equal endpoints remain valid even at zero factors.

A factor-level regression uses source tuples `(103,0,103,103)` and
`(104,0,104,208)` versus consumer tuples `(103,0,103,206)` and
`(104,0,104,104)`, with the last two coordinates zero. Their homogeneous products
are identically equal although the typed multisets differ. The affine products
differ by `theta_value`, which is nonzero for admitted challenges. This example
does not establish a complete invalid DER/RFC trace or credential forgery. The
affine relation avoids relying on additional cross-domain semantic range claims
to rule out proportional factors. The correction leaves widths, degrees, lane
counts, challenge ordering, proof limits, and the uncompressed copy relation
unchanged. Descriptor and profile identities bind the sole corrected relation.

The profile-byte (domain96) and profile-topology (domain97) factors also share
one weighted reciprocal accumulator and one exact singular-count accumulator.
All three source/query factor helpers use the same fixed affine offset1.
For distinct typed tuples, the resulting linear factors are nonassociate. After
combining equal tuples into signed field weights, a nonempty weighted difference
has a nonzero cleared numerator. At a single zero denominator its nonzero weight
is rejected by the exact singular count; multiple poles are covered by the same
numerator root event. No nonzero-denominator assumption or prover abort is added.

The regression control uses factors `96*T` and `97*T` with signed weights96 and
-97: their old reciprocal sum is identically zero for every nonzero T. With
affine factors `1+96*T` and `1+97*T`, the cleared numerator is exactly-1; at
either pole the singular count is nonzero. This is a factor-level obstruction,
not a complete AIR or credential forgery. Tests retain source/query key mapping,
both poles, scalar/extension parity and the existing replay singular controls.

TODO: complete semantic coverage and discharge the hypotheses of the joint argument below.
The elementary factor argument does not establish either proof or authorize
consensus use; `JointSecurityReductionIncomplete` remains the enforced refusal.

## Error accounting

Base configuration selection can depend on later bus challenges, so apply the same factor 64 to the existing RFC/P256/SHA collision bounds. Keep each SHA term separate before exact dyadic addition: two memory terms<2^-172, the combined call/projection-list term<2^-200, one base-fold term<2^-165. Their sum is<2^-164; after the factor 64 it is<2^-158. The allowances are 164 bits for RFC and local buses together and 165 bits for P-256.

For the earlier component calculations the actual complete fold schedules are MAIN twelve binary folds (sum24) and CA six (sum12). At rate>=1/8, 7/sqrt(rho)*sum(arities)<7*3*24=504<512. Therefore the existing loose FRI terms remain valid: MAIN first<2^-188, second<2^-220; CA combined<2^-199. The new joint<2^-219 term fits with the first two inside MAIN's existing<2^-187 allowance. The conditional per-move argument below uses the same allowances. The seven exponents are [160,187,160,199,164,165,158]. Their exact dyadic sum is below 2^-157. A minimum-exponent-minus-log(number-of-terms) estimate would unnecessarily lose precision; the held checker performs checked integer addition instead.

This ledger is a candidate interactive algebraic argument. Installing a nonzero certificate pin still requires independent acceptance of the mixed-domain conditional argument and of the round-by-round/ROM derivation recorded at the end of this document; neither is supplied by native tests or these integer inequalities. The separate joint zero-knowledge proof must compose per-column mask closure,137-coefficient adjacent chunk masks, independent FRI-mask decoupling, adaptive transcript simulation and failure behavior.

The SHA fixed schedule binds the canonical domain header of every framed call,
its statically positioned field-length headers and protocol constants, and the
known zero prefix of the first variable-length header. Each selected prefix byte
must be an actual message byte rather than padding. Unfixed statement,
governance and private field contents remain unfixed. Offsets following a
variable-length field still require their source adapter's original-column
link. For the one-field signed-CRL commitment, thirteen Boolean length bits are
carried through every row of the call and agree with its final message count;
all eight bytes of its framed field length are therefore constrained.

The frame adds21 equations and the projection bus adds8 per registration (594 local, 802 with
reference CA boundary equations), without raising the maximum degree of six.
The four verifier-derived fixed schedules have 137 columns each, 548 combined.
Their descriptor digests and the compiled-profile pin must be regenerated from
the actual compiler after any change; diagnostic capture cannot admit a stale
pin. The fixed vectors are local verifier data and are absent from X5M1/X5S1
encoding. Their larger local storage does not add proof payload fields.

The Projection adapter and actual SHA calls5–11 now share four private products.
Each active call contributes512 zero-padded message words, one exact byte length,
and eight digest words, with distinct tuple kinds and the existing shared X5B1
SHA challenge lanes. Inactive disclosure slots contribute no events. Projection
packs its constrained output/digest bytes into u32 words; SHA uses its actual
constrained message bits and masks, excluding SHA compression padding. Exact
length prevents a trailing zero byte from disappearing in zero padding.

Each product starts at row1 with one, carries through all later rows and physical
padding, and wraps into a private row0 terminal. Public schedules have no row0
event. Four MAIN quotients divide the difference between the original Projection
polynomial and the product of four original SHA polynomials by X−1. Both native
logs15 and19 contain that point. Every original mask is retained; no terminal
value is disclosed and no private product is inverted. A zero factor remains a
possible compression-collision event, not an excuse to reject honest products.
The worst per-call event count is521 and the worst complete list has3,647
factors. The collision inventory conservatively replaces the existing 10,088-event call numerator with 13,735 = 10,088 + 3,647; the sum of the two fourth-power escape terms is at most the fourth power of their summed numerator. This is conditional fixed-list arithmetic, not a joint-security theorem. Its semantic premises must still be included in
the still-unproved joint-security reduction.

Projection has17 base,36 auxiliary and31 fixed columns,306 constraints and degree4.
SHA has89 base,82 auxiliary and137 fixed columns,594 local constraints and degree6.
The new twenty committed columns add21,760 query bytes and1,280 DEEP bytes. The
six trace groups, joined roots,80 physical budget chunks and all proof/security
limits are unchanged. The structural SHA compiler emits exactly18 new selector
atoms for each active projection call; all five shapes remain below65,536 atoms
per child. The generic fixed evaluator's local cap is548 columns and149,056
query-result fields. These verifier-derived vectors are absent from X5M1.

Governance SHA input linkage, the remaining whole-credential H-cover, concrete
transcript/Merkle reduction and joint zero knowledge remain open. The new
Projection/SHA implementation still requires native regression, authentic profile
rebinding and maximum-proof validation. Neither prefix equations nor local bus
controls change the `JointSecurityReductionIncomplete` refusal.


## Authoritative CRL digest endpoints

MAIN binds SHA calls 4 (complete exact signed CRL) and 12 (exact issuer SPKI)
to the digests selected from the retained authoritative CRL record. The prover
assembly takes these public digests from its governed record; consensus replay
takes them from the already joined authoritative state. Proof metadata and
private witness fields cannot select either expected digest.

For each call let `x_0,...,x_7` be its actual final eight native SHA digest rows,
`S(X)` the original masked SHA word polynomial, and `B(X)` the degree-at-most-seven
interpolation of the authoritative digest's eight big-endian u32 words. The two
additional MAIN contributions are `(S(X)-B(X))/product_j(X-x_j)`. The prover's
exact synthetic division rejects every nonzero remainder. The verifier evaluates
the same expression using the existing original `S(z)` DEEP value. There is no
new opening, witness publication, private inverse, auxiliary challenge, or wire
field. All 16 endpoint equalities are unconditional.

The plan coordinates and public interpolation coefficients precede its alphas in
the transcript. MAIN's key/digest alpha group has 26 members: the 17 key
and five private SHA/P256 joins, then two public digest joins and two public
CRL timestamp joins. Each
new quotient has degree at most `2^19 + 1815 - 8 = 526095`, below the existing
2155224 bound. Each divisor divides the existing log19 native vanishing
polynomial, so the common cleared-denominator degree and admissible-point
exclusion do not grow. These blocks add no supplemental opening or proof byte. Both blocks share the same original SHA segment0/base column0 for all five
disclosure shapes. Composition replays that column once and computes the two
clearing quotients sequentially; earlier RFC/I/O/P256 owners are dropped first,
keeping the existing bounded clearing allocation allowance.

This fixes a specific missing authoritative endpoint equality. It does not
establish all DER/RFC/governance semantic links, whole-credential H-cover,
concrete Fiat–Shamir/Merkle security, joint zero knowledge, or deadline readiness.
The production `JointSecurityReductionIncomplete` refusal remains. Calls 13–15
are public governance-record hash computations; their present redundancy is not
used to justify these private endpoints. Other remaining cross-adapter obligations require their own source audit;
the [coverage ledger](zk_x509_relation_coverage.md) records both reads and the open gaps.


## Exact authoritative CRL timestamps

The RFC numeric relation already proves that the presentation window is covered
by the signed private CRL and its 300-second freshness bound. State checks the
window against the retained record independently. Those inequalities do not
prove equality: signed interval `[T,T+300)`, retained interval `[T+1,T+301)`,
and window `[T+60,T+120]` satisfy both. The reference relation requires exact
`thisUpdate` and `nextUpdate` equality.

The native public context now carries the retained record's two exact timestamps
alongside its two digest commitments. Its sole constructors read the record
used by the prover or the finalized authoritative snapshot used by the verifier.
`zk_x509_rfc_crl_time_join_rows_v1` locates the final calendar phase of required
temporal slots 6 and 7 in the actual RFC schedule. Both cells are in original
`BASE_G` column 15. Existing required-activity, authenticated DER-node, decimal,
calendar, range and seven-phase continuity constraints continue to bind these
values to the private signed CRL. MAIN adds `(G(X)-thisUpdate)/(X-x_6)` and
`(G(X)-nextUpdate)/(X-x_7)`, using the existing original `G(z)` opening.

For any candidate polynomial, exact divisibility by `X-x_i` is equivalent to
the required endpoint value. The existing trace mask vanishes at these native
roots. Both roots lie in H19; the conservative restored numerator bound is D
and the honest quotient degree is at most `2^19+1815-1=526102`. The common
cleared-denominator bound, point exclusions, proof bytes and DEEP counts remain
unchanged. The two new transcript-bound alphas follow the two digest alphas;
composition replays one original RFC timestamp column and clears each quotient
sequentially. The additional work is one log19 coefficient replay and two exact
linear divisions; it does not increase the existing peak allocation allowance.

SHA calls 13–15 compute public governance-record hash frames. Those computations
do not provide a cross-link from the parsed RFC timestamps to the retained record
and are not used to justify the new equalities. This correction does not close
whole-credential H-cover or the outstanding concrete-security and performance
requirements. `JointSecurityReductionIncomplete` remains the production result.


## Projection input join and serial comparison census

Two gaps of the [coverage ledger](zk_x509_relation_coverage.md) are closed by
relation changes. Both change the relation and profile identity; earlier
proofs, pins and measurements are not evidence for the changed source.

**Projection inputs.** The RFC `Projection`-role producer bytes are one
consecutive run of producer rows in channel order: three SPKI slots, the serial
length and padded serial, then the length and padded value of each disclosed
attribute, `301 + 264 d` bytes for `d` disclosures. The Projection segment's
leading input rows mirror that run byte for byte. MAIN's key plan has a
thirteenth block that equates RFC `BASE_VALUE` on the run with the Projection
value column on rows `0` through `300 + 264 d`, through the native-root power
map `X^16` between the log-19 and log-15 domains. The verifier evaluates
`(V(X) - P(scale X^16)) / product_i (X - x_i)` with one new original opening of
the Projection value column. Before this block the only equality between the
two sides was a host check in the MAIN assembler, so the SPKI, serial and
attribute bytes that Projection frames and hashes were not tied to the parsed
documents. The raw length bytes are joined, so the Projection length prefix
inherits the RFC canonical form.

MAIN's key/digest alpha group has 22 members and X5M1 carries 32 original key,
Projection and digest values. The honest quotient degree is at most
`16 (2^15 + 1815) - 301 = 553027`; the conservative cleared numerator is 16D
and stays inside B_MAIN. The Projection value column has one extra opening
set, so its conditional trace-mask closure `(2 + 1)(136 + 4) <= 1816` holds.

**Serial comparisons.** The comparison slots are a private, group-aligned
active prefix of a fixed maximum layout. The entry census now runs over them:
on one row of each slot, the leaf comparison against entry `k` weighs
`1 + 2^20 k` and the adjacent-order comparison ending at entry `k` weighs
`-2^20 k`. The census equals the entry count on every serial-source row, which
follows every entry relation slot and precedes every comparison slot, and
twice the entry count on the last row. Every count is at most 64, so the
second equation holds exactly when the active prefix is the complete `2n - 1`
slots for `n` entries, or empty for none. Active comparison rows are copy
consumers, so their serial sources and node lookups are forced with them. No
column or residue is added: the two checks share one residue through disjoint
fixed gates, and the weight reuses the entry-count fixed column. The RFC
field of the profile descriptor records the census; the compiled profile now
also binds the RFC schedule by digest (gap 10, below).

The controls for both changes evaluate plans and residues directly. The
changed profile was captured from the actual compilers and its pin adopted as
`cbf1bd12`; the predecessor `f5d2b994` is a rejection fixture. The profile
descriptor records the serial comparison census in its RFC field and the
changed point-exclusion bound in its joint fields. Ordinary and maximum
diagnostic proofs of 9,436,016 bytes verify on one macOS host, with
independent replay and the wrong-genesis, nonce and tamper controls. Still
required: a proof forged by a prover that skips the host checks, independent
review of the changed exclusion census, and qualification under the unchanged
time and resource limits. `JointSecurityReductionIncomplete` remains the
production result.


## Minimal SHA-256 padding

Gap 7 of the [coverage ledger](zk_x509_relation_coverage.md) is closed by a
relation change, which changes the relation and the profile identity.

The SHA capacity AIR set `final_block` by activity alone and checked the
marker, the zero fill and the two length words only in the final block.
Nothing tied the number of active blocks to the message length, so a prover
could activate all-zero blocks before the length, up to the call's capacity,
and the digest rows then read a non-SHA-256 hash of the message. Where the
digest meets a signature, a governed digest or a CA hash, that needs a
compression collision. Where it is a public output it did not: Projection
pins call 6's digest to the published certificate nullifier, and with a
33-block capacity against a five- or six-block frame one certificate could
publish up to 29 nullifiers.

The capacity AIR now has one more residue,
`INPUT_WORD · LENGTH_HIGH_WORD · row_active · (1 − final_block) ·
padding_phase`. `padding_phase` counts the markers before the row's word, so
in an active block that is not final the marker must not occur before word
14. With the final-block checks this is exactly minimal padding: the marker
lies in bytes 0 to 55 of the final block or in bytes 56 to 63 of the block
before it. The residue has degree five including its two fixed selectors,
inside the capacity maximum of six. Capacity residues go from 335 to 336 and
SHA local constraints from 593 to 594 (801 to 802 with the CA boundary
equations). It reuses existing fixed columns, so the four fixed schedules and
their digests are unchanged, and it adds no column, opening, wire field or
proof byte. No point map or lookup event is added, so the ledger above is
unchanged.

The change reaches the compiled profile through the SHA call-bus descriptor,
which records the constraint count and the minimal-padding rule; a test ties
that count to the actual constant. The pin, captured from the actual
compilers, is `dd803a10`; its predecessor `cbf1bd12`, identical except for
that field, is a rejection fixture. The control builds whole non-minimal
capacity traces under the canonical fixed schedule, for capacities of 127,
2,048 and 4,096 bytes and up to 28 extra blocks, including a marker in word
14 or 15 followed by an extra all-zero block: every other residue vanishes
and the new one rejects word 14 of each block that is not final after the
marker, while the honest traces of the same messages keep every residue
zero. Ordinary and maximum diagnostic proofs of 9,436,016 bytes verify on one
loaded macOS host, with producer self-check, independent replay and the
wrong-genesis, nonce and tamper controls; proving took 492 s and 441 s, still
over the 300 s target. Still required: a forged-proof control, and the
remaining checks listed for the previous revision.
`JointSecurityReductionIncomplete` remains the production result.


## `FixedByte` address anchor

Gap 3 of the [coverage ledger](zk_x509_relation_coverage.md) is closed by a
relation change, and gap 9 is masked by it.

A `FixedByte` run compares a verifier-fixed profile pattern, such as an
algorithm identifier, the version, an extension or name OID or the
`critical` byte, with the bytes of a required node. Its first row's topology
query ties the run's start and exact length to that node, and every row's
DER byte query is keyed by document, address and value, but `BASE_ADDRESS`
was constrained only by its increment. The compared bytes could therefore
come from any consecutive occurrence of the pattern in the same document.
The RFC relation now has one more residue,
`ACTIVE · fixed[FixedByte] · (ADDRESS − START − OFFSET)`, of trace degree two,
so every row compares the node's byte at `START + OFFSET`. RFC local
constraints go from 2,145 to 2,146; no column, opening, wire field, proof
byte, point map or lookup event is added, so the ledger above is unchanged.
The anchored patterns that pin the BIT STRING unused-bits octet to zero and
the whole key usage TLV now also force the octet the DER AIR carries without
reading it, for every BIT STRING the closed grammar admits.

No compiled-profile field bound the RFC 5280 schedule by digest until gap
10 (below), so the change reached the profile through the
`rfc5280-temporal-air` text of field 9, which records the count and the anchoring rule; the segmented STARK and
RFC descriptors record them too, and a test ties all three to the actual
constant. The pin, captured from the actual compilers, is `a7d5eaa2`; its
predecessor `dd803a10`, identical except for field 9, is a rejection
fixture. The control evaluates every local residue on every row of the
complete canonical RFC trace, all zero, then moves the run that checks the
leaf's TBS signature AlgorithmIdentifier onto the identical outer
signatureAlgorithm bytes of the same certificate, keeping the run's node,
start and length and moving its DER byte-table multiplicity; the prover's
own replay rebuilds the auxiliary columns and accepts the balanced lookup,
and only the new residue is nonzero, on each of the run's twelve rows.
Ordinary and maximum diagnostic proofs of 9,436,016 bytes verify on one
loaded macOS host, with producer self-check, independent replay and the
wrong-genesis, nonce and tamper controls; proving took 340 s and 456 s, still
over the 300 s target. Still required: a forged-proof control, and the
remaining checks listed for the earlier revisions.
`JointSecurityReductionIncomplete` remains the production result.


## Signature scalars joined to the documents

Gap 4 of the [coverage ledger](zk_x509_relation_coverage.md) is closed by a
relation change.

Each P-256 binding sink takes `(Qx, Qy, r, s, digest)` in its real-input
column, and the key and digest blocks joined only the key and digest rows.
The rows 41,024 to 41,087 that feed the ECDSA writers were free, so the proof
showed that some valid signature on the bound TBS digest exists under the
bound issuer key, not that it is the document's, nor that the document's
`signatureValue` is a strict-DER `ECDSA-Sig-Value`.

The RFC relation has a new verifier-fixed family, `SignatureScalar`, of four
74-row groups, one per certificate and CRL signature, with 33 residues of
degree at most four. A group's first row authenticates the document's
`signatureValue` BIT STRING node through the DER node lookup; every other row
reads one byte at a verifier-fixed offset from the content start through the
DER byte lookup. The header bytes are forced to `30 (4 + Lr + Ls) 02 Lr .. 02
Ls ..`, the content to end exactly after `s`, and each INTEGER to be minimal
and positive with `L = 1 + z + u`, `z` the zero flag of its first byte and
`u` in [0, 31]; the byte after a zero first byte must have its top bit set.
The last 32 content bytes of each INTEGER, live exactly when `L ≥ 32 − j` by
a six-bit range check, form the big-endian scalar with zero padding. The
queries join the existing DER byte and node lookups, so the RFC collision
term keeps 39 relations. The family adds no committed column and one
verifier-fixed column, its selector; RFC local constraints go from 2,146 to
2,179.

MAIN's key plan has four new blocks, 11 to 14, between the I/O selector block
and the Projection block: RFC `BASE_VALUE` on each group's 64 output rows
equals sink `t`'s real-input column on rows 41,024 to 41,087, through the
native-root power map `X^8` from log 19 to log 16, for sinks 0 to 3. An
absent third certificate leaves its group zero, which its dummy sink holds.
Each block adds one original DEEP opening of the sink column at
`scale · z^8`, so X5M1 carries 36 values (1,162 framing bytes), the key and
digest alpha group has 26 members, and the maximum X5S1 is 9,436,144 bytes,
1,040 under the cap. Four more power-8 maps raise the summed map degree to
741 and E to 3,504,136,193; B_MAIN and B_CA and the 219-bit algebraic error
are unchanged. Each of the four sink columns now carries six opening sets, a
mask closure of `(2 + 6)(136 + 4) = 1,120 <= 1,816`.

The change reaches the compiled profile through field 9, which records the
opening count, frame, key-plan blocks, alpha count, point census, exclusion
bound, proof bound and the RFC residue count and parsing rule; a test ties
those values to the actual constants. The pin, captured from the actual
compilers, is `82e3b93f`; its predecessor `a7d5eaa2`, identical except for
field 9, is a rejection fixture. The controls build the group's rows from
synthetic signature encodings for every choice of the zero flags and find
each non-canonical encoding rejected, find the canonical ones accepted with
the padded scalars as output, and check on the actual depth-two and
depth-three traces that the joined rows equal the scalars the `p256` crate
parses from each document while a sink holding the malleated `(r, n − s)`
differs only on the rows the new block joins. The family selector adds one
4 MiB public fixed column to the prover plan, and on the largest fixture the
weighted terminal-link replay admits three device columns instead of four.
Ordinary and maximum diagnostic proofs of 9,436,144 bytes verify on one
loaded macOS host, with producer self-check, independent replay and the
wrong-genesis, nonce and tamper controls; proving took 336 s and 330 s, still
over the 300 s target, at peak RSS of 10,073,014,272 and 9,993,240,576 bytes.
Still required: a forged-proof control, and the remaining checks listed for
the earlier revisions. `JointSecurityReductionIncomplete` remains the
production result.

## Verifier-derived fixed tables bound by digest

Gap 10 of the [coverage ledger](zk_x509_relation_coverage.md) is closed by
binding every verifier-derived fixed table into the compiled profile. Seven
fields follow the P-256 digest: a descriptor (field 29) and six SHA3-384
digests (fields 30 to 35) of the DER table, the RFC 5280 public affine
schedule that MAIN evaluates, the IO table, the Projection table, every P-256
table below log 19 and the CA table. The RFC 5280, IO and Projection tables
carry statement values, so each is digested at five reference statements
fixed in source, one per disclosure count. The digests are computed once per
process before the pin comparison. The same pass requires the DER closed
forms and the shifted affine sums to equal direct interpolation at a fixed
extension point and at its next-row translate. The canonical form of every digest is the descriptor in
field 29 (`stark/main_fixed_binding.rs`). A census test matches each fixed
source the verifier evaluates to its field, and one changed cell in each
table moves the pin. Computing the digests takes about 8 s of CPU once per
process, mostly the five RFC 5280 compiles, and a transient 390 MB.

The fixed-width account commitment first entered the compiled profile
`e8688e55ba38b8d2f5f42f53eafc5db0add165fe8d3594d1100a26c2550db225`.
The ownership challenge binds the wallet encoding and the statement digest.
Of the 36 fields captured from both sets of compilers, only field 33 changed.
It commits to the Projection rows for all five disclosure counts. Restoring
that field alone reconstructs the rejected `694620f9` profile. Its first
29 fields give `82e3b93f`. The proof geometry and byte caps are unchanged.
Prior review and resource measurements remain specific to their original profiles.

## Round-by-round state function and Fiat–Shamir lift

The review target is X5S1, q136, with the fixed-width wallet commitment
in profile `bcec5f69230c0430337629e4934458536d39ac37022dec2c3eb6d1034c5a23fc`.
Field 9 now binds [sibling order](zk_x509_relation_coverage.md#sibling-order)
and the [CRL entry count](zk_x509_relation_coverage.md#absent-revocation-list-and-entry-count).
Field 14 names all 36 MAIN openings in the compact CA descriptor.
`compiled_profile_rejects_unordered_der_siblings` restores both predecessor
fields to reconstruct the rejected `e8688e55` and varies each separately.
The number and order of moves and degree budgets are unchanged. Check
`compiled_profile_rejects_the_pre_commitment_wallet_projection` and
`maximum_carrier_ownership_uses_fixed_width_wallet_commitments` when
reviewing this instantiation.
The conclusions below are conditional. The final checklist separates the
hypotheses still requiring proof or independent review. The consensus result
remains `JointSecurityReductionIncomplete`.

### Coins, adversary and state

Fix one public statement, genesis, authoritative snapshot and profile. Let
`p = 2^64 − 2^32 + 1`, `F = Fp4`, `s = |F|`. For soundness allow the prover
to choose **any** nonce and adaptive, possibly partial, oracle words. Falsity
means no pair of base vectors of degrees **at most** the respective restored
bounds satisfies every exact row, byte, public-input and endpoint equation and
every uncompressed multiset equality. Conservatively allow the extra degree
from multiplying back a DEEP denominator. The implication to credential
semantics requires the [coverage argument](zk_x509_relation_coverage.md).
This is a soundness game, without a knowledge extractor.

In the ideal game append each word once. Complete holes by zero for algebra,
retain the definedness mask and reject a query needing a missing or malformed
symbol. Complete application of the terminal test requires every terminal
value. Prover moves cannot fill a hole. Passing positions on partial words
are a subset of passing positions on these fixed completions.

The state is a sticky bit, initially zero. Only a verifier move can set it.
A permanently rejecting error needs no flag. At each legal prefix with bit
zero the events below are evaluated **before** any subsequent prover message.
A vector with no intervening prover choice is one move. Bound each branch
separately, even if the prover computes the other branch first.

| Move | Already fixed | Verifier output and Rust owner |
|---|---|---|
| 1 | Both base roots, nonce, profiles, public bindings | Eleven ordered X5B1 families, 272 encoded field coordinates. `derive_zk_x509_credential_pre_aux_binding_v1` reuses the SHA bus in Projection. |
| 2M, 2C | Both auxiliary roots, X5B1 state | Local active alphas. MAIN additionally uses 192 endpoint, 26 key/digest/public CRL, 24 SHA-union and 108 CA-link alphas. `JointAuxiliaryBindingV1` precedes active draws. MAIN's earlier component draws are discarded but still advance its chain. |
| 3 | Both checkpoints, both composition roots and both mask roots | One admissible z from `JointOracleCheckpointsV1::derive_point_v1`. Both chains absorb the sampled state. |
| 4M, 4C | Both current/next and composition records, 36 MAIN key-plan values, 24 MAIN and 108 CA translations | `JointOriginalOpeningsV1::bind_both_v1` binds the two local states and all 132 values. MAIN uses 11,728 weights, CA 1,758. MAIN also consumes 108 unused squeezes between its 24 translations and the ordinary mixes. CA derives its own 108. |
| M1–12, C1–6 | Respective layer root | One Fp4 fold scalar per root via `verify_fri_commitments_v1`. |
| MQ, CQ | Respective terminal root and valid grinding nonce | `query_indices_v1` draws one ordered vector of 136 distinct positions per domain. |

The engine's `verify_zk_x509_credential_subproofs_v1` requires both finishes.
This schedule has 26 verifier moves. The discarded MAIN history consumes
hash calls without a separate flag or additional active coefficients.
A rejection sampler's accepted scalar is
uniform over its public support. Charge events on independent ideal draws
before duplicate or other vector checks, rejecting on any exhaustion or
validation failure. Never assume independence conditional on passing a
duplicate check, a grinding predicate or eventual verification.

### Shared-prefix events

Use the entire list of configurations with agreement **at least** `a=7/16`
at each prefix. The incidence calculation above includes equality. Extending
a vector can only project into the previous list. Pair lists by Cartesian
product, charging 64 throughout. There is no shared set of MAIN and CA rows.

1. Flag if a false candidate base pair can satisfy all auxiliary equations
   despite an unequal exact bus. An uncompressed base constraint that fails rules out a candidate.
   Charge escape of SHA's compressed base constraints separately. In
   `sha_word_stark.rs`, fix the first row and group containing a nonzero
   raw residual, including inactive groups. Its Horner polynomial has at
   most 441 coefficients. All four lanes must vanish. Charging only three
   gives at most `(440/(p−1))^3` per fixed pair without a row factor.
   This is included in the SHA allowance below. For each unequal product, nonassociation gives
   a nonzero difference polynomial. For a reciprocal equality combine equal
   tuples, clear distinct denominators and use the exact singular counts at
   poles as above. If each such polynomial has degree at most d in each
   independent lane's challenge vector, four simultaneous zeros cost at
   most `(d/(p−1))^4`. Reuse across equalities requires a union bound.
   This step assumes the gates, multiplicities and tuples in these polynomials
   are already determined by the base pair, including any auxiliary selector
   forced by a base identity.
2. Flag on either chain if any nonzero residue for a candidate base/auxiliary
   pair cancels modulo its local vanisher. Fix all other coefficients and use
   the nonzero remainder in the degree census. Each chain costs at most
   `64/s`. An auxiliary pair that could satisfy every equation would already
   have triggered move 1.
3. Extend to the committed composition chunks. Flag if a nonzero cleared
   identity vanishes at z. The union costs at most
   `64(B_MAIN+B_CA)/(s−E)`, even for the same z on both sides. The point
   and alpha allowances together fit `2^-219`, including both alpha chains.
4. If the opened composition identities fail, verification rejects. Otherwise
   at least one domain lacks correlated agreement of its complete vector of
   divided differences and FRI offset at rate a. Indeed if both had it, the
   restored representatives above give a pair from move 3 accounting for
   every claimed value, including all translated openings. That contradicts
   the surviving nonzero identity. Flag on a deficient side if its random
   affine batch nevertheless agrees with a degree-<K polynomial at rate a.

For move 1, explicitly account for local buses beyond the RFC tally. Put
`N=2^19`. The following is a sufficient **degree budget**, with conservative
overlap between charges. It requires the stated number of factors or distinct
denominators per equality and no omitted equality.

| Family | Charge before four-lane amplification | Implementation |
|---|---|---|
| RFC | 39 of degree N | `rfc5280_stark.rs` including affine normalization and singular counts |
| DER | Four of degree N and one of degree 3N | `evaluate_zk_x509_der_stark_local_residues_into_v1`, stack and SET pairs, input byte and node joins with RFC, byte table plus two comparator queries. Check `main_terminal_links.rs` for external endpoints. |
| I/O | One of degree 2^18 | `io_air.rs` and ByteMemory in `stark.rs`, fixed coefficient of beta |
| Projection | Two of degree 2^15 | `projection_air.rs`, identity/sigma copy and used-slot compaction, fixed coefficient of gamma. SHA uses the shared bus. |

The sum of fourth powers divided by `(p−1)^4` is below `2^-173`, since
`p−1 > 255·2^56` and the numerator
`43N^4 + (3N)^4 + (2^18)^4 + 2(2^15)^4 < 255^4·2^51`. It fits the
existing `2^-164` allowance after 64 pairs. For the remaining charges write
`D = p−1` locally.

* `p256_aggregate_layout.rs` registers value memory, external-cell chain,
  arithmetic copy, arithmetic bits and window bits for each of four
  certificate or CRL signatures and one ownership signature. Under the
  strict active-factor cap, the escape probability across all pairs is
  at most `64·25·((2^20−1)/D)^4 < 2^-165`. Check the padding and
  cardinalities in particular for the integrated value bus.
* `sha_call_bus_stark.rs` budgets two word-memory equalities, the SHA
  call and Projection message/digest lists, and the base fold. For the
  lists use `x^4+y^4 ≤ (x+y)^4`, even with common coins. The bound is
  `64[2(1316240/D)^4+((10088+3647)/D)^4+(440/D)^3] < 2^-158`.
  Check the union of lists across segments, including their endpoints.

The resulting move-1 bound is
`2^-164 + 2^-165 + 2^-158`. A tag or count alone cannot show the AIR
forces the intended tuple. In particular review the DER document running
product separately from checked equalities and rule out adaptive auxiliary
gates, proportional factors and unmatched multiplicity cancellation.

### DER first-move lemma

Fix a candidate MAIN base trace before the joint X5B1 move, and suppose
there exists a completion satisfying every unbatched native constraint and
every terminal link. Work on the fixed row domains. In particular the argument
uses the AIR's activity restrictions even for a prover that never calls the
native witness builder. The lemma charges unequal event multisets and failure
of byte membership. It does not assert that those events express the complete
credential relation.

In `der_stark.rs`, `evaluate_zk_x509_der_stark_local_residues_into_v1`
includes 670 challenge-independent residues and 55 per lane, giving 890.
The 55 comprise seven product recurrences with initialization and carry
(21), three gated inverse tests (18), four sums with initialization and
carry (12), and four local terminal tests. Every product starts at one and
takes the step `after = before · (1 + gate · (factor − 1))`. Every sum
starts at zero. All carry through the last row, including inactive padding.
The terminal tests compare stack products, SET pair products, reciprocal
sums and singular counts. The first eight links of
`MainTerminalLinkPlanV1::new_v1` in `stark/main_terminal_links.rs`
compare four input-byte and four node products at the last native log19
point. The two definitions of the columns are
`zk_x509_der_terminal_columns_v1` and `zk_x509_rfc_der_terminal_columns_v1`.
Hence there are four product equalities and one lookup, with two tests per
lookup lane.

The seventh product, tag 2 on first identifiers marked document-first,
has a step, initialization and carry only. Its final value is determined
for every base and challenge satisfying the gate constraints. It imposes
no multiset comparison. `build_zk_x509_der_stark_trace_v1` compares it with
`derive_zk_x509_der_stark_private_document_product_v1` on the producer.
The verifier has no private shape as input. Any claim about document lengths
must follow separately from the parser, RFC joins and profile constraints.

#### Fixed gates and multiplicities

`fixed_row` assigns 65,536 parser slots, 262,144 comparator slots and
196,608 padding slots. `evaluate_zk_x509_der_stark_base_residues_into_v1`
makes activity Boolean and confines it to prefixes of the two nonpadding
intervals. In `push_one_hot_projection_residues_v1`, Boolean selectors sum
to the parser gate and their index-weighted sum is the gated packed phase.
There are fewer selectors than the characteristic. The index of the unique active selector
therefore equals the base phase and all selectors vanish off the parser.
The same argument applies to depth. Constructed, frame-is-SET,
frame-has-child and document-first are Boolean on parser rows.
`AUX_PAIR_PRODUCER_EVENT` equals finalize times the two frame flags.
Comparator cell 28 is Boolean on active comparator rows. RFC
`private_geometry_residues_v1` makes `BASE_ACTIVE` Boolean and
`active_family_gate_v1` multiplies it by the fixed family selector.
Thus every product has at most one factor per side per row, with gate
and tuple fixed before the challenge.

| Tag | Left events | Right events | Maximum factors on each side |
|---|---|---|---|
| 1 | Constructed header finalization | Constructed boundary | 65,536 and 65,536 |
| 4 | Header finalization with both frame flags | First active row of each comparator run | 65,536 and 262,144 |
| 6 | Consuming parser phase | RFC SourceByte | 65,536 and 32,768 |
| 3 | Header finalization | RFC SourceNode | 65,536 and 38,912 |

The bounds use the DER fixed schedule and RFC `FIXED_SOURCE_BYTE_ROWS_V1`
and `FIXED_SOURCE_NODE_ROWS_V1`, without relying on honest encodings.
Read the tuples as field vectors from `stack_{push,pop}_tuple_v1`,
`pair_{producer,consumer}_tuple_v1`, `input_byte_tuple_v1` and
`node_tuple_v1`. The latter two RFC factors use the same coordinates
via `zk_x509_der_stark_input_byte_factor_v1` and
`zk_x509_der_stark_node_factor_v1` in
`evaluate_rfc5280_relation_with_context_v1`. Within each comparison
the coefficient of the first challenge variable is the same nonzero tag.
Thus two associated linear factors have scalar ratio one and identical
tuples. Unique factorization makes unequal multisets give a nonzero
difference of degree at most the larger side count, including an empty
side. Evaluation at a zero factor is included in its root event. No
division or cancellation of evaluated products is needed.

The tag-5 table has one entry per consuming parser row, keyed by document,
offset and byte. Each active comparator makes two unit queries with
`(row[0], row[4]+row[9], row[10])` and
`(row[0], row[6]+row[9], row[11])`. The table weight
`BASE_BYTE_LOOKUP_MULTIPLICITY` is a committed field element. An integer
range check on that cell is unnecessary for membership. An absent key
with positive query count has count at most 524,288, strictly below p, so
it cannot have zero discrepancy modulo p. A stronger fact holds for
consuming rows. Their document and address pairs are unique, as follows.

The first parser row has document and offset zero and phase 0 by the
document-first condition. The successor equations for phases 0 through 6
allow respectively `{1,2}, {1,2}, {3,4}, {3,4}, {0,5,6}, {5,6}, {0,6}`.
These sets follow from the Boolean tag and byte bits, the one-hot remaining
length count restricted to one or two, the constructed and zero flags and
the Boolean root-completion expression. Hence phase 7 is unreachable in
the parser prefix. On continuing parser rows, phases 0, 1, 2, 3 and 5
advance the offset by one and preserve the document. Phase 4 preserves
both. Phase 6 preserves both or increments the document and resets the
offset to zero. Neither counter can wrap in 65,536 rows. Thus for each
table key there is only one weight, and zero discrepancy forces its
canonical representative to be the actual integer query count. This
induction concerns uniqueness only. It does not require a claim about
the phase at the end of the prefix.

#### Poles and degree

For each distinct field triple t subtract its query count from its table
weight, taking zero for an absent side. Drop zero discrepancies and write
the nonempty remaining support as S with weights w(t). The lane denominator
is `D(t) = b + 5a₀ + a₁doc + a₂addr + a₃byte`. Its coefficient of b
is one, so distinct keys give nonassociate linear forms.
`push_gated_zero_safe_inverse_residues_v1` forces the pair (zero, inverse)
to be (0,0) when inactive, (1,0) at an active pole, and (0,1/D) otherwise.
Consequently the two terminal tests force
`Σ_{D(t)≠0} w(t)/D(t) = 0` and `Σ_{D(t)=0} w(t) = 0` in the field.

Consider `P = Σ_{t∈S} w(t) ∏_{u∈S, u≠t} D(u)`. Modulo any D(t) the
sole surviving summand is nonzero because the quotient is an integral
domain and the other forms are nonassociate. Thus P is nonzero and its
degree is at most `65,536 + 2·262,144 − 1 = 589,823`. With no pole in
S the reciprocal equation forces P to vanish. One pole in S contradicts
the singular-count equation. With two or more poles in S every summand
vanishes. Poles outside S cancel in both tests. This covers collisions
of numerical denominator values without conditioning on their absence.

In the ideal first move `derive_zk_x509_credential_pre_aux_binding_v1`
binds both base roots before `derive_zk_x509_der_stark_challenges_v1`
draws twelve coefficients and one shift per lane via `challenge_field`.
Charge independent uniform nonzero coordinates before duplicate checks
and reject on exhaustion. Each fixed unequal comparison must vanish
in four lanes. Union over comparisons sharing these coins, with
`D = p−1`, costs at most
`[3·65,536⁴ + 262,144⁴ + 589,823⁴]/D⁴` per fixed candidate pair.
This fits the existing `[4N⁴ + (3N)⁴]/D⁴` allocation. The list factor,
the separate RFC buses, the translation from the ideal first move to
the hash transcript and the credential implication remain outside this
lemma.

#### Regression evidence

* `transcript_challenge_schedule_is_lane_major_base_bound_and_pinned`,
  `fixed_schedule_is_exact_over_parser_comparator_and_padding_boundaries`
  and `adversarial_activity_restart_inactive_payload_and_document_count_fail`
  cover the schedule and prefix checks.
* `complete_numeric_trace_closes_stack_set_document_and_byte_buses` and
  `adversarial_bus_challenge_shape_and_terminal_mutations_fail_closed`
  exercise producer checks, a forced lookup pole, a singular-count
  mutation and a standalone test claim. The private-shape mutation
  exercises the producer only. In
  `document_product_has_a_recurrence_but_no_verifier_endpoint` moving both
  document cells on the final padding row leaves all 890 local residues
  unchanged. Moving only the outgoing cell changes just the step residue
  in that lane. The incoming cell is still bound by the preceding row.
* `canonical_plan_covers_192_links_364_replays_and_exact_native_coordinates`
  and `every_join_uses_authenticated_values_and_preserves_zero_endpoints`
  exercise the aggregate endpoint plan.
  `joint_first_round_local_buses_fit_the_configuration_allowance`
  checks the coarser arithmetic.

### P-256 product lemma for move 1

Fix the base rows of one candidate pair before X5B1. Assume the fixed
polynomials used at verification restrict to the verifier's native schedules,
and consider completions satisfying the unbatched local equations and native
links. This lemma bounds escape of an unequal **field-tuple multiset**.
The separate obligations include correct interpolation of preprocessing,
the ECDSA relation, the key and digest block joins and the Fiat–Shamir lift.

`credential_pre_aux.rs::derive_zk_x509_credential_pre_aux_binding_v1`
absorbs both base commitments before drawing the value, cross-trace, scalar
and arithmetic-copy families. Each has four lanes. An active factor is the
dot product of a lane with the tuple below. The first coordinate fixes the
coefficient of that lane's first indeterminate to one.

| Comparison per signature | Tuple | Factors per side |
|---|---|---:|
| Execution vs sorted value memory | (1, id, limb, read/write, modulus, value kind, value) | 725,504 |
| Execution vs arithmetic copy | (1, address, value) | 711,744 |
| Arithmetic vs packed arithmetic bits | (1, scalar, window, bit, value) | 512 |
| Window vs packed window bits | (1, scalar, window, bit, value) | 512 |
| External sources vs binding sink | (1, endpoint, address, value) | 216,384 certificate/CRL or 216,416 ownership |

#### Sources, padding and multiplicities

* In `p256_value_bus.rs`, `P256ValueBusStarkFixedProviderV1` and
  `evaluate_p256_value_bus_stark_residues_over_field_v1` use two slots
  per log19 row. Each of 14,828 operations emits 16 triples (a,b,c).
  The first 850 segments also write 16 initial limbs each, and five
  assertions read two limbs at each of 16 positions. This gives
  `14,828·48 + 850·16 + 5·32 = 725,504` active slots among
  `(14,828+5)·64 = 949,312` logical slots and 1,048,576 physical slots.
  The sorted side emits one write and the prescribed reads per (id,limb).
  `STARK_FIXED_EQUAL_NEXT` chains their values, including across row
  boundaries. Packed bits bind each value, and padding forces value zero
  with zero tuple metadata, giving factor one. Check
  `fixed_algebraic_p256.rs::compile_value_metadata_v1` and its assertions
  for the topology counts.
* In `p256_aggregate_adapter.rs`, `value_arithmetic_copy_events_v1` maps
  the first 48 slots of operation i to addresses `48i+j`.
  `arithmetic_value_copy_events_v1` maps coefficients k below 16 in
  each 32-row operation to `48i+3k+s`, s from 0 through 2. The
  arithmetic provider passes the true logical row bound. Both sets
  enumerate all `14,828·48` addresses once. The two projections use
  opened execution values and opened arithmetic operand/result limbs.
* `arithmetic_scalar_events_v1` takes eight output bits on each of
  32 rows for operations 13 and 14. In each operation the two halves
  of the coefficient range select bits 0–7 and 8–15 of each limb.
  Reversing the resulting 256 bit indices gives 64 windows of four bits.
  `window_scalar_event_v1` takes the first four rows in each of 128
  blocks. `p256_scalar_bit_bus.rs` packs the same keys three per row
  through zero-based row 170 with one inactive slot. It forces the two
  bit columns equal and Boolean in each slot and zero off schedule.
  Its local terminal equality follows from this pointwise equality and
  the two identical product recurrences. Only the two source joins need
  probabilistic charges.
* For the external chain, `P256CrossTraceWriterSourceFixedV1::compile_v1`
  in `p256_cross_trace_bus.rs` counts writer occurrences in the same
  public binding schedule used by `P256CrossTraceSinkFixedV1`, plus
  64 selected limbs of Qx, Qy, r and s. Each writer address `16·id+limb`
  occurs at a single execution write. Exactly 14,240 addresses have
  positive weight. The writer equations project the active base value,
  fix powers of its factor L by seven successive squarings, and select
  `1, L, L², L⁶⁴, L⁶⁴·L, L¹²⁸·L` for the only allowed multiplicities
  `0,1,2,64,65,129`. The fixed small code m is the multiplicity
  for 0, 1 and 2. It is zero for 64, 65 and 129, which have separate
  fixed selectors. The small-code coefficients are `m(2−m)` and
  `m(m−1)/2`. Thus degree counts repeated occurrences, including at L=0.
* In certificate/CRL and wallet order, `p256_external_binding_air.rs`
  fixes 111,808 and 111,824 writer bindings plus 104,496 and 104,512
  dynamic external cells. The latter comprise 128 blocks of `272·3`
  window cells, 16 digest reduction outputs, 32 result-X reduction
  inputs and outputs, and 16 low-S cells for the wallet alone.
  The digest reduction also supplies 16 separately tagged digest inputs.
  The sink compares writer and external cells locally, pins constants
  and uses disjoint selected-input rows. Its even byte rows contribute
  64 writer and 16 digest-input events via
  `sink_sources_from_opened_base_v1` using `256·selected + next_selected`.
  The ordinary writer cell there is forced zero, and both selected
  bytes are zero at ordinary event rows. Optional signature 2 changes
  the selected values while retaining every event. This gives
  `111,808+104,496+80` or `111,824+104,512+80` factors on each side.

#### Endpoint implication and charge

The compact copy, scalar and cross evaluators in
`p256_aggregate_adapter.rs` force each projected cell to fixed activity
times its base expression. Inactive metadata are zero. The per-slot
step multiplies the preceding state by the factor, or by the forced
writer power. Continuation links rows. A compact terminal column equals
the last after-state and is constant across rows. The writer terminal
obeys the same rule. Thus an adaptive auxiliary assignment cannot choose
a value, activity, multiplicity or terminal independently.

`p256_private_link_columns_v1` and
`stark/main_terminal_links.rs::MainTerminalLinkPlanV1::new_v1` give
four ordinary joins per signature, each in four lanes. Both sides start
at one. Value products meet at the last log19 point, copy terminals at
one and scalar source terminals meet the packed after-states at
`ω₈^170`. The packed recurrence ends there before its padding rows.
The external chain starts its writer at one locally and via a MAIN link.
At point one each successive source starts at the preceding terminal,
in order window, digest reduction, result-X reduction and wallet-only
low-S. The final terminal equals the sink terminal, whose own product
starts at one. Hence the chain checks a single product equality per lane,
without division by a prefix. The P-256 link count is
`5·4·4 + (4·5+6)·4 = 184`, leaving eight DER links in the 192-link plan.

For any unequal comparison the formal product difference is nonzero
by unique factorization, since associated active forms must agree in
their first coefficient and hence in every coordinate. Its degree is
at most the listed count. Zeros of numerical factors are included.
On independent ideal nonzero draws before vector checks, a fixed degree-d
difference vanishes in all four lanes with probability at most
`(d/(p−1))⁴`. Reject on exhaustion or validation failure. The scalar
joins share coins, as do corresponding comparisons across signatures.
Union bounding all 25 comparisons over at most 64 candidate pairs costs

`64·[5·(725504⁴+711744⁴+2·512⁴)+4·216384⁴+216416⁴]/(p−1)⁴ < 2⁻¹⁶⁸`.

This fits the allocated 165-bit term. The overall bound stays conditional.

Relevant controls include
`sorted_adjacency_and_four_lane_permutation_resist_coordinated_values`,
`sorted_active_extent_is_distinct_from_execution_logical_extent_v1`,
`every_fixed_source_address_is_injective_complete_and_padded`,
`arithmetic_copy_products_reject_all_source_aux_padding_and_opening_mutations`,
`all_compact_cross_and_scalar_adapter_widths_reject_every_committed_mutation`,
`exact_role_schedules_counts_vertical_shapes_and_multiplicities`,
`writer_addition_chain_constrains_every_cell_and_exact_multiplicity`,
`multiplicity_two_accepts_zero_factors_and_still_constrains_selected_power`,
`every_selected_pair_binds_actual_opened_bytes_in_f_and_fp4_with_optional_selection`,
`private_link_columns_match_independent_typed_terminal_projections`
and `every_join_uses_authenticated_values_and_preserves_zero_endpoints`.
The ignored `every_native_cell_matches_without_materializing_a_width_404_matrix`
checks the fixed P-256 schedule separately when explicitly executed.

### The two weighted FRI tails

Apply [Ben-Sasson et al., Proximity Gaps for Reed–Solomon Codes, revision 2,
Theorems 7.2 and 7.4](https://eccc.weizmann.ac.il/report/2020/083/revision/2/download/#page=34)
directly to the affine batch and binary folds. This avoids extrapolating a
constant-terminal theorem. For each domain let initial length L be 2^22 or
2^16 and K be 589,824 or 9,216 respectively. Throughout,
`rho=K/L=9/64`, `m=3` and `sqrt(rho)(1+1/(2m))=a`.
For word length n and weights in [0,1] with common denominator M, use

```
agr_mu(w,P) = sum_x mu(x) [w(x)=P(x)] / n
epsilon(n,M) = ((7/2)^7 n^2 / (3 rho^(3/2)) + 7(M n + 1)/sqrt(rho)) / s .
```

By the contrapositive of Theorem 7.4, in the absence of a common weighted
agreement at least a, a uniform affine combination reaches a with probability
at most epsilon. A linear map with a kernel has equally sized fibers, so
dependent component words cause no problem. Apply this first at move 4 with
unit weights and the offset as the affine constant, before the first layer
word is chosen.

On each deficient side, write h for the affine combination and f_i for the
layer words. After arbitrary f_0, put `mu_0(x)=[f_0(x)=h(x)]`. At depth i
the invariant is that every polynomial of degree below `K/2^i` has
agreement strictly below a with f_i under mu_i. The initial case follows
from move 4. At a fold, before seeing the next word, set

```
y = x^2
nu(y) = (mu_i(x) + mu_i(-x))/2
e(y) = (f_i(x)+f_i(-x))/2
o(y) = (f_i(x)-f_i(-x))/(2x)
g(y) = e(y)+beta o(y)
```

The domain is the squared coset. The odd part is well defined because x is
nonzero and the characteristic is odd. Common nu-agreement of e,o with E,O
below the next cap would lift to the same mu_i-agreement or better with
`E(X²)+X O(X²)`, contradicting the invariant. Flag if g reaches a under nu
against any next-code polynomial. Theorem 7.2 with line degree one gives
epsilon at `n=L/2^(i+1), M=2^(i+1)`. For **every** subsequent f_(i+1),
`mu_(i+1)=nu [f_(i+1)=g]` preserves the invariant. Zero-weight paths stay
dead. The averaging counts passing original indices even when several
queries share a folded position or a paired leaf.

At each depth `Mn=L`. The sum in the numerator fits `2^20 L²`. One can also
use a strict agreement threshold without relying on a convention for ties.
Every weighted agreement is a multiple of `1/L`. At `t=a−1/(2L)`, both
`> t` and `≥ t` are equivalent to `≥ a`, also for correlated agreement.
Use analytical parameter 4 in the two theorems, since
`(3/8)(1+1/8) < a−1/L < t` on both domains. Replacing `7/2` by `9/2` and
`7` by `9` still fits the same budget. This leaves the protocol and the
profile's parameter 3 unchanged. Thus each flag costs
less than `2^-188` for MAIN and `2^-200` for CA. After 12 or 6 folds
the submitted 1,024 values must rebuild the terminal root and have degree
at most 143. Use that polynomial itself in the invariant. The surviving
original positions number at most `b = aL−1`. Flag on a deficient side if
all 136 draws hit them. Conditional on the pre-query prefix this costs at
most `(b)_136/(L)_136 ≤ a^136 < 2^-160`. A complete zero-bit transcript
therefore rejects. In particular the last query is **not** a fresh 160-bit
test after observing 135 hits.

Every flag refers only to its own chain and its already bound shared
ancestors. Define the local flags even when the other chain is deficient.
The maximum per-move cost is below `2^-157` using the seven allowances
above. This is an every-prefix bound, not a total-error charge obtained
by treating all folds as one move.

### Classical Fiat–Shamir reduction and its scope

The [round-by-round analysis of Block et al.](https://opencryptology.org/2023/1071.pdf)
motivates charging one lucky verifier move per attempt. Applying a compiler
corollary verbatim would skip the split chains and many SHA3 calls per move.
The following proof uses an explicit prefix argument instead. It counts
distinct oracle entries, with no claim about simulator CPU time. Paths are
relative to `crates/iroha_core_privacy/src/privacy_engines/`, with credential
modules under `zk_x509/`. Implementation equivalence of every optimized
hash path and the interactive hypotheses are required throughout.

#### Experiment and claim

Fix one false statement, genesis, authoritative records and compiled profile.
Adversary advice must be independent of the table. Charge any preprocessing
queries against A. The public fixed inputs, including public 32-byte commitments and fixed metadata,
are independent of the random table for **dynamic scoped frames**. Give the
classical adversary arbitrary choices of the public 32-byte proof nonce, including
zero, both grinding nonces and every prover record, A adaptive requests and one
final proof. Each distinct dynamic request has one independent uniform 384-bit
answer. The table includes the verifier and private lookahead below. A repeated
input always returns its original answer. This models the digest interface.
It proves no concrete property of SHA3, quantum-query bound, extraction,
multi-proof theorem, adaptive-statement theorem or hiding result.

Set ε = 2^-157. For each determining prefix p fix **one** local event F(p)
before the first oracle response for that move. It must apply simultaneously
to every completion and interleaving of the other fork. With no earlier flag
on the ancestors of p, its probability under independent ideal draws must be
at most ε, also for partial words, deferred checks and unchecked grinding
nonces. An impossible prefix can have an empty event. Every accepting false
pair must incur some event. These are exactly the interactive hypotheses
used here. A different event for each later choice would not suffice. For deterministic T covering all distinct table entries and d bounding
possible predecessor slots per input, the claim is

```
Pr[accept false] ≤ min(A + 26, T) ε + [T(T−1) + d T(T+1)] / (2 · 2^384).
```

#### Recovering a state, including equal labels

`privacy_outer_hash.rs` writes fixed magic and catalog,
four counted labels, then level, index and counter, field count and each counted
field. Lengths are u16 for labels and u64 for fields, count is u32, and coordinates
are u64, all big endian. Parse to exact exhaustion. At `transparent_stark.rs`
the profile is fixed. Its suffix is precisely `\0X5I1`, family 0/1/2 (joint,
MAIN, CA) and 32 nonce bytes. Do not search for the marker inside arbitrary
labels or treat the family byte as the local point ordinal. The latter is 0/1
for MAIN/CA. A prefix clone has consumed through level only. Scalar and cached
hashes append two coordinates followed by the same counted fields. The final
field stream writes the same total field count, preceding fields and final
length before the chunks. Checked remaining length enforces exact concatenation.
These are byte equalities under the incremental hash contract.

Write H(role, label, level, index, counter, fields), with context implicit.
By `transparent_stark.rs`, the only state-producing calls are

```
I = H(init,initialize,0,0,0,[suite,P,U])                   c' = 0
S' = H(absorb,l,0,0,c,[S,X])
    X = H(transcript-message,l,0,0,c,fields)              c' = 0
 or X = H(challenge-kind,l,0,j,c,[S])                    c' = c+1
```

The two challenge kinds are distinct roles for Fp* and Fp4. **X is always a full digest**. The
challenge value alone is never the predecessor. For the challenge edge the
selected j is the first accepted attempt in 0 through 15 for this state, label,
counter and predicate. Rejected hashes never advance the state.

When inserting the i-th distinct input, mark Bad if its output repeats any
earlier output, or equals a possible dependency slot in any of the first i
inputs, including itself. Conservatively use every contiguous 48-byte window
of any input of possible frame length, even unaligned, overlapping or malformed.
Any longer input cannot be a valid dynamic frame but its answer still counts.
The length bound `2^19 + (2^32−1)(8+2^64−1) < 2^97` suffices. The actual
dependency inventory below uses no truncated or split 48-byte edges. Before
sampling the fresh answer, at most `i−1 + id` forbidden values are determined.
Sum, without conditioning on future success, to obtain the second term.

Before Bad a referenced digest with no preimage already in the table can
never acquire one in a successful continuation that stays before Bad. Otherwise
its insertion hits the earlier slot. A present digest determines one input,
whose predecessor slots, if openable, have strictly smaller insertion ranks.
Thus invert S' by lookup, recursively checking S and the source of X. The
source role distinguishes the alternatives even if label, c and S coincide.
Check both copies of the label, context and c, the old S inside a challenge
input, and the inherited counter. A role mismatch or missing required source
cannot later be repaired. Induction from I recovers the history and next
counter uniquely. This argument does not require a globally unique phase label.
For example `main_terminal_links.rs` and `main_sha_union.rs` use the
same phase for a descriptor, records and then challenges. Uphold first
acceptance by the lookahead rule below, never by assuming that rejected
attempts appear in the predecessor chain.

#### Move recognition and coordinate inventory

Invert the determining ancestors and replay the fixed verifier grammar up to
the requested move. A branch is judged solely from that prefix. Do not require
a future response or the as-yet unbound part of the other branch. Fixed
metadata can be checked from the fixed inputs and nonce. In particular the
X5A1 CA registration ends in a *full* fixed schedule digest
(`accumulator_stark.rs`). MAIN absorbs the verifier profile and
layout at `stark.rs`. The 32-byte MAIN profile and consensus
context in `credential_pre_aux.rs` are fixed parameters. Their
substitution security is outside this argument.

* **1.** `credential_pre_aux.rs` starts the joint transcript
  with profile and public digests, then a single 110-byte X5B1 field. Check
  magic, version, count one and the two kind/index records. Full roots occupy
  zero-based offsets 11 and 62. The first draw is the base-field SHA call-bus
  label followed by two big-endian u16 zeros (`sha_call_bus_stark.rs`).
  The eleven lengths are 28, 48, 28, 20, 52, 16, 4, 28, 16, 20 and 12.
  The Projection hash bus aliases the first family. It adds no draw. The
  same final joint state plus all 272 coordinates enters each local binding.
  The second derivation in `accumulator_joint_verifier.rs` repeats inputs.
* **Discarded MAIN history.** After local base, X5B1 binding and local auxiliary
  root, `stark/main_joint.rs` takes the first MAIN alpha pass including
  terminal, key and SHA-union plans. Process this as a deterministic block with
  **no flag**. It can precede selection of the CA auxiliary root. Its first
  label `zk-x509-constraint-alpha-v1` and counter zero recur for the active
  pass, whose predecessor necessarily includes the additional joint absorb.
  Interchanging those states would contradict the inversion lemma.
* **2M and 2C.** `credential_joint.rs` hashes X5B1 state and both auxiliary
  roots in MAIN/CA order. Each local absorb includes this digest and both
  roots. Match against the physical roots on both sides at
  `stark/main_joint.rs` and `accumulator_joint_verifier.rs`.
  MAIN begins the active pass with `derive_constraint_alphas_v1` and adds
  terminal, key, SHA-union and cross-link coefficients. CA first absorbs
  `CaMainPrivateLinkPlanV1::absorb_registration_v1` and begins with
  `CA_CONSTRAINT_ALPHA_LABEL_V1`. The public linkage records are fixed by
  layout, authoritative inputs, SHA schedule and already drawn SHA coefficients.
  No prover message is selectable during either vector.
* **3.** Both chains absorb composition and FRI-mask roots. The fresh joint
  Init takes the auxiliary digest and X5B1 state. The next message takes the
  two checkpoints, two composition roots and two mask roots in that order.
  Check the roots against each inverted checkpoint. The first and only draw
  uses `POINT_DOMAIN` with the exact deterministic conjunction in
  `stark/main_joint.rs`. The extra CA open-time check can reject.
  It does not resample. `credential_joint.rs` then binds each matching
  local checkpoint to the family ordinal, full sampled joint state and z.
* **4M and 4C.** Each branch absorbs the exact DEEP record, groupwise current
  base, next base, current aux and next aux followed by composition values
  (`aggregate_stark.rs`). MAIN also absorbs 36 key openings. The joint
  digest at `credential_joint.rs` receives both states and 4,224 bytes
  of canonical Fp4 values, 24 MAIN then 108 CA. Each local message includes
  its literal `main` or `ca` tag and this digest. The first MAIN label is
  `zk-x509-key-join-deep-mixes-v1`. Draw all 36, then 24 MAIN and 108 unused
  CA squeezes, then ordinary composition and trace mixes. CA starts with
  `CA_DEEP_BASE_CURRENT_MIX_LABEL_V1`, finishes its own trace and composition
  mixes and draws its own 108 translations. See `stark/main_joint.rs`,
  `stark/main_ca_links.rs`, `accumulator_joint_verifier.rs` and
  `accumulator_stark.rs`. Supplemental coordinates are determined by
  the already bound openings and public plans. Neither branch's later coins
  or openings determine the other's flag.
* **M1–12 and C1–6.** `aggregate_stark.rs` absorbs lane zero,
  round and full root before each single local `fri_beta_label` draw. The
  round in the message and predecessor chain identify repeated labels.
  The terminal round absorbs a root and has no beta. The verifier checks
  terminal values early. In the prefix game postpone that check until
  terminal commitment. This only permits additional prefixes.
* **MQ and CQ.** After the terminal root, absorb the proposed u64 nonce
  (`stark.rs`, `accumulator_stark.rs`). Start on the **seed input**
  `H(query_seed,post-grinding-query-seed,0,log2(L),0,[S])` at
  `aggregate_stark.rs`. Ignore grinding eligibility for this upper bound.
  The nonce is still absorbed. The only outgoing seed edges are the local
  Fisher–Yates offset requests. There are two vectors, each a single move.

The shared-to-local edges above carry full digests. No internal field of a
challenge vector or scalar z is required to identify an earlier state. Thus
one input corresponds to at most one *determining* prefix, even if many
potential final proof pairs share it.

#### Partial-word commitment lemma

For each expected use, descend the **existing** table at the instant the
root first enters a binding frame. Mark a subtree absent if its digest has
no prior input, or its input has the wrong type, family, coordinates, widths,
field count or canonical encoding. At an internal node of height h and index i,
require phase `binary-merkle-node`, that tree's role, coordinates (h,i,0)
and the two ordered child digests. Visit the children at height h−1 and
indices 2i and 2i+1 (`transparent_stark.rs`). At a leaf check the
expected use again. Never cache successful interpretation by digest alone.
An internal FRI hash does not have a round coordinate. A shared internal
hash can have different defined leaves under different expected rounds.

At `aggregate_stark.rs` the leaf grammars are

| Expected use | Coordinates (level,index,counter) | Counted fields in order |
|---|---|---|
| MAIN base or auxiliary | (0,i,65535) | u16 65535, u16 total width, current words concatenated in all six layout groups |
| CA base or auxiliary | (0,i,0) | u16 0, u16 group width, current words of the single group |
| Composition | (0,i,0) | u16 lane 0, u16 chunk count, canonical Fp4 vector |
| FRI mask | (0,i,0) | u16 lane 0, canonical Fp4 |
| FRI at round r, length n | (r,k,0) | u16 lane 0, u16 r, one 64-byte field with Fp4 at k then k+n/2 |

Use the exact phase and role selected by the corresponding verifier arm.
MAIN is `JoinedCurrent` (`stark.rs`) and CA is `GroupedCurrent`
(`accumulator_stark.rs`). Neither includes next rows in the trace
query even though next DEEP evaluations are separately bound. For paired
FRI use k equal to the index modulo n/2 and carry k to the next round.

`verify_all_merkle_openings_v1` requires each query index to equal its
rederived position in the ordered vector. `insert_opened_leaf_v1` identifies
repeated equal digests and rejects conflicts. In
`verify_canonical_multiproof_v1` a leaf and its sibling (index XOR one, or
next frontier element) determine the ordered parent at index shifted right
one, with no duplicate parent. Exact frontier consumption and root equality
then give a complete chain of *computed* inputs for every opened leaf.
Invert that chain from the binding frame. Its first hash must already be
present at root reference, its children used along the opened path present
earlier still, by descending insertion ranks. Thus accepted openings were
defined with precisely these values at commitment, regardless of later
frontier choices. Unopened frontier subtrees need no preimage. Missing
positions may be completed by zero for analysis while retaining the
definedness test. The same induction with no frontier applies to
`fri_tree_v1` on the 1,024 terminal entries paired at distance 512.
`verify_fri_commitments_v1` also requires degree at most 143. That tree
is fully determined before a usable query seed, even though a verifier
can physically construct it before deriving earlier betas. Commitment
cuts and saved prover rows are absent from this argument.

The same proof and ordered indices enter `verify_deep_query_bindings_v1`.
Each authenticated current row supplies the ordinary and supplemental
terms, with the authenticated FRI mask added once. In `verify_fri_query_v1`
the selected half of the pair must equal this value or the previous fold.
Both elements feed the fold. At the end the selected terminal element must
match. Zero completion changes no authenticated symbol on a passing path,
which proves the partial-word implication used in the weighted game.

#### Lazy expansion and charging

Process fresh requests in insertion order, including the verifier's. At
the first valid request for **any** attempt j of the first scalar of a
block, register the determining prefix **before** revealing or sampling
that answer. The start key omits j. Precompute the canonical sequence
privately, using the same table for every call. Resolve the triggering
request too, even if its j is past the first accepted attempt. Store every
answer actually sampled, rejected and unused alike. Return only requested
answers. On an exhausted or otherwise rejected branch never reinterpret a
later attempt as its continuation. Apply the same rule to the discarded
MAIN block, with zero charge for the interactive flag. Public plan absorbs
inside blocks are ordinary oracle requests. They are not additional starts.
At a valid seed request register immediately before sampling the seed
and privately derive the entire vector. Identical starts reuse the result.

Prefix recognition can be implemented conceptually by lookup and inspection,
without oracle search. For a proposed first scalar distinguish its move from
the inverted history, including every required join. Reject wrong-grammar
histories, without discarding any oracle answers. A missing required state
or message preimage can only be supplied later by Bad. A missing *tree*
preimage instead gives a permanently absent subtree. Earlier challenge edges
need more care, since lower rejected attempts are not hashed into the chain.
Induct on the rank of each earlier block's first attempted request. Its own
determining ancestors preceded that request, or successful completion would
hit Bad. Hence it was already expanded, including all attempts through its
canonical acceptance or exhaustion. Compare to that stored result. This is
why a later attempted j requested first and the discarded pass both need
explicit treatment. Acquiring new answers to attempts beyond the canonical
one cannot alter the transition.

For freshness, consider the table immediately before a new start, including
the simulator's private entries. No input for the first scalar's attempts was
already sampled, since it would have had the same determining prefix and
initiated expansion. A first request formerly missing a required ancestor
cannot change to valid before Bad. The accepted digest is fresh up to Bad.
Its absorb input therefore could not already have been requested, since
that would have named this digest. The resulting state is fresh for the
same reason. A descriptor's message hash can be an old deterministic value.
Its *state transition* nevertheless names the new state. Iterate across
all absorbs and draws. This deals with repetitions across plans and
interleaved work on the other branch. For query expansion all offsets name
the full fresh seed. A prequery, even of the last offset, would make the
seed insertion Bad. Within that vector the query number and monotonically
advancing attempt counter distinguish the inputs.

Couple each expansion to independent draws up to the first Bad, finishing
the ideal tape independently if the coupling stops. The Fp sampler takes
the first canonical nonzero leading word. Fp4 takes four canonical leading
words and applies the prescribed predicate. Within the public support,
each accepted value has the same probability at any fixed first acceptance
index. Exhaustion rejects. For offsets `transparent_stark.rs` takes
a u64 less than `floor(2^64/b)b` and reduces modulo b, with b=L−j and up
to 256 attempts for position j. The sparse map stores the unused suffix
of a permutation. Replacing the drawn position's entry by that of j and
advancing j removes exactly the selected value. Hence the ordered vector
is uniform without replacement on successful ideal sampling. Charge flags
on ideal vectors **before** duplicate tests or grinding checks. No draw is
conditioned on future absence of Bad or on eventual acceptance.

Every accepting false proof before Bad supplies a flagged move with zero
flags on its ancestors, by the interactive hypothesis. The corresponding
prefix and local event were determined at its start. A speculative start
can count even if its branch is never used. Given the entire past, the
probability of its flag before Bad with a clean ancestry is at most ε by
the coupling. This requires no independence of flags between forks.
An adversary request initiates at most one new block. Hidden expansion
stops before a new prover choice, and discarded and active alpha passes
are distinct. Final verification can add at most 26 charged starts, since
the repeated X5B1 derivation reuses entries. Index the union bound by the
potential start number, setting nonexistent indicators to zero. There
are at most T starts, proving the displayed claim.

#### Counting implementation calls

One can bound the ordinary message count without parsing a prover-supplied
loop length. In one MAIN pass the terminal descriptor plus 192 records cost
193 absorbs, the four key plans cost 4+17+5+2+2=30
(`stark/main_key_joins.rs` and the three `absorb_plan_v1` owners), and
the SHA union costs 1+6+16+16+64+4+16=123
(`stark/main_sha_union.rs`). Count both passes. Add MAIN global
coordinates 108+24+108 (`stark/main_ca_links.rs`) and two registrations
of 1+108+24+108 (`accumulator_private_links.rs`). This is 1,414
ordinary absorbs. Each costs two hashes. Outside these plans the MAIN and
CA setup, local roots and auxiliary bind need 10 and 9 absorbs respectively
through the masks. Add two for the shared roots and checkpoints, two point
messages, two DEEP records, one key-opening record, two local opening binds,
20 FRI roots including terminals and two nonces. Together these are 50
more absorbs. `aggregate_stark.rs` serializes each layout as a single
message. The fixed registration loops likewise build single fields.
The remaining scoped setup calls are two MAIN parameter digests, CA public,
two X5B1 parameter digests, four initial states, the two joint auxiliary
and opening digests, two seeds and at most two verifier grinding checks.
Replays with identical bytes do not increase the distinct-input budget.
Unscoped fixed metadata belongs to the fixed statement game.

Keep the wider allowance `2^20` for these ordinary dynamic frames. Add
`17[2(49·65535+350)+2·272+1363+11728+108+1758+1+18]` for draws and
accepted absorbs, `2·136·256` for offsets and `28·2^23` for trees. The
tree allowance covers eight private trees, 18 fold inputs and two terminals.
For a nonterminal tree with N ≤ 2^22 leaves count up to 136 leaf hashes
**before** merging repeated indices, plus N−1 internal hashes after merging.
A repeated coordinate with conflicting leaves can consume multiple hashes
before rejection. Each terminal uses 512 leaf and 511 parent hashes. Cut off failing replays at the first
structural deviation incompatible with acceptance. The sum is
345,456,282, below `2^29`. Each individual hidden expansion fits this same allowance.
The initiating off-canonical request itself counts in A even when outside
the simulated successful draws. Hence `T ≤ 2^30(A+1)` suffices in this
experiment. At ε=2^-157 and `1 ≤ A ≤ 2^64` the resulting probability
**per A** is below 2^-128. The absolute first term near the top of the
budget can be about 2^-93. No grinding gain is needed.

For a **total** budget of `1 ≤ T ≤ 2^64`, the second term therefore fits
`3(T²+1)/2^256`. Dividing the whole expression by T gives less than
`2^-128`, the kind of work comparison in
`checked_transparent_stark_work_security_v1(128,157,256,64)`. At the top
budget the first absolute term can be `2^-93`. A bound on A alone cannot be
substituted for T.

For `1 ≤ A ≤ 2^64` and `d ≤ 2^97`,
`T ≤ 2^31 A`, so `Pr[Bad]/A < 2^-161` and the first term divided by A
is at most `27·2^-157`. The bound after division is increasing in A
for the substituted Bad term. Check it at the upper endpoint and the
first term at A=1. These work comparisons do not establish absolute 128-bit error for
2^64 requests, security against quantum queries, or security for an
adaptively chosen public statement.

#### Implementation controls

Existing falsification controls include `scoped_x509_frames_match_independent_bytes_and_all_stream_owners`,
`cached_fp4_sequence_matches_scalar_values_state_and_continuation`,
`sha3_scalar_sampler_rejects_zero_and_noncanonical_without_state_change`,
`sha3_fp4_sampler_rejects_whole_tuple_and_absorbs_all_accepted_bytes`,
`sha3_query_sampler_uses_full_u64_rejection_space_and_checked_counter`,
`every_byte_of_all_272_encoded_challenges_is_locally_bound`,
`shared_point_binds_every_oracle_and_both_complete_local_transcript_states`,
`both_complete_deep_states_and_each_original_opening_precede_each_local_mix`,
`paired_fri_leaf_authenticates_both_values_and_context` and
`opened_leaf_parallel_verifier_matches_original_on_valid_and_malformed_proofs`.

Run the shared hash, transcript and aggregate controls separately from
`zk_x509`. Together they exercise finite instances of the framing and
verification assumptions. In particular, a trace equality on an honest
sample cannot establish a property for every adaptive oracle query.

### Hiding the correlated view

**Public leakage.** Compare witnesses for the same
`IrohaZkX509StarkP256StatementV1` and authoritative snapshot. The statement
reveals chain and transaction context, trust and policy identifiers and
revisions, CRL revision, membership root and epoch, usages, disclosure
indices and digests, presentation window, wallet and challenge. The
certificate nullifier in `relation.rs` hashes the suite, trust-anchor and
policy IDs, issuer SPKI and leaf serial. It persists across sessions and
CRL changes. The leaf key digest also binds trust and policy **record
digests**. Equal outputs allow linkage, and an observer with candidate
issuer keys and serials can test them offline. Attribute digests bind the
index, value and opening salt within the identifier scope. Salt reuse or
low entropy requires a separate leakage analysis. The ownership signature
binds the statement digest, Norito account bytes, wallet challenge and
transaction intent. The counted 50-byte account commitment in
`iroha_data_model/src/account.rs` enters both the statement and the
ownership message. Its fixed width hides no equality of wallet identifiers.
A fresh proof nonce changes the proof hash context
while leaving those public identifiers intact. No unlinkability claim is
made for distinguishable public statements. Check
`public_linkability_scopes_survive_fresh_session_and_crl_changes`,
`relation_binds_every_governed_revision_and_public_projection` and
`relation_rejects_certificate_crl_path_and_ownership_mutations`.

Consider one honest proof, the same fixed public input, ideal independent
mask coefficients and verifier coins chosen independently of the masks.
First reason about the algebraic replies, without commitment digests, time
or failures. Assume the honest identities and degree bounds hold for the
entire coin space considered. Conditioning on a secret-dependent success
event would require a separate argument.

1. For each original column close the two query sets and z under the
   evaluations needed for the two **recomposed** quotients. Account for
   current/next and every power or linear map used at that position. Base
   query points cost one scalar and each extension point at most four.
   The busiest MAIN key column costs `(2+6)(136+4)=1120 ≤ 1816`.
   Each of the 24 MAIN auxiliary translations has a different column.
   On CA, columns 116–119 have 13 MAIN translations in addition to the two
   local maps. Charge `2(136+4)+13(136+4)=2100`, exactly the allowance,
   even when the two query sets do not meet. Counting only explicit
   DEEP translations would miss the MAIN query contributions.
2. For each column order distinct Frobenius orbits, keeping coincident
   points once. The native vanisher is invertible at each such point.
   For query maps this uses the generator's nontrivial odd-order component
   after powers of two and scales in the two-power subgroup. For z it uses
   the joint admissibility predicate. By CRT modulo the distinct minimal
   polynomials, evaluation of the randomizer is onto the product of orbit
   fields whenever their summed degrees fit. Translation by the native
   interpolant preserves uniformity. Thus sample one value per orbit in
   its own field and reuse conjugates. Fresh auxiliary masks permit the
   same argument conditional on the native witness and shared buses.
3. At each domain's at most 137 distinct points, compute the unsplit
   quotient from that joint view, public tables and alphas. With stride
   `K−137`, adjacent changes `X^stride T_j − T_(j−1)` telescope. The
   boundary map at a point has rank chunks minus one by its unit
   subdiagonal, exactly the kernel of weighted recomposition. Independent
   137-coefficient Fp4 polynomials interpolate all these shifts. Sample
   chunk replies uniformly subject to the recomposition, sharing repeated
   positions. This argument has **no spare boundary coefficient**.
4. Honest divided differences have degree at most K−2. Adding the independent
   `K−1`-coefficient Fp4 offset makes the full batch polynomial uniform in
   that space. Sample it once per side. At queried positions derive the
   offset by subtraction from the same mixture, then fold that same batch
   to obtain every paired opening and all 1,024 terminal values. Independent
   sampling of terminal or partner values would give the wrong law.

For an adaptive observer, a proposed programmable-oracle simulation would
sample labels for unopened private subtrees, generate the real transcript
and FRI trees using these simulated replies, and program the private
authentication paths consistently. Until a first conflicting query, answers
at fresh hidden frames can be coupled to independent labels. A distinguishing
bound must therefore include the probability of **any** prior or subsequent
query hitting a hidden input, programming collisions, nonce/entropy reuse,
sampling differences and observable aborts. Unopened internal compressions
can hide behind unknown child labels. The leaves in `aggregate_stark.rs`
are **unsalted**. A public nonce separates instances but supplies no secret
leaf entropy. The fixed-coin interpolation proof alone gives no adaptive
guessing bound for a concealed composition or offset leaf.

### Conditional single-proof hiding bound

Here is one way to handle adaptive guesses in the classical model. It
requires fresh independent masks, a fresh uniform nonce, unique typed
frames, an observer with access to the oracle **before and after** one
atomic proof, and no extra leakage from timing or secret-dependent failures.

Replace private tree labels by independent random labels, reserving oracle
inputs at the opened leaves and along their paths for the corresponding
answers. Compute the public transcript, grinding and both FRI trees with
the real algorithms in this experiment. This is implementable in protocol
order. Choose the private roots first, generate the DEEP replies at z,
choose the uniform batch polynomials at mixing, then extend the replies at
the sampled queries using conditional interpolation. In particular use the
same orbit values and boundary shares already sampled at z. Sample frontier
labels and path labels consistently at shared nodes. The simulated table
need never contain an unopened private input.

In the experiment one can equivalently generate the honest algebraic
view with independent coins. Private roots are independent labels, so the
coins in the transcript are fresh on new inputs. Keep a joint tape with
the exact rejected attempts. Run public validation on both sides and
simulate the same abort if it fails. For example, one pair of DER tuple
coordinates collides with probability `1/(p−1)`. The check in
`ZkX509DerStarkChallengesV1::validate` and the duplicate SHA folding-lane
check in `validate_zk_x509_sha_word_stark_challenges_v1` cannot be silently
dropped from the experiment. A uniform batch is
independent of the unmixed replies even though the implied offset depends
on them. Query sets therefore have their ideal law given the earlier
algebraic data. This reasoning requires unique fresh hash inputs and the
same schedule even for grinding failures. Couple until the first exceptional
event and charge it separately.

For each fixed extra unqueried base-field point y on a local coset, consider
the following eight coordinates **per row type**.

| Domain | Base | Auxiliary |
|---|---|---|
| MAIN | ByteMemory `EXEC_BITS` through `EXEC_BITS+7` in `stark.rs` | DER `AUX_STACK_PUSH_AFTER` and `AUX_STACK_POP_AFTER`, four lanes each |
| CA | First eight `CA_DIGEST_BYTE_BITS_START` bits | `source_aux_cell_v1(0,lane)` and `digest_aux_cell_v1(0,lane)`, four lanes each |

These columns enter the local numerator at the current point only. For
example the DER transition reads the **before** values at the next point
and the terminal columns are input byte and node. The CA next-row auxiliary
reads are serialized SHA and root I/O. MAIN's key plan uses the execution
value and the CA translations use the endpoints. Require this absence of
shifted or supplemental uses in every evaluator. For these columns retain
only the actual current queries, z and the local next-z in the interpolation
argument. Artificially revealing every next-query value could reveal y.
Including y costs at most `136+8+1=145` independent scalar coordinates per
column. Thus their values at y are uniform even fixing the native witness,
the bus coins and the needed evaluations of every other column. The masks
on auxiliary columns are fresh conditional on native base values. Guessing
a whole hidden trace leaf costs probability at most `p^-8` for either type.

For composition vary the eight **auxiliary** coordinates at y. Their
residues contain eight unit current coefficients with independent alphas
and nonzero divisors at y. Distinct choices give distinct residue vectors.
The visible recompositions use none of these extra coordinates. For each
alpha vector take the visible chunk shares uniformly in their fibers and
the full masked batch independently. Thus those observations add no
information about the choices given the coins. Do not fix the boundary
polynomials themselves. For uniform choices among `p^8` inputs the
expected collision probability of the recomposed quotient over random
alphas is at most `1/s + p^-8`. This follows by separating equal inputs
and conditioning on all but one distinguishing alpha for unequal inputs.
The expected squared Euclidean distance from uniform is at most `p^-8`,
so the expected largest mass is at most `1/s + p^-4 = 2p^-4`.
Guessing the chunk vector also guesses that recomposition. For the offset,
fix alphas and visible shares and repeat with the independent mixes. One
current divided difference distinguishes each unequal pair, its denominator
is nonzero and the batch is independent. Guessing the offset therefore
has the same bound. The averages include the coins, even though the
observer sees them before choosing an input.

Let A now bound classical observer requests in advance. A prequery naming the future
nonce costs at most `A/2^256` under unique framing. For postproof requests
run the observer against the simulated table **without** stopping at hits.
Its guesses can depend on every visible reply and on fresh table entries.
They have no additional information about the hidden coordinates. Union
over all positions, tree types and requests, avoiding any conditioning on
previous misses. Each unopened internal input has an independent hidden
child label, even if its own digest is in the frontier. There are fewer
internal nodes than leaves. The first-hit term for the two sets of four
private trees is at most

```
A (2^22 + 2^16) (2p^-8 + 4p^-4 + 4·2^-384).
```

Off a hit, fresh private labels can be coupled to the real oracle outputs.
For the initial health check of an ideal 64-byte stream in
`prover_randomness.rs`, couple before rejection. A constant 32-byte half
costs at most `2·2^-248` for either half together. Every prohibited period
divides 32, so equal halves cost at most another `2^-256`. If each mask is
sampled once the trace, boundary and offset count in base scalars is
`5831·1816 + 823·2100 + 4(8·137 + 589823 + 9215) < 2^24`. Sixteen
independent rejected u64 draws have probability below `2^-512` per
scalar, hence below `2^-488` for these masks together. On fresh transcript
inputs each of the 272 offsets rejects with probability below `2^-42`
per attempt. The union cost of offset exhaustion is below
`272·2^-10752`. A complete honest search of the u64 grinding space at
20 bits fails with probability at most `exp(−2^44)` per side. These bounds
concern ideal sampling. Reproduce the public failure branches even when
their ideal probabilities are small.
The single-attempt argument needs charges for any inconsistent programming or repeated
frames, differences in entropy and rejection sampling, and observer-visible
failures, retries and side channels. A concrete application must also
justify the independent coin experiment for these exact shared chains,
including challenge rejections. No bound on those remaining terms or
quantum hiding is asserted here.

### Adaptive serial releases under the hiding hypotheses

Fix deterministic bounds m on honest **attempts** (including retries and
withheld proofs) and A on all classical observer oracle requests. Each
attempt returns one atomic X5S1 proof or a single failure symbol. Allow requests before, between
and after calls. The next public instance and valid witness may depend on the
history, and witnesses may be correlated or repeated. Given that history and
the chosen inputs, require fresh independent prover bytes. Future choices may
use past public views and the witnesses but no retained private prover coins,
partial proofs or unobserved hash inputs. Compare executions with the same
public leakage policy, including release selection. This does not hide
equality or differences of identifiers across statements.

Use one programmable classical random oracle for the dynamic frames. Assume
the frame and transcript correspondence above and the single-proof algebraic
and hidden-position lemmas **uniformly for each allowed input and history**.
In particular the eight pivots must work throughout the full evaluators.
Require honest polynomial identities and degree bounds for all admissible
coins. Simulate all observable outcomes from public inputs and the simulated
view, including public rejection checks. Let `δobs` bound the advantage
from replacing the whole observation process under ideal bytes by this
interface. Let `δrng` bound replacement of the whole adaptive source by
independent bytes, including its availability, rollback and reuse behavior.
Neither cost is established for a deployment.

Write `L=2^22+2^16` and let B be a deterministic bound on distinct dynamic
frames in one honest attempt and its replay, including private labels.
The distinguishing advantage from a public-input simulator is at most

```
δrng + δobs
+ [m A + m(m−1)/2] / 2^256
+ m [2·2^-248 + 2^-256 + 2^-488 + B(B−1)/(2·2^384)]
+ m A L (2p^-8 + 4p^-4 + 4·2^-384).
```

Cap at one. Comparing two real witness strategies through this simulator
costs the sum of their two bounds. This is an unconditional experiment
over success and failure. It gives no such bound after selecting successful
proofs or a preferred retry. A loose `B=2^66` allows both complete u64
grinding searches in addition to the preceding frame inventory, provided
the same input bytes are replayed for cached trees, repeated derivations
and the final self-check. There is no absolute 128-bit claim for arbitrary
m and A.

**Entropy coupling.** `engine.rs::prove_zk_x509_credential_proof_observed_v1_with_rng`
runs preflight and assembly before opening `HealthCheckedTryCryptoRngV1`.
The first 32 of its initial 64 bytes become the nonce in `proof_instance.rs`.
The second half starts the mask stream. Couple **before** the initial check
in `prover_randomness.rs`. Its rejection event is covered by either constant
half or equal halves. Conditioning on passing it would couple the nonce to
private randomness. Subsequent reservoir blocks continue the stream without
rechecking that predicate.

MAIN samples base and auxiliary masks once per column in
`stark/main_trace_replay.rs::sample_and_commit_joined_v1`. Between those
calls `accumulator_stages.rs` samples CA base and auxiliary originals via
`accumulator_retained_columns.rs`. Replay reuses the same masked columns.
`stark/main_aggregate.rs` and `accumulator_stages.rs` use
`composition_masking.rs::blind_v1`, directly or via `split_evaluations_v1`.
The six and four chunks use five and three independent 137-term Fp4
boundary polynomials, respectively. Both joint provers use
`aggregate_stark.rs::build_fri_mask_oracles_v1` for the two offsets.
Together this is 14,717,932 base scalars. In `transparent_stark.rs`
`random_goldilocks_v1` takes the first canonical little-endian u64,
including zero, in at most 16 attempts. `random_goldilocks_fp4_v1` repeats
that four times. Independent raw draws give a uniform value independent
of the first acceptance index. Couple to unlimited sampling until exhaustion,
at total cost below `2^-488` per attempt. Fail-fast consumption of only
a prefix and disposal of an unread reservoir tail preserve freshness of
the *next* independent source block by conditioning on each finite consumed
prefix. An injected `TryCryptoRng` alone supplies no such guarantee.

**Oracle coupling.** For the analysis run an uninterrupted simulator that
never learns it guessed a hidden input. Give each call a fresh local table,
indexed by its nonce and family. During construction label every node of
the four private trees on each side independently by its typed position.
Use the algebraic simulator above in protocol order. For each opened leaf
and each ancestor assign its one canonical input to the corresponding
label. Keep shared paths consistent. A frontier node exposes only its
label. Other private inputs stay unassigned. Compute the public FRI trees
from the same two sampled batches. On release merge the programmed and
public entries into the observer's table, keeping the original answer on
conflict. For each fresh private input its label has the law of a fresh
oracle answer, even if the input depends on preceding answers. In the
coupling the omitted inputs are defined using honest masks and witnesses.
The simulator itself needs neither.

Use fresh uniform answers at distinct public inputs and reuse deliberate
repeats, including the X5B1 replay. Private frames are unique by family,
tree role, level and position. FRI leaves additionally bind round. Internal
FRI nodes shared byte-for-byte reuse the same answer. Distinct challenge
positions have different predecessor states or contexts by the state
induction above. On the honest schedule all dependencies are computed
before use, so an unexpected state merge requires equal outputs at distinct
inputs, costing at most `B(B−1)/(2·2^384)` within the call. Couple to
independent challenge tapes until that first divergence. Keep the
uninterrupted comparison tapes independent if a divergence occurs. Include full
accepted digests, rejected attempts, duplicate-coordinate checks, the
first successful grinding nonce in order and the exact offset counters.
Reject exactly on public validation or sampler exhaustion. Such events
need no separate loss if simulated, even if more likely than a hidden
input guess.

A well-framed dynamic request names at most one nonce. The i-th nonce
matches a prior call with probability at most `(i−1)/2^256`. An earlier
observer request names that nonce with probability at most `2^-256`.
On a silent failure discard that call's local table and charge the same
price for each later request naming its unreleased nonce.
For this step the simulated failure symbol must reveal no nonce information,
even jointly with the simulated public history. For example a public
challenge-check failure can use an independent ideal coin tape in the
fresh namespace. Pre-entropy failures need no table. Each request and attempt
pair is charged at most once, before the call or after a silent failure.
All choices past a first conflict can continue on independent simulated
tables. The union bound uses no conditioning on prior misses.

Fix one potential attempt, role and position in advance. Assign zero
hit cost if unreleased or opened. In the uninterrupted simulation the
later transcript is generated from the simulated public view, fresh
table answers and the allowed inputs to later calls. Even granting the witnesses, it supplies no further data
about the hidden mask coordinates. Thus the single-position guess bounds
apply to every later request, averaged over that session's coins. Sum over
all positions, trees, attempts and request numbers. This yields the last
term without assuming that a position selected **after** seeing the coins
has the fixed-position bound.

**Boundary of the experiment.** `holder/lifecycle.rs` consumes the pending
proof on release. In `crates/iroha_data_model/src/privacy/zk_x509_interval.rs`,
`PrivacyZkX509HolderScheduleV1::new` first admits the public window within
the signed intervals. For admitted inputs the minimum used by
`presentation_deadline_unix_ms` therefore equals the public end second.
For fixed phase times, budgets and authenticated State the remaining
deadline comparison adds no private interval dependence. Actual elapsed
time, resource failures, accelerator quarantine, private validation errors,
self-check failure, status detail, retries and selection for submission
still require a leakage policy or a bound in `δobs`. Atomic release and
freshness across attempts are hypotheses on the system around the prover.
This argument provides no concurrent, quantum or concrete SHA3 theorem.

### Implementation checks and independent review request

The following checks can falsify individual implementation premises. They
cannot certify the quantified arguments. Reproduce the exact rational
comparisons, including the strict-threshold variant and separate work
budgets, with `python3 -m pytest -q scripts/tests/check_zk_x509_proof_geometry_test.py -k joint`.

| Obligation and owner | Regression or adversarial control | Remaining review |
|---|---|---|
| Move 1, `credential_pre_aux.rs`, local AIRs, `profile/readiness_certificates.rs` | `every_byte_of_every_public_profile_and_base_root_input_is_bound`, `all_eleven_family_positions_are_order_bound`, `every_byte_of_all_272_encoded_challenges_is_locally_bound`, `joint_first_round_local_buses_fit_the_configuration_allowance` | Close the tuple, gate, pole and multiplicity census and [credential coverage](zk_x509_relation_coverage.md) including CRL, ownership and selective disclosure. |
| Move 1 products and lookups, `rfc5280_stark.rs`, `p256_value_bus.rs`, `sha_call_bus_stark.rs` | `mixed_domain_copy_factors_reject_homogeneous_multiset_alias`, `sorted_adjacency_and_four_lane_permutation_resist_coordinated_values`, `four_lane_collision_inventory_includes_projection_without_certifying_joint_security` | Check that multiset compression is injective as a formal polynomial up to the claimed equivalence and no active event falls outside the budgets. |
| Moves 2–3, `credential_joint.rs` and both quotient evaluators | `joint_auxiliary_binding_preserves_both_original_roots_and_context`, `shared_point_binds_every_oracle_and_both_complete_local_transcript_states`, `deep_point_census_counts_the_actual_opening_maps` | Check every active independent coefficient, divisor and restored degree against the verifier and the original relation. |
| Move 4, `stark/main_joint.rs` and `accumulator_joint_verifier.rs` | `both_complete_deep_states_and_each_original_opening_precede_each_local_mix`, `main_batch_counts_active_weights_and_preserves_unused_squeezes`, `actual_ca_joint_fri_binds_every_original_supplemental_opening_and_paired_main_record` | Check both ordered opening maps, the unused draws and the affine offset. Check the 36 values against both descriptors with `compact_ca_descriptor_pin_names_the_exact_dedicated_prover_and_verifier` and `compiled_profile_rejects_unjoined_signature_scalars`. |
| Weighted tails, `aggregate_stark.rs` and `profile.rs` | `joint_weighted_fri_bounds_cover_every_fold_and_explicit_terminal`, `zk_x509_weighted_paths_count_original_indices_at_both_terminal_depths`, `paired_fri_leaf_authenticates_both_values_and_context`, `streaming_fri_replay_rejects_material_and_query_substitution`, `noncanonical_fields_and_terminal_high_degree_reject` | Check the weighted theorem hypotheses, squared cosets, index order, terminal reconstruction and authentication of partial words. |
| Classical reduction, `transparent_stark.rs`, `privacy_outer_hash.rs` and Merkle owners | `sha3_fp4_sampler_rejects_whole_tuple_and_absorbs_all_accepted_bytes`, `sha3_query_sampler_uses_full_u64_rejection_space_and_checked_counter`, `scoped_x509_frames_match_independent_bytes_and_all_stream_owners`, `original_joint_capabilities_reject_foreign_nonce_and_swapped_families_before_mutation` | Audit parses, roots and every dependency, challenge start, speculative work and shared prefix, including acceleration. Resolve quantum and composition scope. |
| Hiding, `main_key_joins.rs`, `accumulator_private_links_tests.rs`, `composition_masking.rs` and entropy owners | `translated_point_census_bounds_actual_per_column_mask_coordinates`, `complete_key_and_digest_opening_plan_has_sufficient_conditional_trace_masks`, `adjacent_masks_cancel_in_every_coefficient_with_distinct_private_randomness` | Check the actual masked support, oracle coupling, aborts, entropy health, repeated proofs and side channels. |
| Unopened leaves, `stark.rs`, `der_stark.rs` and `accumulator_stark.rs` | `hiding_io_bits_affect_only_the_current_row`, `hiding_der_stack_after_values_have_independent_current_residues`, `hiding_ca_coordinates_are_current_only_with_distinct_unit_residues` | Confirm the current-only property for all inputs and check every supplemental use and independent residue weight. |

The production caller of `profile::require_consensus_security_v1` is
`privacy_profiles.rs::compiled_zk_x509_profile_v1` via
`compiled_privacy_profile_v1`. Snapshot construction and validation reselect
the compiled profile. Core State, Torii, Kagami and SDK catalog consumers
inherit unavailability. Policy in `privacy_state/protocol_policy.rs`, Core's
`smartcontracts/isi/privacy/x509_submission.rs` and
`privacy_verifier/x509_attachment.rs` cannot obtain authority from the raw
holder/replay verifier. Generic dispatch is separately unsupported. Controls
include `zk_x509_construction_refusal_preserves_exact_immutable_profile_binding`,
`consensus_entry_point_reports_the_missing_joint_security_reduction` and
`x509_policy_cannot_replace_missing_joint_security_construction`.

**[V.4 review scope](zk_delivery_plan.md#v4-independent-security-and-hardware-evidence).**
Separate source reads covered the conditional classical reduction, native
DER and P-256 census and the RFC ordinal equation. They identified the
need to count conflicting leaf hashes before merging, to use a single
event per prefix across both forks, and to compare the count of CRL entry
nodes directly with the time census. Check each finding against the
candidate's source changes, compiled profile and actual executable.
TODO(X.3) Complete the remaining checks above and the platform review.
This review does not establish the hypotheses for every allowed statement. Retain the typed refusal until the actual construction and
correspondence are established. A signature or resource receipt cannot
replace them.
