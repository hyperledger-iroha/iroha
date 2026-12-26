# X509 joint original-polynomial relation

This source contract describes the first-release MAIN/CA continuation in
`crates/iroha_core_privacy/src/privacy_engines/zk_x509`. The nonce-scoped
maximum for profile `bcec5f69` verifies and exceeds the proving deadline.
Earlier source12 evidence predates this framing and failed time and literal
address-space limits. Independent relation, transcript and zero-knowledge
qualification remain required. Activation stays unavailable. Current
evidence is recorded in [the goal tracker](zk_first_release_goals.md).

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
under the unchanged 9,437,184-byte cap. The [native maximum](../docs/validation/maximum_x509_macos.md)
attained this source-derived bound and failed the proving deadline. The partitioned MAIN section cap is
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

The following argument requires independent review for the current profile.
The diagnostic soundness pin remains zero. After checking the profile,
`profile.rs::require_consensus_security_v1` returns
`JointSecurityReductionIncomplete` independently of that pin.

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

The rejected z count is at most E=1+741*(2^19+2^22)+110*(2^12+2^16)=3,504,136,193. MAIN native subgroups and all 24 translated MAIN multipliers lie in H19, preserving both H19 and generator·H22. The original point and six power2, nine power8 (five keys and four signature-scalar pairs), one power16 and twenty power32 maps have summed degree741. A nonzero scale times X^k has at most k preimages of any forbidden point. CA has two local and 108 translated linear maps. Collisions only reduce the union. SDK independent review confirmed the census before the power16 map and the four signature-scalar power8 maps were added. `deep_point_census_counts_the_actual_opening_maps` derives the changed map multiset from the actual plan, and `profile_descriptor_records_the_joint_ledger_values` checks that the profile descriptor records this E. A separate source read checked these maps against the two verifier plans. The earlier SDK review covers only its original maps. Therefore the sampling support has size at least |Fp4|−E.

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
|CA local AIR|three committed factors and up to two fixed selectors|3C + 2(2^12−1) = 35,838|H12|
|CA four-chunk recomposition|sum X^(j*(C−137))*q_j(X)|C+3(C−137)|none|

In `accumulator_stark.rs`, the SHA source recurrence multiplies the previous
auxiliary cell by two `source_factor_v1` values. Each dynamic factor is
`FIX_LEAF + FIX_NODE * factor`. The compressed word has degree at most C,
including the fixed constants in `source_word_v1`. Each selector can add
4,095 even though its values on H12 are Boolean. The symbolic degree three
counts committed factors only. For honest columns the corresponding quotient
bound is 3·6,195 + 2·4,095 − 4,096 = 22,679. For restored columns the local
numerator bound is below 4C. The recomposition multiplied by the vanishing
polynomial has degree at most C + 3(C−137) + 4,096 = 40,549.
`local_ca_residues_charge_both_fixed_selectors_before_division` interprets all
1,363 local equations with syntactic degree bounds, including both rows and
the fixed schedule. `test_joint_ca_fixed_selectors_fit_the_cleared_degree`
checks the budgets against the source parameters.

No power32 evaluation occurs inside a product. Every active MAIN divisor is square-free and divides V_MAIN=X^(2^19)−1. The CA divisor is V_CA=X^(2^12)−1. Consequently conservative cleared relation degrees are B_MAIN=32D+2^19=19,398,656 and B_CA=4C+2^12=40,960. Honest cross quotient degree 532,297 is deliberately not used as an adversarial extraction bound.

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

This ledger is a candidate interactive algebraic argument. Independent
review must check the mixed-domain hypotheses and the round-by-round
random-oracle reduction below. Native tests and integer inequalities alone
cannot establish them. The separate joint zero-knowledge proof must compose
per-column mask closure, 137-coefficient adjacent chunk masks, independent
FRI-mask decoupling, adaptive transcript simulation and failure behavior.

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
transcript/Merkle reduction and joint zero knowledge remain open. The
[native maximum](../docs/validation/maximum_x509_macos.md) exercises the
Projection/SHA implementation on a synthetic credential. This leaves
the universal bus implication and the consensus refusal unchanged.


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
Projection block (zero-based index 15) that equates RFC `BASE_VALUE` on the run with the Projection
value column on rows `0` through `300 + 264 d`, through the native-root power
map `X^16` between the log-19 and log-15 domains. The verifier evaluates
`(V(X) - P(scale X^16)) / product_i (X - x_i)` with one new original opening of
the Projection value column. Before this block the only equality between the
two sides was a host check in the MAIN assembler, so the SPKI, serial and
attribute bytes that Projection frames and hashes were not tied to the parsed
documents. The raw length bytes are joined, so the Projection length prefix
inherits the RFC canonical form.

MAIN's key/digest alpha group has 26 members and X5M1 carries 36 original key,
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
and the [CRL entry count](zk_x509_relation_coverage.md#absent-revokedcertificates-sequence-and-entry-count).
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

Fix the statement, genesis and public record r. For a listed pair B of
base vectors, let `U_r(B)` mean that the exact base constraints, public
bindings and **uncompressed** bus equalities hold. This predicate uses no
challenge. Let `E_r(B,A;χ)` mean that the unbatched native MAIN, CA and
cross equations hold for auxiliary pair A at the actual move-1 draws χ.
The implication needed outside the first flag is

```
∀ B in the pre-χ lists, ∀ later A, E_r(B,A;χ) ⇒ U_r(B).
```

In particular, it is insufficient to check only the honest auxiliary
construction. To prove the implication, fix B before χ and bound the event
that *some* later A satisfies E when U fails. A mandatory recurrence
with fixed endpoints, for example, eliminates A if multiplying its
factors or summing its increments yields a necessary identity depending
only on B and χ. The family lemmas below give the required identities
under their individual hypotheses. Once the implication holds, a false
instance has no listed pair satisfying E, regardless of the order of the
auxiliary commitments. This supplies the premise of move 2.

Two separate obligations remain. The [relation argument](zk_x509_relation_coverage.md)
must imply credential validity from U for *every* such B. Conversely,
completeness requires the honest construction on valid inputs to produce
E for admissible draws, with failure handling accounted for separately.
The probability calculation below proves neither obligation.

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

### RFC first-move lemma

Fix a candidate MAIN/CA base pair and the verifier schedules for `d = 0,…,4`
disclosures. Assume the native equations hold before composition batching.
In `credential_pre_aux.rs` both base roots precede family 2, zero-based draws
28–75 of X5B1, four lane-major vectors of twelve coefficients each.
`stark/main_joint.rs` checks the MAIN binding and
`accumulator_joint_verifier.rs` rederives it with the decoded CA root.
Both transcripts absorb the encoded challenges and state before their
auxiliary roots. Use independent nonzero draws in the ideal experiment
before the duplicate checks. Rejection contributes no acceptance event.

**Census.** The 39 in `ZK_X509_RFC5280_STARK_COMPRESSED_RELATIONS_V1`
is a conservative ceiling. The current evaluator needs **19** comparison
polynomials in the RFC coins, comprising 17 local and two external. The two
DER joins use family 5 and are already in the DER allowance. Neither the
four lanes nor the auxiliary partial products are independent comparisons.
The following are upper bounds on total degree in one lane's coefficients.
For a lookup the bound is the combined number of possible source and query
events minus one, even if a source has large field weight. For products use
the larger side. All RFC column numbers are zero-based auxiliary indices.

| Comparison | Columns | Count | Degree bound |
|---|---|---:|---:|
| Domain 80 producer/consumer, roles 1 through 9 | 192–263 | 9 | 301 + 264d, 12,312, 4,104, 4,104, 320, 325, 91, 91, 1 |
| Shared copy, 90/98/99/102/103/104 | 48–63 | 1 | 30,311 |
| Sibling ordinals, 95 | 176–191 | 1 | 38,912 |
| DER byte lookup, 91 | 64–87 | 1 | 101,894 |
| DER node lookup, 92 | 88–111 | 1 | 82,382 |
| Grammar rules, 93 | 128–151 | 1 | 38,997 |
| Parent metadata, 94 | 152–175 | 1 | 77,804 |
| Profile patterns and topology, 96/97 | 16–31 and 112–127 | 1 | 120,831 |
| Time nodes and timestamps, 100/101 | 264–279 | 1 | 39,201 |
| Domain 80 SHA union of roles 2, 3, 4, 7 | 32–47 and consumer products | 1 | 20,611 |
| Domain 80 governed root, role 8 | consumer product and CA | 1 | 91 |

The remaining RFC columns 0–15 implement the DER byte and node products.
The column ranges exhaust the 280 auxiliaries in `rfc5280_stark.rs`.
The bounds follow from `family_counts`,
`fixed_row`, `compile_output_topology_v1` and the following gates.

* There are 32,768 byte and 38,912 node slots. At most 38,893 nodes
  are non-roots since the 19 fixed slots each reserve row zero. The
  ordinal table has 38,912 slots, separate from 86 required rule rows.
  Domain 95 includes document, parent, child, parent's count, start and
  exclusive end. Domain 94 includes document, parent node, role, instance
  and count. Its table contributes every node and its queries every
  non-root. Domain 93 queries every node with the parent and child roles,
  packed tag, ordinal and count rules, instance coefficients, root kind
  and profile flag.
* For 92 allow 5,334 serial sources, 22,705 output producers, 256 basic
  constraints rows, 296 signature rows and twice 7,440 endpoint rows
  from `rfc5280_copy_census.rs`. This last number covers 3,600 equality
  and 3,840 embedded slots per side. The output query uses base G/H for role
  and instance. The extra serial and disclosure node selectors fall on
  length rows with zero byte gate. For 91 use those same query capacities
  plus 16,384 FixedByte, 8,192 NameValue and 1,080 Decimal rows.
  The byte key is document, address and value. The node key includes
  document, node, all three span endpoints, tag class, construction,
  tag number, role, instance and content length.
* The profile lookup has up to 32,768 verifier patterns, 38,912 node
  sources and two queries per FixedByte or NameValue row. Domain 96
  includes pattern identity, variant, source role, offset, length, byte
  and both endpoint flags. Domain 97 includes role, document, node,
  spans, instance and tag. Numeric events occupy at most 38,912 node
  slots, two phases per 72 calendars and 146 relation rows. Domain 100
  includes document, role, instance, node, tag and content span. Domain
  101 retains the first three fields and the timestamp.
* The copy key pair and value carry the serial frame, calendar component,
  range slack, name OID selection or endpoint byte. Time components also
  carry source start and encoding. Source capacities in domain order
  are 5,334, 1,080, 73, 16,384, 3,600 and 3,840. Consumer capacities
  are 5,334, 432, 73, 8,192, 3,600 and 3,840. The sums are 30,311
  and 21,471. Activity, comparison phases, Decimal component ends,
  Calendar phases 1–6, relation right operands and range ends are
  fixed or Boolean. `name_policy::residues` forces the OID first flag,
  and `copy_census::residues` forces Boolean live prefixes. Each side
  therefore selects at most one tagged factor per row.

**Weights and poles.** All tuple fields, gates and multiplicities are
fixed once the base pair is chosen. The 19 normalization identities
recompute the committed helpers, including the gates in
`rfc5280_binding_glue.rs` and `rfc5280_copy_census.rs`. For ordinary lookups the zero-safe
equations force the gate itself to be Boolean. If it differs from one,
both inverse and zero flag vanish, forcing gate zero. Numeric gates are
explicitly Boolean and disjoint. An active denominator L forces
`(zero,inverse)` to be `(1,0)` at a pole and `(0,1/L)` otherwise.

Queries have weight −1. Source weights on 91, 92, 93 and 96 are base
fields C, F, A and D respectively. They may be arbitrary field elements
before matching. Exact equality determines the **aggregate** per tuple,
with no need to infer an integer for each duplicate. An absent table key
cannot cancel a positive query count below p. The 94 weight is the packed
16-bit child count. The 97 weight is one where the domain-93 profile flag
selects a node. Numeric source weights are one except that the thisUpdate
timestamp has weight `2+n`. The census starts at zero, adds one per active
entry relation's right phase and equals the carried n on the intervening
SerialSource rows before weighted serial comparisons. Thus n is in 0–64
independently of the numeric lookup. Exact 100/101 matching then counts
the authenticated entry times. The five role zero tests select all time
nodes and calendar identities have fixed document, role and instance
once the global certificate bit is fixed. The fixed rule equation
`(role−33)(role+65536n−32) B = A−n` sets the unique CrlEntry rule's
weight to n and the CrlEntries weight to zero when n is zero.
This uses a fixed rule selector disjoint from the ordinal adjacency
selector and keeps native degree four.

For each single-domain comparison the homogeneous factor has the same
nonzero domain coefficient. Mixed domains use a fixed affine constant
one. Distinct tuples within each comparison therefore have nonassociate
linear factors. Unequal product multisets have a nonzero difference by
unique factorization, including when an evaluated common factor vanishes.
For a weighted difference combine identical tuples and discard zero
weights. On nonempty remaining support S the polynomial
`Σ_t w_t ∏_{u∈S, u≠t} L_u` is nonzero by reduction modulo any L_t.
Acceptance forces its vanishing off poles. A single pole in S contradicts
the singular sum, and at two or more poles every summand vanishes.

**Endpoints.** In `evaluate_rfc5280_relation_with_context_v1`, first
and last are rows 0 and 524,287. Continuation stops only at last,
which lies in the 231,786 fixed padding rows with no events.
Copy, ordinal and DER products
start at one and carry each after-value into the next before-value.
Copy and ordinal compare last after-values. The first eight
`main_terminal_links.rs` quotients equate DER and RFC last after-values.
Ordinary reciprocal and singular sums start and end at zero, with the
transition adding each signed contribution before the padding endpoint.
`numeric::lookup_residues_v1` explicitly includes the last delta.
Output accumulators start at one and compare last before-values. Every
scheduled byte is required active. Domain 80 contains role, channel,
receiver, receiver instance, offset, value and direction, with producer
metadata normalized to the fixed read endpoint.

* `sha_call_bus_stark.rs` emits four RFC streams per segment from fixed
  descriptors and base message bits, masks and raw lengths. Segment
  products start at one. The last live calls 20, 25, 9 and 28 have no RFC
  events, so the before-values at rows 480287, 521951, 521695 and 448191
  include all events. `main_sha_union.rs` forces each constant RFC bridge
  to the product of the four streams at that segment endpoint. At the
  RFC last row the four bridges multiply to the product of the four
  consumer roles. Eliminating these auxiliary centers gives one
  comparison per lane with `5·(4096+8)+91` events per side.
* `accumulator_stark.rs` initializes the CA product with the first
  byte and includes every next byte through row 103, covering rows
  13–103 on channel `30+2d`. Links 104–107 of
  `accumulator_private_links.rs` use unit start and public factors.
  The multiplier `ω19^(128·103+1)` sends the RFC last point to
  `ω12^103`. Thus only the two 91-byte products are compared.

The joint verifier in `stark/main_joint.rs` calls
`verify_main_deep_constraints_with_ca_v1` with the CA contribution.
`stark/main_oods.rs` combines the 2,179 local RFC residues, including
all 36 private output equalities, with the terminal, key, union and CA
quotients. CA verifies its local equations and supplemental openings.
These implications use the joint original-polynomial argument.

For degree D the four lanes cost at most `(D/(p−1))^4` by
Schwartz–Zippel. Reuse across comparisons costs a union bound. For the
degrees above at d=4, the sum of fourth powers is 411,677,749,241,147,375,707. Thus all
64 candidate pairs cost less than `2^-181` in RFC coins alone. The
existing `64·39·(2^19/(p−1))^4` charge also suffices. The argument
assumes the ideal draws, fixed-schedule correspondence and the shared
candidate bound. It establishes weighted tuple equalities outside the
charged events. Full credential equivalence, batching, Fiat–Shamir
and hiding require their separate arguments.

Relevant controls include
`every_committed_degree_normalization_helper_is_constrained`,
`mixed_profile_lookup_factors_reject_homogeneous_weight_alias`,
`normalized_copy_product_is_total_at_a_forced_zero_factor`,
`singular_inverse_prefix_and_event_mutations_are_rejected`,
`empty_crl_requires_absent_entries_even_with_arbitrary_rule_helper`,
`ordinal_product_binds_both_endpoints_and_rejects_coordinated_sibling_swap`,
`local_rfc_relation_removes_only_four_public_claims_and_preserves_private_equalities`,
`private_sha_join_points_are_after_all_rfc_events_for_every_public_shape`,
`each_union_equation_binds_every_source_and_accepts_zero_products` and
`each_of_108_quotients_binds_original_main_start_and_ca_fields`.
`local_rfc_air_bounds_every_residue_including_fixed_selectors` evaluates
the generic local equations without simplifying even a product by zero.
The 2,179 bounds at degrees one through four have counts
1, 917, 600 and 661. The separate maxima in base, auxiliary and fixed
variables are three, two and three. Every one of the 280 auxiliary
indices occurs. Occurrence alone says nothing about uniqueness.
`first_move_census_matches_fixed_output_selectors_and_degree_budget`
enumerates both output families for all 16 disclosure subsets with
the remaining public fields fixed. It checks the one-hot selectors,
endpoints, role and channel order, byte offsets, padding and counts and
recomputes the 19 comparison budgets from the family populations.
TODO(X.3) Prove that all admissible schedules and arbitrary satisfying
rows obey the assumed event bounds and tuple interpretations. Check each
gate and the external joins against credential semantics.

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

### I/O and Projection at move 1

Fix a candidate base pair and the verifier’s native schedules for
`d ∈ {0,…,4}` disclosures. In `credential_pre_aux.rs`, after both base roots,
family 3 draws four groups of two copy and five compaction coefficients,
family 4 draws four groups of five I/O coefficients. The Projection hash
bus must equal family 1. In the ideal experiment charge four independent
lanes before any duplicate check. Every active linear factor below is monic in one
challenge indeterminate. Over the polynomial ring of the candidate field,
two such linear factors are associates only when their coefficient tuples
coincide. Unique factorization recovers multiplicities. The comparisons
multiply from one on both sides without division, so even a common zero
factor is covered by the difference polynomial’s root event.

**ByteMemory.** `main_io.rs` and `MainIoFixedScheduleV1` fix
`40 + 5d` declarations and `L = 55,922 + 4,736d` accesses. Each address has
one write and one read per declared consumer. In `io_constraint_residues_v1`,
the execution and sorted topology, including roles and instances, is fixed.
Values are eight Boolean bits, with inactive values zero and public reads
fixed. The sorted adjacency flag connects every row of each address to its
write. Each side starts at row zero, multiplies through row `L−1` inclusive
and compares there. Padding has factor one and the continuation columns
copy that endpoint. The factor
`β + c·channel + o·offset + v·byte + w·is_write` omits the endpoint role
safely because every read at the same address must equal that one byte.
Thus exact multiset equality fixes every execution read even with duplicate
read tuples. The degree is at most `L ≤ 74,866`. This proves internal
consistency. Only five 65-byte write ranges and one selector write are
joined externally by `main_key_joins.rs`. No additional cross-table link
follows from a declaration.

**Projection.** In `evaluate_zk_x509_projection_stark_residues_v1`, both
local comparisons start on row zero, carry through all adjacent rows and
compare after row 32,767. The fixed compiler makes a cycle per `CopyKeyV1`.
Matching `γ + VALUE + β·label` with identity labels 1 through 32,768 on one
side and successor labels on the other forces identical values along each
cycle. This includes the frame’s SPKIs, serial and disclosed values with
their raw length bytes. The verifier joins the first `301 + 264d` input rows
directly to RFC. The RFC serial and disclosure residues force seven and six
leading zero length bytes respectively, so the eight-byte variable field
lengths cannot wrap modulo p. The separate total message length used by
the SHA join is the **count** of used bytes, bounded by 2,048. No inference
of unique u64 encoding from field equality alone is needed.

Source and output each contribute `7·2,048 = 14,336` factors
`γ + USED·(a + i·FIX_INVOCATION + j·MESSAGE_BEFORE + v·VALUE)`.
Unused slots contribute γ, including inactive calls. Boolean use and the
per-invocation counter advancing from zero give distinct consecutive used
positions. Fixed constants and copies are used, and variable regions have
a prefix of the declared size. Each output has the same prefix length and
a zero tail. Matching the tuples therefore gives the ordered compacted
message. Attribute salts are private 32-byte openings, with no assumption
of entropy from this argument. The three local comparisons together cost
at most `64·(74866^4 + 32768^4 + 14336^4)/(p−1)^4 < 2^-185`, already
inside the larger local allowance.

Controls include
`io_material_rejects_off_by_one_selectors_padding_forgery_and_continuation_mismatch`,
`io_fp4_matches_independent_base_interpolation_and_embedding`,
`copy_product_is_total_at_a_challenge_collision_and_rejects_a_bad_multiset`,
`every_projection_committed_column_and_opening_family_is_bound`,
`projection_sha_typed_products_bind_length_call_order_and_zero_collisions` and
`mixed_native_degree_projection_join_preserves_original_masks_and_rejects_false_endpoint`.
The additional `projection_sha_products_match_actual_credentials_and_rehashed_substitution_fails`
requires explicit ignored-test selection. These tests address different
premises of the conditional argument.

### SHA first-move lemma

`engine.rs::verify_zk_x509_credential_subproofs_v1` extracts both base
roots. `derive_zk_x509_credential_pre_aux_binding_v1` binds them in
MAIN, CA order under the proof instance, profiles and public inputs.
Among 272 zero-based draws the SHA call coefficients are 0–27, word
memory 176–191 and base folds 192–195. Projection reuses the first
family. Repeated word labels use distinct counters and chaining states.
`stark/main_joint.rs` checks the MAIN input and `accumulator_joint_verifier.rs`
rederives the binding with the decoded CA root. Each absorbs the state
and encoded draws between its base and auxiliary roots. Both auxiliary
roots precede the active alphas. Use independent nonzero draws in the ideal
experiment before duplicate checks. The concrete transcript lift remains
a separate hypothesis.

Fix a candidate base pair. In `sha_word_stark.rs` the 441 Horner inputs
are 200 unused-cell checks, 38 word/digest checks, 96 sigma, 56 Boolean,
40 addition and 11 memory checks. The capacity wrapper disables the inner
memory checks and uses separate active-memory equations. Its copied
auxiliary continuation cells never enter the fold. Each inactive group
has 64 base inputs. Fix the first nonzero row and group before sampling.
A nonzero polynomial of degree at most 440 must vanish in four lanes.
Charging three suffices. `sha_word_wide_fold.rs` weights term i by
`x^(440−i)` and subtracts `2^32` per overflow since `2^128 = −2^32`
in Goldilocks. At most 440 carries occur.

For the capacity wrapper the common raw fold is
`H(γ)=Σ_(i=0)^63 current_raw[i]·γ^(63−i)`. The two inactive groups
still emit separate vectors, first compute then memory. Each gate
multiplies H once per lane. Distributivity gives exactly the polynomial
whose coefficients are the gated cells, even when a gate is zero or an
arbitrary extension-field value. Reusing H requires no new independence.

For each RFC stream in `sha_call_bus_stark.rs` the four events use the
same role, channel, endpoint, offset and lane. Only the tuple's value
coordinate changes. Write its compression as `F(v)=a+bv`, and let
`S=Σ s_i`, `V=Σ s_i v_i` over message, zero, high and low selectors.
The emitted update uses

```
S·(F(0)−1) + F(V)−F(0) = Σ s_i·(F(v_i)−1).
```

The zero event enters S. No step assumes the selectors are disjoint,
Boolean or nonzero. The message value includes its original byte mask.
The 5-, 8- and 13-cell packs are sums of `2^i·cell_i`. Even at 13
cells the unreduced base-field sum is below `2^77`. Multiplication by
the embedded scalar gives the same polynomial over Fp4. Check
`rfc_packing_matches_independent_scalar_sums_for_all_opened_widths`,
`factored_sha_gates_and_rfc_events_match_original_at_field_boundaries` and
`ordered_emission_matches_preserved_raw_capacity_and_batch_bodies_over_f_and_fp4`
against the preserved equations. These identities preserve the original
degree and bus obligations.

The capacity AIR checks each call separately. The IV and active block
prefix, marker and count equations force at least one block and fix all
digest addresses to `680·active_blocks+j`. Each active block writes
`16+48·3+64·8+8=680` distinct words and has 1456 operand reads.
Only the first Boolean chunk emits events. The local pair and quad
equations determine their products. Execution and sorted rows have
a shared active prefix. All three products start at one, skip inactive
rows and end at the same carried cell. Each factor has coefficients
`(1,address,value,write)` against independent variables, so unequal
multisets give a nonzero difference. Exact equality preserves counts.
The sorted prefix starts with a write at zero. Adjacent active entries
either read the same address and value or write the next address, with
no possible wrap. Thus reads agree with the unique writes regardless
of execution-table order. The active table need not equal the public
maximum-capacity address schedule. Fix one unequal call per comparison,
or sum fourth powers over calls using `2136·616+16·29=1316240`.

`compress_sha_call_fields_v1` likewise gives coefficients
`(1,call,role,slot,kind,word,value)`. For calls 16–28 each original
endpoint relation in `accumulator_private_links.rs` imposes
`P·(S−C)=0` for the same segment prefix P, SHA call product S and
CA product C. The last memory row has no source or digest factor.
`accumulator_stark.rs` forces 48 source and eight digest words per call.
Leaf words 16–38 use the serialized SPKI accumulator, the other 25
use public constants. For the first unequal source or digest list,
P is a nonzero formal polynomial. Keep P in the difference to charge
even evaluations where it vanishes. Its prefix and this call together
fit `16·616+8·29=10088` events. No division or union over hypothetical
prefix choices is needed.

`projection_sha_bus.rs` and `sha_projection_bus.rs` force up to
`7·(512+1+8)=3647` typed events. For slot s the axes after
the unit coefficient are `(5+s,4,s,kind,index,value)`. Kinds 3, 4 and 1
distinguish 512 big-endian zero-padded payload words, one length and eight
digest words. The SHA count starts at zero. Each increment is forced by
fixed input rows, base activity and byte masks. The first physical calls
4, 0, 1 and 3 have no Projection event at row zero. Each cyclic product
starts at row one, includes the final row and stores its terminal at zero.
The last four equations of `MainShaUnionPlanV1::evaluate_with_v1` compare
the Projection terminal to the product of all four SHA terminals at X=1.
RFC streams use their own charge.

For `D=p−1` the resulting SHA charge over 64 pairs is at most
`64·[2·(1316240/D)^4+(13735/D)^4+(440/D)^3] < 2^-158`.
The two lists share coins, so use the sum of fourth powers bounded by
the fourth power of the sum. This assumes the stated fixed schedules,
exact native recurrences and joint list and transcript hypotheses.
Controls include `all_eleven_family_positions_are_order_bound`,
`widened_sha_fold_matches_horner_and_independent_polynomial_at_field_boundaries`,
`capacity_digest_address_stays_bound_when_local_event_pair_is_rewritten`,
`each_of_108_quotients_binds_original_main_start_and_ca_fields` and
`projection_sha_typed_products_bind_length_call_order_and_zero_collisions`.

### One event per prefix at moves 2–4

For each listed base and auxiliary pair, branch and allowed public choice,
write its terms as `α_j N_j/d_j`. Before sampling active alphas, choose the
first failing term, if one exists on this branch, and its first failing
native root u in verifier order. Use the [divisors and vanisher V](#explicit-degree-census)
for that branch. A branch with no failure needs no such event.
Set `c_j=N_j(u)·(V/d_j)(u)`, evaluating the polynomial quotient.
If `d_j(u)=0`, the second factor equals `V′(u)/d_j′(u)≠0` since
the roots are simple. Otherwise that factor is zero. Thus c is nonzero
even when many divisors overlap. Cancellation implies `Σ α_j c_j=0`,
a fixed hyperplane of mass `1/s`. Use this dominating event. For
**every** later choice of chunk representatives, the polynomial

```
D(X) = Σ α_j N_j(X) (V/d_j)(X) − V(X) Σ X^(k(K−137)) Q_k(X)
```

still takes the value `Σ α_j c_j` at u. Hence off that event it is
nonzero before sampling z. Both verifiers use reverse Horner at
`z^(K−137)`, so multiplying their tested identities by V(z) gives
exactly `D(z)=0` for matching openings.

Only draws after the joint auxiliary absorb are active. MAIN's
`main_oods.rs::quotient_v1` zips lane zero against every local residue
in registration order. The following 350 draws have disjoint zero-based
ranges. Terminal links use 0–191. The key plan uses 192–217 in slices
of 17, 5, 2 and 2. SHA union uses 218–241 with local indices
`4·segment+lane`, `16+lane` and `20+lane`. The 108 cross terms use
242–349 even when start values repeat. CA uses its own 1,363 local
draws in `verify_ca_deep_constraints_v1`. Equal draws remain legal.

At move 4 use degree at most K for the restored trace and chunk
polynomials, and degree below K for each divided difference and the
affine offset. As in the [original-column map](zk_x509_relation_coverage.md#binding-and-mask-rank),
complete holes in committed inputs **before** forming the
divided differences. Unauthenticated positions still cannot pass a
query. On each local agreement set S of size at least aL, restoration
by `R↦(X−t)R+v` is a bijection onto the compatible sublist at move 3
with agreement on that S, each claim satisfied and W of degree below K.
Its inverse
takes `P↦(P(X)−v)/(X−t)` for every claim `P(t)=v`. The quotient is
polynomial of degree below K, uniquely determined even for coincident
claims. For the same owner all restorations agree on S because all use
the same completed current symbol, including zero at any undefined
position. They agree as polynomials since
`|S|>K`. Leave the offset W unchanged. Taking the union over S cannot
enlarge the earlier list.

For the affine family of words `h_b=W+Σ b_j r_j` a common agreement set
for the whole image gives a representative for W from `h_0` and for
each divided difference r_j by subtracting that representative from one
for `h_(e_j)`. The converse is linearity. This works for dependent
directions and an arbitrary committed W. `aggregate_deep_lane_mixes_v1`
checks equality of the group copies of MAIN's composition vector and
uses one copy. Both branches add W once in
`verify_deep_query_bindings_v1`. Thus each deficiency predicate is fixed
after `bind_both_v1` even though the verifier tests the identities later.

Controls include `mixed_native_quotients_and_every_composition_chunk_are_bound`,
`every_join_uses_authenticated_values_and_preserves_zero_endpoints`,
`each_union_equation_binds_every_source_and_accepts_zero_products`,
`arbitrary_fp4_lifting_matches_exact_coefficient_quotient` and
`all_plan_coordinates_endpoints_and_public_leaf_factors_precede_alphas`.
This step assumes the local polynomial degree census, transcript coupling
and exact bus implications. It does not prove those hypotheses.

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

#### Verifier correspondence for both terminal cosets

This step assumes canonical modular arithmetic, the partial-word lemma
below and the stated analytical agreement theorems. It establishes which
code, point order and weights the two verifiers actually test.

**Field and shifts.** In `transparent_stark.rs` write
`p=2^64−2^32+1` and `g=7`. The
factorization of `p−1` is `2^32·3·5·17·257·65537`, whose factors are prime
by trial division through 256. Modular powering gives `g^(p−1)=1`.
For the distinct primes r in order, the residues of `g^((p−1)/r)` are

```
18446744069414584320  18446744065119617025  1373043270956696022
16301593560560007290    995085315851368103  8478886009461009681
```

Subtracting one from each gives gcd one with p. Thus modulo *each* prime
divisor of p, g has order p−1. Such a divisor must be at least p. Hence p
is prime and g generates its multiplicative group. For any root w of
`X⁴−g`, Frobenius sends w to `w·g^((p−1)/4)`. This multiplier lies in the
base field with order four. The orbit has four distinct roots, giving
irreducibility and the extension size `s=p⁴`. For every h used here,
`goldilocks_primitive_root_v1(h)` returns `ω_h=g^((p−1)/2^h)`.
Thus `ω_h²=ω_(h−1)` and its half-turn is −1. The factor g in a query
point retains odd order component `2^32−1` after every power-of-two map
and multiplication by any two-power root. No such point or translate
lies on a native vanisher.

**One authenticated path.** Let `ℓ=22` or `16`, `R=ℓ−10`,
`n_i=2^(ℓ−i)`, `σ_i=g^(2^i)` and `x_i(k)=σ_i·ω_(ℓ−i)^k`.
The MAIN and CA verification paths in `stark/main_joint.rs` and
`accumulator_joint_verifier.rs` pass the same ordered query vector
*within each branch* to Merkle and DEEP verification. In `aggregate_stark.rs`
`hash_opened_query_leaves_v1` and `verify_fri_query_v1` both enter round
i at `j_i=j mod n_i`. The pair at `k=j_i mod (n_i/2)` is ordered by
`x_i(k),−x_i(k)`, exactly the order of `fri_tree_v1`. Selection by
`j_i<n_i/2` tests the symbol at `x_i(j_i)`. In either case
`x_i(j_i)²=x_(i+1)(k)`. Squaring root and shift and carrying k proves
the index invariant by induction. For canonical coefficient a, the
halving expression in `fri_fold_pair_with_inverse_x_fp4_v1` gives the
unique canonical b with `2b=a mod p`. Its input x is the low point
in either case. The resulting value is precisely `e+βo` above, also
when the selected symbol came from the high half.

For a fixed completed sequence of words define `C_i(k)` as the number of
original indices congruent to k modulo `n_i` surviving all checks through
the selected symbol in layer i. Start with `C_0=μ_0`. For each k, sum
`C_i(k)+C_i(k+n_i/2)` and retain the sum exactly when the next symbol
equals the fold. The two sets of original indices are disjoint and have
the same required folded value. Thus `μ_i=C_i/2^i` pointwise. At the
terminal layer the selected symbol is checked by direct indexing.
Any additional definedness or authentication failure can only decrease
the number of accepted indices. This argument also covers merged Merkle
openings.

**Terminal degree.** `verify_fri_commitments_v1` authenticates all 1,024
values t and invokes `ensure_fri_terminal_degree_fp4_v1` on that same
vector. Its inverse FFT uses `ω_10`, without an explicit coset unshift.
Indeed the bit-reversal loop in `goldilocks_fp4_fft_with_stage_v1` adds
one in reverse bit order. After permutation, the children of each width-h
block carry the transforms of its even and odd subsequences. For the
inverse transform the butterfly combines them at index k by sum and
difference after multiplying the odd term by `ω_10^(−1024k/h)`.
Induction from width one gives, after normalization,

```
c_d = (1/1024) sum_j t_j ω_10^(−jd).
```

Summing the finite geometric series over d gives
`t_j=sum_d c_d ω_10^(jd)`. The verifier requires every `c_d=0` for
`d≥144`. Therefore `T(X)=sum_(d<144) c_d σ_R^(−d) X^d` has
`T(x_R(j))=t_j` for all j. The missing unshift changes no zero
coefficient since `σ_R≠0`. The weighted terminal agreement with T equals
`sum_k C_R(k)/2^ℓ`, exactly the surviving fraction in the completed-word
game. This justifies using the submitted terminal itself in the invariant
for both R=12 and R=6.

The independent monomial control
`zk_x509_fri_terminal_cosets_keep_the_exact_degree_cutoff` evaluates
`1+cX^d` directly at both signs in every round, with d equal to K−1
and K. Both paths fold correctly. The final interpolation accepts only
the first. The integer certificate and shifts are checked by
`test_joint_terminal_coset_orders_and_squaring`. Other controls include
`goldilocks_fp4_is_an_irreducible_field_with_exact_arithmetic`,
`goldilocks_fp4_fft_coset_terminal_and_fold_are_exact`,
`zk_x509_weighted_paths_count_original_indices_at_both_terminal_depths`
and `noncanonical_fields_and_terminal_high_degree_reject`.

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
arbitrary adaptively chosen public statement.

#### Adaptive choice within a fixed set of public inputs

Fix a finite set of contexts before sampling the dynamic oracle. Each
specifies the statement, genesis, authenticated State and public AIR inputs.
Require equal 32-byte consensus context digests to imply identical verifier
relations within the set, including the endpoints, geometry and truth values.
Require the same bounds uniformly over the set. An adversary may choose
and interleave entries after seeing oracle answers.

Invert the full public digest at the X5B1 initial state. The third field
of `pre_aux_public_digest_v1` is the consensus context digest. A missing
required preimage cannot later become valid before Bad. Look up this digest
in the fixed set. There is at most one relevant relation, so the local event
is determined before drawing coins. Unknown entries cannot accept. For
downstream chains the absorbed full pre-auxiliary state determines the same
history by inversion. Check the CA digest and MAIN binding against that
entry at the required edges. Induct over the joins and forks as above. A
true entry needs no false-acceptance flag. There is no union over the set.

For at most V verifier submissions, including unsuccessful ones, give
the adversary each decision before its next choice. Stop a verification
at the first deviation that rules out acceptance, with the same rejection
decision. Charge extra oracle traffic exposed by a real implementation
against A. Each submission adds at most 26 starts and one verification
budget. With the same slot bound and `T ≤ 2^30 (A+V)`,

```
Pr[any false acceptance] ≤ min(A + 26V, T) ε
                         + [T(T−1) + d T(T+1)] / (2 · 2^384).
```

Use the single insertion order. Reusing a transcript reuses its flag.
A fresh response has the same conditional distribution given the past,
including decisions, since decisions are functions of already sampled
entries. For `1 ≤ A+V ≤ 2^64` divide by A+V for a work comparison. The
absolute bound remains separate. This experiment supplies no honest proofs.

In `credential_stark.rs::from_consensus_context_v1` the digest binds a
runtime statement digest and a checked nonzero genesis. In `engine.rs`,
`compile_zk_x509_consensus_public_inputs_v1` also reads retained CRL data.
The State checks in `privacy_state.rs` compare revision digests and epochs.
The controls `consensus_context_derivation_binds_statement_profile_intent_and_genesis`,
`consensus_public_sha_endpoints_follow_the_exact_retained_crl_record` and
`consensus_public_crl_timestamps_follow_the_exact_retained_record` exercise
both inputs. For unrestricted new statements, knowing a digest at the
first draw does not by itself identify a unique statement to the reduction.
Collision resistance alone supplies no online inverse. No fixed set is
imposed on the protocol. The following extension makes stronger
assumptions on the two public digest interfaces.

#### Adaptive statements and changing authoritative records

Here is a stronger **conditional** result. It dispenses with a predetermined
statement catalog and permits changes of authenticated State between calls,
even choices of future public record contents by authorized parties after
seeing earlier answers. It concerns falsity of the exact uncompressed AIR
relation above at the submitted inputs. Correct authentication, freshness,
authorization and the implication to credential semantics remain separate.
There is no honest-proof oracle. Keep the compiled profile and layout fixed.

**Additional public-input model.** Besides the 384-bit dynamic table H use
two independent classical tables with 256-bit answers. These are additional assumptions
on whole public interfaces. Their applicability to the concrete hashes
remains open.
Each invocation at the same input uses the same answer across all consumers.

* S is the BLAKE3 statement digest. By `iroha_data_model/src/privacy/`
  `statements.rs`, `ironwood_wire.rs` and `exact12_wire.rs`, the input is
  `iroha:privacy:statement:v1 || u64le(len(w)) || w` with w the canonical
  Norito frame for `PrivacyStatementV1::IrohaZkX509StarkP256V1`. Require a
  single interpretation of valid bytes for all verifier inputs, including
  the account serialization in `projection_air.rs::compile_invocations_v1`.
  The latter uses the very same S answer. Preassign the actual five
  reference-statement entries used by `stark/main_fixed_binding.rs`, one
  per disclosure count, before sampling any remaining entries. This preserves
  the pinned compiler inputs. No other setup dependence on fresh answers
  is allowed.
* C is `merkle.rs::hash_frame_v1` only for the domain
  `iroha.zk-x509.credential-consensus-context.v1` and two 32-byte fields
  (S output, genesis). The SHA-256 frame uses the fixed frame domain, u16
  domain length, domain, u16 field count and each u64 length followed by
  the field, all integers big endian. The argument does **not** replace
  SHA-256 compression in the AIR with a random table. In particular the
  CRL self-digest uses a distinct domain and is also a scheduled SHA call.
  Relating these two public oracle idealizations to concrete algorithms
  accessible to an adversary remains unproved.

Allow A adversary requests in total to all tables, including preprocessing
and any additional oracle traffic from State, application or signing
interfaces. Charge V verifier decisions as above. At most two new public
entries are needed per decision, for S and C. H lookahead uses lookup
only for these inputs. Write `W=A+V` for total work.

**Online binding.** At every first move start, before its first response,
invert H to the pre-auxiliary public frame. Look up the third public
field among C outputs and then the first C input field among S outputs. At the first missing public
entry mark its output as wanted in that table. No later insertion may
answer a wanted value before Bad. If present, replay the grammar, nonzero
genesis check and statement network equality in `credential_stark.rs`.
Also invert the fourth public field under `ca_public_digest_v1` and
check the root, schedule and root-SPKI channel. Its base plus twice the
disclosure count distinguishes even the five preassigned S entries.
Any malformed or incompatible history is permanently inadmissible before
Bad. An accepting proof supplies both public preimages through verifier
recomputation. By the H inversion argument it must use this registered
first move. Thus statements need not be disclosed by the adversary at any
particular time.

Extend Bad to fresh S or C outputs matching an earlier same-table output or a
previously wanted value. At most W names can be wanted, since an adversary H
request or one decision starts at most one new X5B1 move and expansions do
not start a new X5B1. There are at most `U ≤ 2W` fresh public entries.
Conditioning only on the past at each insertion adds at most

```
[U(U−1)/2 + U(5+W)] / 2^256 ≤ (4W²+10W) / 2^256
```

to the error. Reuse and arbitrary interleaving are allowed. A missing S
or C entry cannot be repaired before Bad. No bound here follows from a
collision-resistance assumption alone.

**Which relation remains selectable?** The State loader checks active
records, the exact CA head and governance lineages. In
`privacy_verifier.rs::verify_zk_x509_certificate_v1` the State/statement
comparison and nullifier check precede proof verification.
`privacy_state.rs::validate_privacy_zk_x509_statement_state_v1` checks the
namespace, three revision digest/epoch pairs, CA root/epoch, block and
presentation window, policy and disclosures. The raw engine verifier
assumes its caller has done this. By `engine.rs` and `verifier_profile.rs`
the only inputs to the AIR beyond the recovered statement, genesis and
fixed profile are the CRL number `n_crl` (u64) and four endpoints D (two
digests and two update times). Enlarge the game by allowing all choices
of these values for which the verifier's public plans are defined.
A different State admitting the same inputs does not change the AIR.
Keep all actual State checks on acceptance. This enlargement avoids
assuming an online inverse for the governance record digest.

Use the following common events regardless of whether a completion will
be true or false. The hypotheses on uncompressed buses, degree and
agreement must hold uniformly.

1. At move 1, for each candidate base pair passing the challenge-independent
   RFC profile-table equations there is at most one `n_crl`. In
   `rfc5280_stark.rs::compile_profile_byte_table_v1`, purpose 13 starts
   at an offset determined by the preceding patterns and the recovered
   statement. The physical `SemanticSource` start comes from constant
   family counts. `fixed_row` sets `FIX_REQUIRED_ACTIVE` for each pattern
   byte. `private_geometry_residues_v1` forces activity to one. The eight
   local profile-table equalities therefore force `BASE_B` to the total
   length and `BASE_VALUE` to each expected byte, even for zero lookup
   multiplicity. Distinct lengths already disagree on the first row.
   Equal-length encodings agree only for equal `n_crl`, since
   `encode_unsigned_integer_v1` writes the minimal unsigned magnitude
   with exactly the DER sign pad when needed, including a single zero
   magnitude for zero. This argument uses identities on the native
   domain and works for candidate polynomials over the extension field.
   If a number fails these equations it leaves an unconditional residue
   to handle at move 2. Otherwise apply the original move-1 events to
   the unique number of each pair. The bus factors and base folds do
   not use D. Those public equalities enter through MAIN quotients.
   There is no factor for the number of possible records here.
2. Allow a choice of D within the **discarded** MAIN history. Split the
   zero-charge lookahead at its first variable plan absorb and resume
   from the first subsequent challenge request with the complete plan
   recovered by inversion. Do not predict D from the start of this
   pass. In `stark/main_joint.rs::MainJointVerifierOraclesV1::new_v1`
   the entire first `MainKeyJoinPlanV1::derive_alphas_v1` precedes
   the joint auxiliary absorb and hence the active 2M vector.
   `main_public_sha_digests.rs::absorb_plan_v1` binds all eight coefficients
   per digest. Evaluation at the eight distinct fixed points recovers
   its big-endian u32 words injectively in Fp. In
   `main_public_crl_times.rs::absorb_plan_v1` the two admitted u64 times
   are bound in order. Require the same D for the active plan. Different
   plans thus give different 2M prefixes before Bad. The discarded draws
   have no flag. Each request starts at most one expansion, ending
   before another variable prover input. Speculating on different plans
   costs requests. The full-verification call count is unchanged. At 2M charge
   cancellation for **every** `n_crl`, including failed unconditional rows.
   The separate 2C event only uses the CA-local identities and
   `CaMainPrivateLinkPlanV1` constructed from the schedule and shared
   SHA coins, regardless of when D is chosen. All 108 cross quotients
   reside in MAIN.
3. Both histories now determine D. For move 3 take the union of
   nonzero-identity events over all `n_crl`. The z predicate and DEEP maps
   are the same for all `n_crl`. Key and Projection rows depend on the
   disclosure count, signature-scalar and calendar rows on fixed family
   counts. The only use of `n_crl` in live RFC fixed generation is purpose 13.
   Put J = 2^64. The combined cost at 2M, 2C and 3 is at most

   ```
   64 ((J+1)/s + J (B_MAIN+B_CA)/(s−E)) < 2^-161 .
   ```

   Indeed `s−E > 3·2^254` and
   `B_MAIN+B_CA+2 = 19,439,618 < 3·2^23`. The looser
   `s > 2^252` alone would not prove this comparison.
4. In `MainJointVerifierDeepV1::finish_v1` the chosen RFC fixed values
   enter the opened identity check. They do not enter the divided
   difference words, supplemental maps or FRI. For **any** false completion
   passing the opened identities without an earlier flag, both sides
   having correlated agreement would contradict move 3 for its own `n_crl`.
   Define the deficiency events directly on both vectors, independent
   of `n_crl`, and keep the original weighted tails. Only the implication
   from false acceptance to a flag needs the eventual choice. In particular,
   a pair satisfying the exact relation for one number cannot be used to
   discharge the nonzero-identity event for a different number.

The seven original allowances plus even an additional `2^-161` sum to
less than `2^-157`. The extra charge belongs to this enlarged experiment.
For `1 ≤ W ≤ 2^64`, the previous bound for V decisions plus the displayed
public-table term still gives less than `2^-128` **after division by W**
with `T ≤ 2^30 W` and `d ≤ 2^97`. Its absolute leading term is
`min(A+26V,T)·2^-157`, at most `26·2^-93` at the top budget. This
is a conditional classical proof. The concrete hashes, online State interfaces,
and quantum queries remain outside this result. The interleaved experiment
below additionally accounts for real proving calls.

Relevant controls include
`exact12_runtime_projection_preserves_original_wire_bytes_and_digest`,
`reference_statements_are_valid_and_cover_every_shape`,
`root_spki_channel_is_derived_only_from_public_disclosure_shape`,
`zk_x509_authoritative_roots_bind_exact_revisions_without_activation`,
`zk_x509_signed_crl_records_are_canonical_bound_and_fail_closed`,
`crl_number_profile_lookup_requires_the_exact_embedded_der_extent`,
`crl_number_bytes_are_forced_even_with_zero_lookup_multiplicity`,
`authoritative_public_digests_and_plan_coordinates_enter_transcript` and
`public_time_values_and_native_locations_are_transcript_bound`.
The extent control checks a producer lookup. The zero-multiplicity control
checks fixed rows and the local verifier equations across DER sign and
length boundaries, including zero and the largest u64. Neither establishes
the order of the discarded and active passes or the whole adaptive proof.

#### Interleaving real proving calls with verification

Keep the same three ideal interfaces and consider false acceptance of
the uncompressed relation. Give the
environment up to m calls to the *real* classical prover, including aborted
attempts. Permit arbitrary interleaving, feedback, chosen inputs, reused
nonces and release of intermediate results that are functions of the past.
Require a causal schedule. All participants' initial state and advice are
jointly independent of the fresh tables, with all preprocessing charged.
Subsequent choices may depend on all earlier observations. Every table
access, including private access by an honest process, goes through the
same interface. Neither programming nor a simulated proof oracle is
permitted. This extension establishes no privacy of concurrent proving.

A direct bound charges all prover requests to A. Run the classical participants
together, using their original private tapes and giving each its actual
view. The resulting oracle algorithm is already an admissible adversary
in the adaptive-statement game. In particular a witness can be given to
this algorithm as private advice if generated independently, or generated
online by it with all oracle work charged. No extraction, guessing of an
honest witness or independence of the honest and adversarial requests is
needed. Falsity of the exact relation is unchanged by giving this algorithm
extra information.

For a second accounting, require each prover attempt to have the exact
protocol schedule, including byte-identical replay. Put `W=A+V+m`, where
A now excludes these scheduled attempts and includes any extra interface
traffic or deviations. Under the byte-replay,
query inventory and start-recognition hypotheses above, set `T₀=2^35 W`.
Then

```
Pr[any false acceptance]
 ≤ min(A+26(V+m),T₀) ε
   + [T₀(T₀−1) + d T₀(T₀+1)] / (2 · 2^384)
   + (4W²+10W) / 2^256 + T₀ · 2^-369.
```

To see the start count, each attempt follows a prefix of one X5B1, two
active alpha passes, one joint point, two mixes, eighteen folds and two
query vectors. The discarded MAIN pass can start two uncharged expansions
around the variable plan. Repeated self-verification uses the same
inputs. At most one first move can mark a wanted public value per attempt.
Only the same S and C entries are used in addition to the five preassigned
entries. This follows from `engine.rs` preflight, `relation.rs` ownership,
`projection_air.rs` and the checked consensus binding for the same statement.
Charge other statements or retries separately. The proof couples starts
even if the transcript is never released, contains an aborted prover
prefix or is later submitted against different authenticated records.
In particular do **not** skip flags at honest starts merely because their
original inputs were true. The event defined for all later completions,
including alternative CRL numbers, is essential.

For counting only, compare to a run stopped if either branch of an honest
attempt needs more than `G=2^28` grinding trials. Before that stop each
scheduled attempt needs fewer than `2^29` distinct nongrinding H inputs,
using the call inventory above with *full* trees. A tree of N leaves has
`2N−1<2^23` hashes since N is at most `2^22`. This includes the entire
committed layer, and requires identical inputs on all cached, streamed,
reopened and self-verified rows. The two searches add at most `2G`.
Even reserving `2^29` further inputs for each of 32 expansions per attempt
covers incomplete expansions and fits `T₀` together with the previous
adversary and decision budgets. Use the bound up to the first Bad. The
union over wanted public entries is unchanged with the enlarged W.

A grinding family here consists of a complete scoped context and full
transcript seed with only the nonce coordinate varying. In
`transparent_stark.rs`, `first_nonce_in_ordered_parallel_chunks_v1` checks
chunks of 4,096, which divide G. Both `stark/main_aggregate.rs` and
`accumulator_joint_prover.rs` invoke `grind_nonce_v1` on the state before
nonce absorption, requiring 20 leading zero bits. At the *first H access
to any nonce* of a family, even an adversary prequery, all G responses
on nonce coordinates 0 through G−1 are independently uniform given the
past. The probability they all fail is
`(1−2^-20)^G ≤ exp(−256) < 2^-369`. Use the latent table to define this
event, without inserting any unrequested entries. Sum over the at most
T₀ possible first-access ranks before stopping. The first honest search
that would continue beyond G must belong to one of these events. This
handles adaptive selection of a seed and prior grinding observations,
without assuming that previously queried nonces are fresh on entry to
the prover. The comparison does not change the u64 search or award
soundness credit for grinding.

For `1 ≤ W ≤ 2^64` and `d ≤ 2^97` the displayed bound divided by W is
below `2^-128`. The dynamic collision term divided by W is below
`2^-152`, the public term below `2^-189`, and the remaining terms
at most `26·2^-157 + 2^-334`. This remains a work comparison. Associated
checks include `ordered_cpu_nonce_chunks_preserve_first_match_and_exact_exhaustion`,
`cached_grinding_finds_the_same_first_nonce_as_complete_hashing`,
`grinding_prefix_predicate_matches_complete_digest_for_every_supported_target`
and `grinding_scheduler_advances_chunks_and_is_identical_across_rayon_widths`.
They do not prove the coupling, the adaptive public interfaces or the
schedule hypotheses. The integer bounds, including the first-access
loss, are checked by `test_joint_interleaved_attempt_work_and_grinding`.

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

#### Extending the joint replies after the queries are known

Here is the conditional sampling argument in the order needed by the
simulator. Use the ideal private labels and fresh challenge tapes described
below. The revealing process is the simulator's internal construction of
the view. It grants no intermediate observations to a caller.

* For one original column let m be its number of base mask coefficients
  and let P be the product of the minimal polynomials of all orbits
  sampled so far for that column, of total degree d. Conditional on the
  native interpolant, replies fix the randomizer modulo P because the
  vanisher is invertible there. Its possible values are exactly
  `R₀ + P·S` for the canonical remainder R₀ and `deg S < m−d`.
  For a new orbit of degree e the value of S modulo its minimal polynomial
  has precisely `p^(m−d−e)` preimages per choice. Multiplication by P
  and the vanisher and addition of the known translate are bijections on
  this residue field. Thus each *new* orbit has the uniform conditional
  law even without knowing that translate. For a repeated orbit return
  the appropriate Frobenius conjugate. Keep one table per physical
  column across both relations, including CA values used in MAIN.
* For c chunks put `u=x^(K−137)` and write the change to chunk j at x as
  `Δ_j=u·t_j−t_(j−1)`, with `t_(−1)=t_(c−1)=0`. Given arbitrary
  changes to chunks 1 through c−1, solve backwards by
  `t_(j−1)=u·t_j−Δ_j`. The remaining change is forced by
  `Σ u^j Δ_j=0`. This gives a bijection including when u is zero.
  After k distinct points the boundary polynomials have exactly
  `s^((137−k)(c−1))` choices for any consistent replies. At the next
  distinct point through point 137, sample chunks 1 through c−1 uniformly
  and recover chunk zero from the recomposed quotient. This applies first
  at z and later for each query. It uses no independence between the
  MAIN and CA **sums**, which may depend on the same column values.
* Before those query vectors are chosen, fix all original and chunk
  polynomials for the purpose of the distributional argument. The largest
  honest original coefficient counts are `2^19+1816` and `2^12+2100`.
  Each is at most its K. Successful splitting in
  `composition_masking.rs::split_v1` bounds the unmasked chunk length
  by the stride. `blind_v1` writes at most index `K−1`. All honest
  divided differences therefore have degree at most K−2. Conditional on
  these inputs and the mixes, translating the `K−1` coefficients sampled
  by `build_fri_mask_oracles_v1` to the masked batch is bijective. Over
  both sides the map is a product of two translations even for correlated
  inputs. The pair of masked batches is independent of the unresolved
  original and chunk replies in this experiment.

Consequently after answering at z the simulator may sample the two
batches, run every fold and query draw, and only then extend the orbit
tables and the chunks. Conditional on the previous replies and batches,
the new public tapes used to select queries have no access to the
unresolved coordinates. This is the step that permits the two preceding
fiber counts to be used at adaptively determined positions. Subtraction
at the resulting positions determines exactly the offset entries needed
to open those leaves. It does not determine their unopened inputs.
The latter need the separate guessing argument below. Check
`fixed_profile_strides_preserve_degree_caps_and_quotient_capacity`,
`adjacent_masks_cancel_in_every_coefficient_with_distinct_private_randomness`
and `test_joint_conditional_boundary_extension_at_full_query_count`.
The last control checks the two full dimensions, successive interpolation
and recomposition on one concrete set of points in each base field.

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

The following checks apply to canonical field rows, including evaluations
off the native domain. Canonicality checks read the full slices and give
no extra algebraic term.

* In `io_constraint_residues_v1` the Boolean and packing loops read
  execution bits 6–13 only on the current row. The next base read is the
  sorted value. The five key runs and the selector in `main_key_joins.rs`
  read `EXEC_VALUE`, a different column.
* In the DER product loop the push and pop equations are
  `after − before (1+gate(factor−1))`. In each lane the two factors and
  gates use base values and the two before columns are in 0–7. Thus the
  eight rows of this residual vector restricted to columns 8–15 have
  identity linear part, even when a gate or factor vanishes. Transitions
  read next **before**. The final push/pop comparison is current only.
  The eight external DER links use input byte and node products.
* In `evaluate_ca_accumulator_local_residues_v1` the digest bits are
  current. The next base reads use index bits, current hash bytes and
  serialized I/O cells. The four first source and four first digest
  residues are `aux − active` at indices 0–3 and 100–103 of the auxiliary
  row. These also give an identity linear part. Only serialized SHA
  and root I/O products are read at next. The translated links use
  96–99, 116–119, 120–123 and 124–127. See the
  [full map](zk_x509_relation_coverage.md#deep-binding-of-the-original-columns).

The identity minors are independent of the fixed row and of all other
trace coordinates. Each local vanisher is nonzero on the corresponding
query coset, so division preserves rank. The shift and link exclusions
matter even though only current rows enter the trace leaves. Recheck
these reads whenever a local evaluator or link changes. For these columns retain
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

For a dedicated sequential source with no interleaving, rewinds, shared
state or externally visible failures, each attempt consumes at most

```
ceil((32 + 8·16·14,717,932)/64) = 29,435,865
```

64-byte blocks. Only the final block can have an unused tail. An adaptive
distinguisher can run the whole experiment with a fixed prefix of m times
this many blocks, returning them in order on demand. Input choice, health
checks, rejection sampling and early termination occur inside that
experiment. Thus a joint indistinguishability bound for the prefix, given
the observer's initial information and independent oracle, suffices for
the source term at the cost of the whole experiment. No union over
stopping times is needed. This theoretical reduction requires no storage
of the prefix. Marginal block tests cannot establish the joint hypothesis.
Check `nonce_consumes_exact_first_32_checked_bytes_before_disjoint_private_stream`,
`try_reservoir_is_partition_invariant_bounded_and_uses_only_fixed_blocks`
and `mask_only_replay_matches_retained_coefficients_entropy_and_independent_native_evaluation` for the consumption rules.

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
To see this without assuming the failure event is independent of the
nonce, fix an attempt and a later request number. In a comparison branch
always return the single failure symbol for that attempt and discard its
table. All subsequent fresh tapes are independent of the discarded one.
Under the history rule, the later request in this branch is independent
of that nonce. Whenever the simulated attempt fails, both branches agree
on the subsequent visible history and requests with the same future
tapes. The joint probability of failure and a later match is thus at most
`2^-256`. The decision whether the request preceded the call was made
before drawing its nonce. Splitting on that decision charges the pair
only once. This argument still requires a simulatable failure distribution.
Detailed errors, visible retries and side channels need separate accounting.
Pre-entropy failures need no table. Continue on independent simulated tables
past a conflict, without conditioning on prior misses.

Fix one potential attempt, role and position in advance. Assign zero
hit cost if unreleased or opened. In the uninterrupted simulation the
later transcript is generated from the simulated public view, fresh
table answers and the allowed inputs to later calls. Even granting the witnesses, it supplies no further data
about the hidden mask coordinates. Thus the single-position guess bounds
apply to every later request, averaged over that session's coins. Sum over
all positions, trees, attempts and request numbers. This yields the last
term without assuming that a position selected **after** seeing the coins
has the fixed-position bound.

**Adaptive selection of one hidden input.** The conservative last term
above can be tightened in the same experiment. For a fixed attempt, hidden
position and composition or offset role i, let P_i be the conditional
distribution of the recomposition or offset at that position. Use the
conditioning in the eight-coordinate argument, keeping the auxiliary
coordinates free. Write Δ_i for its largest point mass minus `1/s`, with
zero excess for a position already opened, an aborted attempt or an
unused attempt. For either role,

```
Δ_i² ≤ sum_v (P_i(v) − 1/s)² = sum_v P_i(v)² − 1/s,
E[Δ_i²] ≤ p^-8.
```

The expectation is over the **uninterrupted** ideal tapes. In particular,
use the collision estimate before selecting a proof for release. A
selection indicator can only decrease this nonnegative squared norm.
For the offset, the visible chunk values are jointly sampled on their
fibers before averaging over the independent mixes. The whole batch is
uniform independently of those values. For the composition, it suffices
to control the recomposition because each candidate chunk vector names a
single recomposed value. Different positions can use different auxiliary
coordinates and conditioning. No simultaneous interpolation at extra
points is needed.

For a fixed observer request number let I_i indicate that its public
frame targets this concealed position of a released proof. Count only
the first release per nonce, since repeated namespaces already incur a
separate charge. The nonce, family, role and index are unique in a typed
frame. Thus the indicators are disjoint, including across attempts.
Use the simulator's public history without conditioning on earlier hidden
misses. The same history determines each guess. A trace leaf or internal
node has pointwise guessing probability at most `1/s`. All roles together
therefore cost at most one `1/s` plus the following excess per request by
Cauchy–Schwarz on events and positions,

```
sum_i E[I_i Δ_i] ≤ sqrt(sum_i E[I_i²] · sum_i E[Δ_i²])
                 ≤ sqrt(2 m L) p^-4.
```

Only the two composition and offset roles contribute excess. The last
term in the serial bound can therefore be replaced by
`A (1 + sqrt(2 m L)) p^-4`. With `m=2^32, A=2^64, B=2^66` the explicit
terms together are below `2^-159` before the two unbounded costs.
This is a classical ideal-model estimate for the stated observation
interface. It does not quantify either unbounded cost.

**Overlapping calls with an atomic completion interface.** The serial
bound also covers overlapping invisible computations under the following
observation rules. After the replacements charged to `δrng` and `δobs`,
a start freezes its inputs, including its State snapshot. Before its
single completion event it discloses nothing about the computation.
The next start, observer request, cancellation or completion, including
its identity, is selected from permitted visible history and public
inputs independently of unrevealed work. Every attempt has an independent
private tape. Private computations read the same immutable random function.
There is no shared mutable cache, error, resource or scheduling signal
available to the observer. Retries count as new attempts.

First reorder the **real ideal-oracle execution**, before any programming.
Fix the entire random function and the independent tapes. Moving a
private computation to just before its completion changes neither its
frozen inputs nor any answer. By induction over visible events every
observer query and every scheduling decision is unchanged. Computations
cancelled or still pending at the end of observation can be omitted.
Thus at each completion the next frozen inputs are already selected and
its tape has the law of independent bytes given the earlier visible events.
Equivalently draw that tape at completion. Apply the serial theorem in
this order, counting observer requests during a computation as earlier
requests relative to its completion. This argument commutes reads of a
fixed function. It does not commute programming operations in a simulator.

The comparison can grant a wrapper the full proof on successful completion.
The wrapper retains that proof, reports a pending handle and later either
discards it or returns the same bytes under the public release check.
Any distinguisher on the wrapped output runs against the stronger atomic
interface by applying the same wrapper. In `holder/lifecycle.rs`,
`prove_with_rng` freezes the original statement and consumes the witness.
`ZkX509PendingCredentialProofV1::original` exposes the statement,
`Debug` is redacted, and `release` consumes the pending proof, rechecks
State, time and budgets and returns its unchanged bytes on success.
See `lifecycle_full_and_remaining_budgets_keep_the_original_signed_deadline`,
`lifecycle_rejects_chain_time_rollback_before_entropy_and_release` and
`lifecycle_merged_governance_supersedes_original_and_revocation_blocks_acquisition`.
The wrapper requires simulatable phase checks and status detail. In
particular actual first-to-finish order can depend on private work, even
if the observer sees no timestamps. Its simulation or cost still belongs
in `δobs`.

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
Unrestricted concurrency, quantum queries and concrete SHA3 remain open.

The current implementation gives specific reasons to retain this boundary.
In `rfc5280_stark.rs` the builder reserves space from the private node
count, sorts the active sibling records and reads the original node table
at indices determined by those records. Fixed-width commitments leave
these local operations observable to an observer with access to allocations
or memory addresses. A simulator that emits only proof bytes and a failure
symbol has no such interface. Proving a zero observation cost for that
observer would require a different implementation or a justified isolation
boundary. Hiding the final proof length alone cannot establish it.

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
| Move 4, `stark/main_joint.rs` and `accumulator_joint_verifier.rs` | `both_complete_deep_states_and_each_original_opening_precede_each_local_mix`, `main_batch_counts_active_weights_and_preserves_unused_squeezes`, `actual_ca_joint_fri_binds_every_original_supplemental_opening_and_paired_main_record` | Check the [ordered maps and unused draws](zk_x509_relation_coverage.md#deep-binding-of-the-original-columns) and the affine offset. Check the 36 values against both descriptors with `compact_ca_descriptor_pin_names_the_exact_dedicated_prover_and_verifier` and `compiled_profile_rejects_unjoined_signature_scalars`. |
| Weighted tails, `aggregate_stark.rs` and `profile.rs` | `joint_weighted_fri_bounds_cover_every_fold_and_explicit_terminal`, `zk_x509_weighted_paths_count_original_indices_at_both_terminal_depths`, `paired_fri_leaf_authenticates_both_values_and_context`, `streaming_fri_replay_rejects_material_and_query_substitution`, `noncanonical_fields_and_terminal_high_degree_reject` | Review the weighted theorem hypotheses and partial-word authentication with the [terminal correspondence](#verifier-correspondence-for-both-terminal-cosets). |
| Classical reduction, `transparent_stark.rs`, `privacy_outer_hash.rs` and Merkle owners | `sha3_fp4_sampler_rejects_whole_tuple_and_absorbs_all_accepted_bytes`, `sha3_query_sampler_uses_full_u64_rejection_space_and_checked_counter`, `scoped_x509_frames_match_independent_bytes_and_all_stream_owners`, `original_joint_capabilities_reject_foreign_nonce_and_swapped_families_before_mutation` | Audit parsing, roots, challenge starts, speculative work, shared prefixes and acceleration. Check the public digest assumptions and [adaptive record choices](#adaptive-statements-and-changing-authoritative-records). Resolve quantum and composition scope. |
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
bus counts, the RFC ordinal equation, SHA schedules and the supplemental
opening maps. They identified the
need to count conflicting leaf hashes before merging, to use a single
event per prefix across both forks, and to compare the count of CRL entry
nodes directly with the time census. The revised bounds and verifier
include these corrections. A separate engineering review of the pre-edit
sources at `ba47c243eee7ee7fdf25a14c9b691aafe41e4c80` (314-file manifest
`66c4f7946544d2bfce7b91884c54fdab93ddbbe6703941c17e444f19223c95d3`)
identified the CA fixed-selector omission and checked the conditional RFC
census, classical bounds, terminal domains and availability call paths.
The [candidate record](../docs/validation/maximum_x509_macos.md) distinguishes
the compiled inputs and measurements. Subsequent prover changes and the
new evaluator controls require independent review through the owner's
process. No V.4 approval follows from these engineering checks.
TODO(X.3) Complete the remaining checks above and the platform review.
This review does not establish the hypotheses for every allowed statement.
Retain the typed refusal until the construction and its correspondence
are established. A signature or resource receipt cannot replace them.
