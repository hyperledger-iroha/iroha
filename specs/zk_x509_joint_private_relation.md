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

With fixed-width account commitments, the compiled profile is
`e8688e55ba38b8d2f5f42f53eafc5db0add165fe8d3594d1100a26c2550db225`.
The ownership challenge binds the wallet encoding and the statement digest.
Of the 36 fields captured from both sets of compilers, only field 33 changed.
It commits to the Projection rows for all five disclosure counts. Restoring
that field alone reconstructs the rejected `694620f9` profile. The first
29 fields still give `82e3b93f`. The proof geometry and byte caps are unchanged.
Prior review and resource measurements remain specific to their original profiles.

## Round-by-round state function and Fiat–Shamir lift

The review target is X5S1, q136, with the fixed-width wallet commitment
in profile `e8688e55ba38b8d2f5f42f53eafc5db0add165fe8d3594d1100a26c2550db225`.
Field 33 changes the public reference table and the transcript context.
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
Here is the precise **conditional** lazy-sampling argument for one output
proof of the fixed false instance. Model the dynamic 48-byte hash by a
classical random oracle. Include grinding attempts. Hold the public 32-byte
profile and statement bindings fixed. Substitution of those inputs or
a break of the surrounding primitives is outside this game.

The following correspondence hypotheses are needed for this reduction.

* **Frames.** On the fixed schedule each use of a digest has unambiguous
  ordered predecessor bytes, including references inside serialized
  records. Every edge used to commit or advance a state carries the complete
  384-bit digest. Include both kinds of `TRANSCRIPT_ABSORB_DOMAIN_V1` input
  (message hash and accepted challenge digest). Parsing the predecessor,
  counter, label and role must uniquely recover the required transition.
  Each oracle request has at most d possible predecessor slots in the union
  of admissible parses. A malformed request that can later matter must
  still be counted. This needs a framing audit, including the cached
  implementations and labels used more than once.
* **Binding.** Given a table of earlier requests, walk the typed edges of
  each commitment to extract a partial word. The joined base/aux row order,
  level, position, paired low/high order, canonical multiproof and terminal
  reconstruction must coincide with this walk. A missing child cannot be
  opened later unless its digest is hit. Cuts are prover caches only.
* **Expansion.** A move has a unique initiating input given its bound
  ancestors. No additional prover choice intervenes in its scalar sequence,
  including any public descriptors between blocks. Distinct starts cannot
  share challenge inputs except by sharing the identical determining prefix
  or a hash accident. A valid start has a unique local flag determined from
  that prefix, including in the presence of a partially explored other tail.

The frame in `privacy_outer_hash.rs` has a fixed magic and 32-byte catalog,
four u16-length labels, three u64 coordinates, a u32 field count and
u64-length fields. Lengths and coordinates are big-endian. Parse the fixed
profile label with its exact 38-byte scope suffix. Walk the field bytes
according to their **expected use**. In particular the 110-byte X5B1 root
record contains full digests at offsets 11 and 62. The local binding also
carries the final joint challenge state. The auxiliary digest binds that
state and two roots. The point transcript takes six ordered checkpoint and
root fields. Each local point message includes the complete sampled state.
The shared openings digest includes both updated local states and the 132
values. An ordinary message step hashes the fields under `transcript-message`
and absorbs that digest with the old state, resetting the counter. An
accepted challenge absorbs its digest and increments the counter. Identical
absorb labels need the second digest's actual source role to distinguish
the two transitions.

Identical inputs may share table entries. For example a paired FRI leaf
binds the round while an internal node binds its role, level, index and
ordered children. Walk a shared node once **per expected use**. A leaf
for the wrong round or position is a hole there. The induction through
`verify_canonical_multiproof_v1` starts with consistent repeated leaf
indices. At each level the sibling is at `i XOR 1` or supplied by the
next frontier entry, ordered by the low bit of i. The parent at `i >> 1`
binds both bytestrings at level plus one. Duplicate parents reject. Exact
frontier consumption and a unique root at index zero finish the induction.
This permits shared paths at different depths without assuming a fresh
digest for each use.

Fix deterministic budgets A for adversary requests and T for distinct
dynamic table entries, **including** verifier calls and any speculative
continuations below. Stop before exceeding either budget. Apply the result
to an untruncated experiment only if the budgets cover every execution.
Do not condition on the realized number of queries.
Bad occurs if a fresh output equals an earlier output or a digest already
named in an earlier dependency slot for which the required preimage was
missing. Include a request's own slots to exclude self-reference. A union
bound on sequential uniform outputs gives

```
Pr[Bad] ≤ (T(T−1) + d T(T+1)) / (2 · 2^384).
```

Off Bad, a successful final replay can only use paths whose parents already
existed when referenced. Induct backwards from each start through the
state and message hashes. Every bound oracle is then fixed as a partial word,
since a missing leaf or internal node could not become openable. Earlier
commitment prefixes cannot merge. An arbitrary order of work on both tails
is allowed.

At the first request touching a field move's initial draw, **including a later
attempt number queried first**, privately evaluate its entire deterministic
sequence in a lazy table. Return only requested answers. Use the first
canonical accepted draw at each counter, absorbing the full accepted digest.
There are at most 16 field attempts. The rejected digests are absent from
the chain. They need not have been requested by the adversary. Discard
noncanonical transcript branches while keeping **all** oracle entries,
including rejected attempts. Return the same digest on every repeat query.

For MQ and CQ start **on insertion of the post-grinding seed**, even if the
grinding predicate has yet to be checked. Enlarge the game by ignoring
that predicate. Each domain derives its own seed, shared by all 136
Fisher–Yates offsets in that domain. The last index can be requested first.
Expand the entire vector immediately with
at most 256 attempts per offset, the actual carried counter and decreasing
range b. Reject raw values at or above `floor(2^64/b)b`. This gives exact
uniform offsets. Exhaustion rejects. Guessing any offset input before
the seed requires a hit on its seed slot.

If a necessary digest ancestor is missing, a valid future completion would
trigger Bad. A previously queried interior field input would require guessing a still
unknown state, absorbed digest or seed, or returning to an identical start.
In the latter case reuse the same flag. These implications depend on all
three hypotheses. Evaluate the fresh continuation with independent coins
up to the **first** bad event, charging the entire vector's flag under that
coupling. Do not condition a fresh coin on future absence of collisions.
A scalar-by-scalar lucky-event estimate after an adaptive prefix of one
vector would not be justified.

There are at most A adversary starts and 26 additional starts on final
verification. Consequently, with `epsilon = 2^-157`,

```
Pr[accept false] ≤ min(A+26,T) epsilon + Pr[Bad].
```

There is a loose slot bound independent of private payload lengths. Under
the full-digest frame hypothesis every predecessor occupies a contiguous
48-byte window. Count all windows, including overlapping ones and those
inside opaque fields. The prefix, coordinates and count fit in `2^19` bytes
by the four u16 label lengths. The count is u32 and each field has an
eight-byte length and at most `2^64−1` bytes. Consequently
`d ≤ 2^19 + (2^32−1)(8+2^64−1) < 2^97`, even before the checked
`usize` arithmetic in `PrivacyOuterFrameV1::new`. A longer request still
counts toward T and its output can still collide, but the request itself
cannot be any valid frame. This argument requires the same literal encoding
in the cached and paired paths. It would fail for a dependency split across
fields or encoded using a truncated digest.

For a **total** budget of `1 ≤ T ≤ 2^64`, the second term therefore fits
`3(T²+1)/2^256`. Dividing the whole expression by T gives less than
`2^-128`, the kind of work comparison in
`checked_transparent_stark_work_security_v1(128,157,256,64)`. At the top
budget the first absolute term can be `2^-93`. A bound on A alone cannot be
substituted for T.

For the adversary-only budget, stop simulated verification at any deviation
from the accepting schedule that cannot lead to success. Each adversary
request can initiate at most one full move expansion, ending at the next
prover choice. The following conservative inventory also covers a complete
final replay, under the schedule and role hypotheses.

| Dynamic calls | Upper bound and source |
|---|---|
| Field attempts and accepted absorbs | `17[2(49·65535+350)+2·272+1363+11728+108+1758+1+18]`. The registration encoding in `stark.rs` checks each constraint count as u16. Include discarded MAIN history and duplicate pre-auxiliary work. |
| Offset attempts | `2·136·256` in `transparent_stark.rs`. The verifier checks one proposed grinding nonce per side. |
| Merkle | `28·2^23`. Charge two sets of four private trees, 18 fold inputs and two terminals, each as a whole binary tree with at most `2^22` leaves. |
| Other frames | Allow `2^20` for ordinary message and state hashes, fixed metadata on the dynamic paths, descriptors, roots, seeds and grinding checks. In particular count both passes through the 192 terminal, 26 key and 24 union coefficients' plans, both local CA-link registrations, and the global coordinates. |

The sum is below `2^29`. Allowing another factor of two for the initiating
requests gives `T ≤ 2^30(A+1)`. For `1 ≤ A ≤ 2^64` and `d ≤ 2^97`,
`T ≤ 2^31 A`, so `Pr[Bad]/A < 2^-161` and the first term divided by A
is at most `27·2^-157`. The bound after division is increasing in A
for the substituted Bad term. Check it at the upper endpoint and the
first term at A=1. Audit the ordinary-frame allowance, malformed-input
cutoff, dependency encodings, cached and repeated inputs before using this work
comparison. No grinding gain is credited. The comparison supplies no
absolute 128-bit bound at the top budget, qROM, multi-proof or concrete
SHA3 theorem.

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
This bound still needs charges for any inconsistent programming or repeated
frames, differences in entropy and rejection sampling, and observer-visible
failures, retries and side channels. A concrete application must also
justify the independent coin experiment for these exact shared chains,
including challenge rejections. No bound on those remaining terms or
quantum hiding is asserted here.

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
| Move 4, `stark/main_joint.rs` and `accumulator_joint_verifier.rs` | `both_complete_deep_states_and_each_original_opening_precede_each_local_mix`, `main_batch_counts_active_weights_and_preserves_unused_squeezes`, `actual_ca_joint_fri_binds_every_original_supplemental_opening_and_paired_main_record` | Check both ordered opening maps, the unused draws and the affine offset. Resolve the stale `both-local-DEEP-plus-MAIN31-key` text in the hashed `ZK_X509_ACCUMULATOR_STARK_DESCRIPTOR_V1` against the 36 actual values and field 9. Changing the descriptor changes the profile. |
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

**TODO for [V.4](zk_delivery_plan.md#v4-independent-security-and-hardware-evidence).**
Request independent cryptographic findings for each row above and separate
platform findings for the maximum prover. Bind each finding to exact source
and local changes, compiled profile, artifact digest, attack or assumption,
and reproducer. The earlier bounded source15 review does not cover this
candidate. This is a local review request. Independent acceptance remains
outstanding. Retain the typed refusal until the actual construction and
correspondence are established. A signature or resource receipt cannot
replace them.
