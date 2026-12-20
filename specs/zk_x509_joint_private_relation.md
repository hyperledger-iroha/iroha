# X509 joint original-polynomial relation

This source contract describes the first-release MAIN/CA continuation in
`crates/iroha_core_privacy/src/privacy_engines/zk_x509`. The required nonce-scoped
framing needs current native controls, authentic profile fixtures and a complete
maximum proof with fresh verification. Earlier source12 evidence predates this
framing and failed time and literal address-space limits. Independent relation,
transcript and zero-knowledge qualification remain required; activation stays
unavailable. Current evidence is recorded in [the goal tracker](zk_first_release_goals.md).

The credential has no public intermediate terminal products. MAIN uses the local
SHA relation with 594 constraints and the local RFC relation with 2,145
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

The following argument is under independent review. It does not install a soundness certificate or establish the round-by-round/Fiat–Shamir lift. The activation pin remains zero.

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

For each domain, take agreement a>7/16 and pairwise intersection bound r=K/N=9/64. For L distinct complete vector configurations, any pair agrees on at most K points (choose one differing component). L=1 is trivial. For L>=2, the normalized incidence mean is at least L*a>=7/8, where the function mu^2−mu is increasing, so replacing the mean by its lower bound in the next inequality is valid. If s_x counts configurations agreeing with the oracle vector at x, Cauchy gives sum s_x(s_x−1) >= N*(L^2*a^2−L*a), whereas pairwise intersection gives <=L(L−1)K. Hence L <= (a−r)/(a^2−r). At a=7/16, r=9/64 this is76/13<6. Using eight per domain and64 pairs is conservative. This is a list of complete jointly agreeing vector configurations, not independent choices per column. If using only the coarser r<=1/7, the ratio is <=528/87≈6.07, still below eight; the '<6' statement specifically uses9/64.

For fixed base oracles, the projected base configurations also form such lists before bus challenges. For fixed base+aux oracles, their paired configurations form such lists before alphas. For fixed base+aux+composition+mask oracles, they form such lists before z. Taking Cartesian products of the two local lists gives at most 64 candidate pairs in each stage; it does not require the two query sets or their agreement sets to intersect. The common z imposes the cross identity on candidate polynomials, not on intersecting native domains. The lists here are the entire lists defined by the already committed oracle words, never chosen post-challenge extractions. Immediately after paired openings define Bad_MAIN and Bad_CA as the fixed predicates that the respective batch lacks correlated agreement. At every prefix, each local FRI theorem bounds Pr[joint acceptance AND Bad_i] by its local error. For CA, condition additionally on the completed MAIN transcript, which supplies no future CA verifier coins. Adding these two bounds neither conditions on eventual acceptance nor assumes independent acceptance events. Outside these bad events, the restoration/projection argument applies to both domains. Independent review found no contradiction in this fresh-coin interactive argument; it supplies no round-by-round or Fiat–Shamir lift.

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

For a fixed invalid paired configuration, an active independent alpha corresponding to a nonzero residue makes cancellation modulo V possible: for its active divisor d, the polynomial N*(V/d) is nonzero modulo V because d is square-free and divides the square-free V. Cancellation is possible for at most one field value after the other alphas are fixed. Union over at most 64 pairs gives 64/|F|. If that event does not occur, at least one cleared relation is nonzero. Its shared-z root event is bounded by 64*(B_MAIN+B_CA)/(|F|−E). No independence between the two relation checks is assumed. Using |F|>2^252, E<2^64, and64*(B_MAIN+B_CA)=1,244,135,424<2^31 gives alpha<2^-246 and point<2^-220; their sum is<2^-219.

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

TODO: complete the joint semantic coverage and round-by-round/Fiat–Shamir proofs.
The elementary factor argument does not establish either proof or authorize
consensus use; `JointSecurityReductionIncomplete` remains the enforced refusal.

## Error accounting

Base configuration selection can depend on later bus challenges, so apply the same factor 64 to the existing RFC/P256/SHA collision bounds. Keep each SHA term separate before exact dyadic addition: two memory terms<2^-172, the combined call/projection-list term<2^-200, one base-fold term<2^-165. Their sum is<2^-164; after the factor 64 it is<2^-158. RFC becomes164 bits and P256165 bits.

The actual complete fold schedules are MAIN twelve binary folds (sum24) and CA six (sum12). At rate>=1/8, 7/sqrt(rho)*sum(arities)<7*3*24=504<512. Therefore the existing loose FRI terms remain valid: MAIN first<2^-188, second<2^-220; CA combined<2^-199. The new joint<2^-219 term fits with the first two inside MAIN's existing<2^-187 allowance. The final seven exponents are [160,187,160,199,164,165,158]. Their exact dyadic sum is below 2^-157. A minimum-exponent-minus-log(number-of-terms) estimate would unnecessarily lose precision; the held checker performs checked integer addition instead.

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
extension point and at its next-row translate. The native profile is `e8688e55`.
The 50-byte account commitment changes only the Projection digest in field
33. The ownership challenge binds the wallet encoding directly and through
the public statement digest. All segmented transcripts absorb the profile,
including those for IO and DER. The proof format and resource bounds are
unchanged. Tests reject the old Projection digest from `694620f9` and the
29-field frame `82e3b93f`. The canonical form of every digest is the descriptor in
field 29 (`stark/main_fixed_binding.rs`). A census test matches each fixed
source the verifier evaluates to its field, and one changed cell in each
table moves the pin. Computing the digests takes about 8 s of CPU once per
process, mostly the five RFC 5280 compiles, and a transient 390 MB.

## Round-by-round state function and Fiat–Shamir lift

This section puts the candidate ledger above into round-by-round form and lifts
it to the random-oracle model. It is a derivation recorded for independent
review, not an accepted certificate. Its three dependencies are listed at the
end; the activation pin stays zero and `JointSecurityReductionIncomplete`
remains the production result.

### Rounds

The underlying public-coin protocol has four shared rounds and two FRI tails.
`verify_zk_x509_credential_subproofs_v1` replays exactly this order.

| Round | Prover messages bound first | Verifier coins | Binding owner |
|---|---|---|---|
| 1 | joined MAIN base root, CA base root | the eleven X5B1 challenge families, 272 nonzero Goldilocks lanes | `derive_zk_x509_credential_pre_aux_binding_v1` |
| 2 | MAIN auxiliary root, CA auxiliary root | every local and link composition coefficient of MAIN and of CA, uniform in Fp4 | `JointAuxiliaryBindingV1` |
| 3 | both local checkpoints, both composition roots, both FRI-mask roots | one point `z`, uniform on Fp4 minus the E excluded values | `JointOracleCheckpointsV1::derive_point_v1` |
| 4 | both local DEEP records, MAIN's 32 key, Projection and digest values, the 24 MAIN and 108 CA translated openings | MAIN's 11,724 and CA's 1,758 independent DEEP weights | `JointOriginalOpeningsV1::bind_both_v1` |
| M1–M12 | root of MAIN FRI layer `i-1` | one fold challenge, uniform in Fp4 | `absorb_fri_root_v1` |
| M13 | MAIN terminal root, grinding nonce | 136 distinct indices of the 2^22 domain | `query_indices_v1` |
| C1–C6 | root of CA FRI layer `i-1` | one fold challenge, uniform in Fp4 | `absorb_fri_root_v1` |
| C7 | CA terminal root, grinding nonce | 136 distinct indices of the 2^16 domain | `query_indices_v1` |

Rounds 1 and 3 draw from one joint hash chain. Rounds 2 and 4 draw MAIN's coins
from MAIN's chain and CA's from CA's, after both chains absorbed the same joint
digest of every message of that round. From M1 and C1 onward the two chains no
longer absorb each other. Every coin is the oracle's answer on a chain state;
a state determines its whole message prefix unless two oracle answers collide.

The order is pinned by `every_byte_of_every_public_profile_and_base_root_input_is_bound`,
`all_eleven_family_positions_are_order_bound`,
`joint_auxiliary_binding_preserves_both_original_roots_and_context`,
`shared_point_binds_every_oracle_and_both_complete_local_transcript_states`,
`both_complete_deep_states_and_each_original_opening_precede_each_local_mix` and
`actual_ca_joint_fri_binds_every_original_supplemental_opening_and_paired_main_record`.

### Exact relation and candidates

Call a statement false when no pair of base polynomial vectors, of degree below
K_MAIN and K_CA, satisfies the exact relation: every base-only constraint on its
rows, every key, digest, public-digest and public-time join, and every multiset
equality that an auxiliary product encodes, inside one adapter, between
adapters and between MAIN and CA. This is the algebraic statement only. Whether
it implies the native reference relation is the separate coverage obligation.

For oracle words committed so far, a candidate is a complete vector of
polynomials below the degree cap that agrees with all of them on one common set
of density above 7/16. The incidence bound above gives fewer than six candidates
per domain and at most 64 pairs. A candidate for a longer vector restricts to a
candidate for every prefix, so the pairs of a later round extend pairs of an
earlier round.

### State function

For a false statement the transcript starts doomed. It stays doomed after each
round unless the stated event occurs.

1. After round 1: some candidate base pair violates the exact relation and
   still admits auxiliary polynomials satisfying every auxiliary and link
   equation under the sampled lanes. This is the RFC, P256 and SHA collision
   event taken over all pairs: below 2^-164 + 2^-165 + 2^-158.
2. After round 2: for some candidate base-and-auxiliary pair the sampled
   coefficients cancel a nonzero residue modulo its vanishing polynomial. A
   pair whose nonzero residue lies in MAIN's local or link set needs MAIN's
   coefficients to cancel it, and one whose residue lies in CA's local set needs
   CA's: below 64/|F| < 2^-246 on either chain.
3. After round 3: for some candidate pair extended by composition chunks, the
   nonzero cleared relation vanishes at `z`: below 64(B_MAIN+B_CA)/(|F|-E) <
   2^-220.
4. After round 4, given the openings. If they equal the evaluations of some
   candidate pair, the verifier's own evaluation of the composition identity
   fails and the state stays doomed through every later round. Otherwise the
   restoration argument above shows that the DEEP-quotient vector of at least
   one domain has no correlated agreement above 7/16; the state leaves doomed
   only if that domain's batched function is nevertheless that close. Affine
   batching bounds this by the first commitment term: below 2^-188 for MAIN and
   2^-200 for CA.
5. In the tails each domain carries the state of batched FRI. The joint state
   is doomed while the identity check fails or either tail is doomed. A doomed
   tail leaves its state in a fold round with at most the first commitment term
   of its domain, and in its query round with probability below 2^-160, because
   136 distinct indices all land in a set of density at most
   sqrt(rho)(1 + 1/6) with rho <= 1/7.

A complete doomed transcript is rejected: the identity check fails, or a
doomed tail fails a fold, terminal or query check. Acceptance needs both tails.

The largest single-round term is round 1. The seven-term sum
[160,187,160,199,164,165,158] of the ledger bounds every round at once, so the
round-by-round error is below 2^-157. The second commitment term of the
interactive theorem is not needed here and stays in the sum as slack. Grinding
is not credited.

### Split tails

The event that moves a tail out of its doomed state depends only on the shared
prefix, that tail's own messages and the coin. All of them are encoded in the
chain state the coin is drawn from. The same holds for the per-chain events of
rounds 2 and 4. An oracle answer can therefore move the joint state out of
doomed only when it is lucky for the state function of its own chain, which has
probability below 2^-157 for each distinct state. No independence between the
two tails is used, and conditioning on a completed MAIN tail supplies no CA
coin.

### Random-oracle bound

With the hash functions modelled as random oracles with at least 256 output
bits and a classical adversary making at most Q queries, the BCS reduction
gives adaptive soundness error at most

```text
Q * 2^-157 + 3(Q^2 + 1) / 2^256
```

for one proof of one fixed false statement. Chain-state collisions among Q
answers of a 384-bit digest add at most Q^2 / 2^385 and fit the same slack.
Dividing by Q is the work-normalized form that
`checked_transparent_stark_work_security_v1(128, 157, 256, 64)` checks: both
halves are below 2^-129 for every Q up to 2^64.

### Dependencies and scope

1. The interactive mixed-domain ledger of the preceding sections: restoration,
   the degree census, the candidate bound and the copy normalization. An
   independent bounded review accepted it for source15; later source changes
   need a fresh applicability review.
2. Batched FRI. Block, Garreta, Katz, Thaler, Tiwari and Zając, *Fiat-Shamir
   Security of FRI and Related SNARKs*, ASIACRYPT 2023, Theorem 7 gives the
   round-by-round error `max{(m+1/2)^7 |L0|^2 / (3 rho^(3/2) |F|), (1-delta)^l}`
   and Corollary 5 the bound above. They are stated for a dyadic degree bound
   folded to a constant. This profile folds K = 9*2^16 coefficients over 2^22
   points twelve times, and 9*2^10 over 2^16 six times, to an explicit terminal
   of degree at most 143 over 2^10 points, with an affine mask offset. The
   proximity-gap statements behind the theorem hold for every Reed–Solomon
   rate, and `validate_affine_batched_fri_theorem2_v1` checks the same two
   terms for these parameters, but the theorem has not been re-derived or
   independently checked for them.
3. Commitments and framing. Joined roots, multiproof frontiers, retained cuts
   and salted leaves are treated as the Merkle commitments of the BCS
   transformation, and every transcript frame as injective and domain
   separated. The framing tests named above are the implementation
   correspondence; they are not a proof of it.

The bound is classical random-oracle soundness of the algebraic statement for
at most 2^64 queries. It does not cover the quantum random-oracle model,
several proofs sharing one nonce, concrete hash or entropy guarantees, the
coverage of the native reference relation, or zero knowledge.

TODO: obtain independent acceptance of dependencies 1–3, complete the coverage
and hiding arguments, and only then replace the refusal in
`require_consensus_security_v1`.
