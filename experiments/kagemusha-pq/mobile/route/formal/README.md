# Six-axis routing with two sequential batches

Run `./replay.sh` with Lean 4.30.0 on PATH. It reads `Gap.lean`,
`Roots.lean`, `Weights.lean` and `Cubic.lean` from [the gap model](../../gap/formal).
For staging, pass an explicit path to that directory. The script builds
with warnings as errors, runs `leanchecker` on every module and reports
the axioms of the main results.

## Private product and source wrapper

[Direct](Direct.lean) proves the coefficient identity for the product
T X G, the honest split, the degree bound 2n and the equivalence of the
two forms of the test. For an incorrect y the residual at coefficient n
equals the multilinear evaluation minus y. This holds for arbitrary
cubics L and R and arbitrary U, V of degree below n. With the vectors
fixed, at most 2n(2n−1) distinct ordered pairs can satisfy both tests.

[PairCount](PairCount.lean) checks the integer comparison for n = 2²⁰
and Goldilocks order p. Each factor of G is nonzero as a polynomial.
At most n−1 points are roots. Excluding the base field leaves at least
m = p² − p − (n−1) candidates. For the second draw at least m−2
remain after excluding the first point and its conjugate. The resulting
fraction is below 2⁻²¹⁴ for independent uniform draws subject to those
restrictions. This concerns one fixed residual in an interactive
experiment. It assigns no security level to the hash transcript or the
recursive system.

[DirectMask](DirectMask.lean) gives two separate conclusions at a fixed
admissible pair. For fixed unmasked values, the map from the eight
independent uniform base words to the four masked U and V evaluations
is bijective. For fixed y and fixed R, every adjusted target pair has
exactly one preimage L. Thus there are p⁴ preimages per adjusted pair
when both pads vary. These are marginal statements. Simultaneous
disclosure, conditioning on the seals and sampling points as functions
of those seals all fall outside these conclusions.

## Compact support, direct split and packed evaluations

[Support](Support.lean) checks the 92 label positions, 44 anchor
corrections, 18-word block, both physical anchor addresses and the
occupied + 456 width. Given correct ordinary-slot ranks, disjoint
placement and a zero omitted suffix, `complete` establishes the
reconstruction and the transpose for arbitrary weights. The starting
class count comes from the Rust layout.

[Ranges](Ranges.lean) proves the inverse rank map under that layout,
identifies the actual scatter plus offsets and pads with the prefix
and seven fixed runs, and inverts the two anchor corrections. The
Rust builder also checks the equality of the two sets at every
physical index for the converged plan.

[MiddleFold](MiddleFold.lean) proves the division-free merge of two
halves and the support bounds. At length m the low polynomial has
support below m and the high polynomial below m − 1. The induction
matches the forward coefficient vector with the reversed weight vector
and preserves the middle coefficient. The two cubics enter only at
the end. [MiddleUnique](MiddleUnique.lean) uses the polynomial root
bound to prove coefficientwise agreement of the two honest constructions
when n = 2ᵏ > 4 and 2n distinct field elements exist. Both honest
identities hold at every point. For an arbitrary fixed candidate with
both supports below n, `direct_unique` requires agreement at 2n + 1
distinct points. The sampled evaluations alone do not meet that premise.

[CubicMap](CubicMap.lean) proves the four-coefficient shift, the
four-column multiplication map and one binary merge at any root of
the common quartic. The merge assumes both child identities. The
coefficient result above uses the separate polynomial argument.

[PackedClaim](PackedClaim.lean) proves linearity, evaluation through
the common remainders and exact equality between a weighted stream of
3n + 8 terms and the three equations. `parents` keeps both parent
checks independent. It assumes the specified embeddings, weights
and vector lengths. The arithmetic results do not certify the Rust
multiplication tables, witness assignment, active flags, hiding or
knowledge of any commitment preimage.

## Three points and one combined masked side

[Quartic](Quartic.lean) embeds both tests in the affine family
τ = u + λ(v − u). It assumes distinct endpoints and an embedding
of their coefficient field in K. If the pivot is wrong, or at least
one endpoint fails, the fixed residual is nonzero. At most 2n
distinct choices of λ pass the extra test. The affine map is a
bijection outside E. The count for the restricted sample after the
rank guard is given below.

[Blocks](Blocks.lean) proves that little-endian subset products in
two groups of ten give the weights τ^j. Contracting [L − U, R − V,
X, 0] along the two remaining axes τ^(n+1) and τG(τ) gives the
left side of the test with the pads moved across the equality.
[Common](Common.lean) models the reverse fold modulo the product
of the two linear factors and the quadratic for τ. It preserves
each evaluation and gives the division identity. Uniqueness of a
cubic uses the fourth root from conjugation. This requires the
individual evaluations of **each** vector. Three combined scalar
identities alone do not imply these premises. [The circuit](../orbit.rs)
uses the tower Z² = ω and the native order 1, Z, Z², Z³. The field
and conjugation laws are hypotheses of the model.

[QuarticMask](QuarticMask.lean) models four conjugates, with the
second iterate fixing the quadratic subfield. Evaluating a cubic
at a fixed τ of degree four gives a bijection from four base words
to K. The inverse sums conjugates of the interpolating coefficients.
This and the two-point lemma give separate distributions. The same
eight pads occur in both calculations.

[JointMask](JointMask.lean) instead considers one **combined** side
U(t) + t^(n+1)V(t) at all three points at once. It reduces the cubic
Horner formulas to the eight columns used in [joint.rs](../joint.rs).
For base-linear coordinate projections and a matrix with a checked
two-sided inverse, each vector of eight output coordinates has
exactly one preimage. This holds for fixed unmasked data. It also
holds separately for the adjusted targets. No such conclusion is
drawn for simultaneous disclosure or for all individual U,V values.
The proof assumes both inverse products as checked natively. It
does not certify the Rust determinant implementation or transfer the
count to a transcript conditioned on the seals.

To bound the number of rejected points, fix admissible u and v.
For a singular matrix a nonzero pair of cubics L,R satisfies
L(t) + t^(n+1)R(t) = 0 at u, v and τ. The endpoint interpolation
lemma gives a unique L for any fixed R. Thus R is nonzero and we
can scale it to be monic. The possible R number p³+p²+p+1. Each
determines a nonzero polynomial of degree at most n+4 since the
supports are disjoint. Put B = (p³+p²+p+1)(n+4) and
D = p⁴ − p² − (n−1). At most B points outside E fail the rank
guard. D accounts for possible zeroes of G.

[RankBudget](RankBudget.lean) proves the count and integer inequalities
given this normalized cover, the partition of the population, distinct
roots in each list, and the degree and nonzero hypotheses for G and the
fixed residual. Under a uniform draw outside E with G nonzero, the
additional rejection probability is at most B/D < 2⁻⁴³. Conditional
on both guards the residual bound is 2n/(D−B) < 2⁻²³⁴. The first ratio
concerns honest rejection. The second concerns a fixed polynomial
in an ideal experiment. Neither gives a Fiat–Shamir or recursive
soundness claim. No implementation retries a rejected draw here.

## Individual evaluations

[BlockMask](BlockMask.lean) relates the 18 base words to P, H and δ.
It proves that nonzero successive pivots suffice for a unique solution
using the same row order and no row swaps. It uses faithful quadratic
and quartic coordinates. [BlockContribution](BlockContribution.lean)
checks the high quotient of the shifted polynomial product. At the
chosen alignment the weight at s+j factors into the upper weight and
the low five-bit basis weight at j.

[IndependentMask](IndependentMask.lean) combines the 18-word block
and eight cubic pads. Fix the challenges, all remaining inputs and
the listed affine contributions. Suppose all 18 pivots are nonzero,
the 8 by 8 combined-pad matrix has a checked two-sided inverse and
the three shift and upper weight factors are nonzero. Each δ and
nine evaluations X, U and V at u, v and τ then has exactly one
preimage. Recover P from X. The combined equation determines both
cubics, so the high quotient gives H and the first matrix recovers
the 18 block words.

[BlockFold](BlockFold.lean) assumes zero public weights throughout
the 32-word block. It checks that the first five pair messages are
unchanged, then the contribution to the folded vector has only one
possibly nonzero coordinate δ. Subsequent pair messages are identical
for equal δ and common challenges. [DetachedMask](DetachedMask.lean)
allows the subsequent sample, fixed contributions and rejection to
depend arbitrarily on δ with all other inputs fixed. If the hypotheses
hold on each accepted δ then the map is bijective on the accepted
subsets. The result permits an empty subset and gives no lower bound
on acceptance. The model fixes both seals independently of the 26
mask words. It does not cover hashing those words, prove a commitment
opening, or justify disclosure of any evaluation.

[FixedCubics](FixedCubics.lean) fixes the two cubics before selecting
the challenges. In particular the source wrapper may depend on these
fixed words. At any accepted δ, the 18 mask words in its fiber are
in bijection with the 16 base coordinates of X and V. The other eight
coordinates of U are forced. A protocol that exposes any further data
dependent on the mask words needs its own hiding argument.

[BlockBudget](BlockBudget.lean) counts additional quartic rejections.
Fix the earlier challenges and a prefix admitting a successful quartic
draw. Each base coordinate on K is a linear combination of the four
Frobenius powers, so a monomial of degree d contributes degree at most
d p³ in τ. In a leading minor of order k only rows 5–8 and 13–16
depend on τ. They have exponents at most 17 and 16 respectively.
Multiplying all 18 leading minors gives degree at most 1,138 p³. Its
nonzero value at a successful draw makes it a nonzero polynomial.
Given these polynomial, degree and coverage hypotheses, the extra
rejections cost less than 2⁻⁵³ of the previous accepted population.
The conditional fixed-residual ratio stays below 2⁻²³⁴. This does
not bound how often earlier draws give a prefix with no admissible τ.

## Hiding the digests

For the [two vector commitments](../hiding.rs) let p be the Goldilocks
order. Compare the real pad A + TₛB to a uniform independent element
of F⁸, preserving the joint law of Y and s. For two different inputs
(A,B), matching B rules out a collision. Otherwise let j be the last
nonzero coordinate of the B difference. Equation i fixes seed word
s[i+j] given the preceding words. Exactly 12 seed words remain free,
giving collision probability p⁻⁸. All counts assume uniform independent
coins, conditional on successful bounded sampling.

[Injection](Injection.lean) and [Triangular](Triangular.lean)
prove the seed count. [Count](Count.lean), [Average](Average.lean) and
[Goldilocks](Goldilocks.lean) derive the classical total variation bound.
`Hider.mask_distance` combines them assuming field laws and complete
finite enumerations with the stated cardinalities. For one seal the distance is at most ½√(2³⁸⁴/p¹³) < 2⁻²²⁴.
[Publish](Publish.lean) proves the bound after translating by any fixed
digest and applying an arbitrary deterministic publication function.
The reference retains the tag and seed, replacing the ciphertext by
an independent uniform field vector. It gives the same reference law for
all fixed digests. The distance between any two resulting seal
distributions is therefore below 2⁻²²³.
[JointSeals](JointSeals.lean) bounds two successive integer probability
tables, assuming common denominators, fresh conditional laws and the
single-publication bound at every first output. This permits a sequential hybrid
even for a digest chosen from the earlier view. The sum of the two
bounds is below 2⁻²²³ **before** conditioning on any transcript-dependent
acceptance. This is a bound on replacing the two hidden digest masks.
It does not assume a uniform SHA output. It excludes publication of
coins, openings or other data computed directly from those coins.

For two parents, `two_parents` applies the same argument to two
pairs of seals. The conditional bound on the second pair must hold
given each first pair. The distance to the joint reference is then
below 2⁻²²². This requires fresh coins for every new commitment.
Reusing a previously fixed seal is deterministic and supplies no new
independent draw.

The lemma `condition` accounts for a common accept event. Write n
for each total mass and a, b for the positive accepted masses of
the real and reference distributions. Splitting the absolute deviation
over accepted and rejected outcomes bounds the distance between
the conditional laws by n/b times the original distance. Thus
`accepted_pairs` gives a bound below 2⁻²²¹ **if** the reference
acceptance probability is at least one half. The proof neither
establishes that probability for this wallet nor models the leakage
of retries or the rest of a recursive proof.

In this ideal replacement the two compressed seals can be sampled
without the vector digests. With the cubics and other inputs fixed
the first five point draws are then independent of the new block.
Later choices may depend on its δ. The fixed-cubic theorem applies
under its stated correspondence and guard hypotheses. The counting
lemmas do not prove a simulation of the whole payment, binding in
the quantum setting, recursive composition or opening soundness.

## The compact scalar query

[LowRank](LowRank.lean) proves the evaluation of the strict high
quotient as a weighted sum using reversed prefixes. It proves the
rank-four decomposition across every binary split for one K-linear
combination on the physical matrix and gives the recurrence at a
block boundary. It permits zero coordinates and needs no division.

[PackedImage](PackedImage.lean) uses the pivot and three pairs of
evaluations. For one fixed source, offsets, points and claimed packet,
either the degree-six scalar identities agree everywhere or there
are at most six distinct agreeing scalars. Under agreement at seven
distinct scalars the two free masked cubics have the claimed values.
The public equations uniquely determine the remaining cubic. The
proof identifies it with the actual masked low split. Distinct
packets compared this way may use different sets of seven scalars.

[OffsetQuery](OffsetQuery.lean) proves equivalence to one public
functional per scalar on the physical input and 29 base words.
It checks the order of both limbs, transposes the Toeplitz map,
bounds the accessed indices and proves linearity for a fixed seed.
[Support](Support.lean) supplies the separate conditional transpose
from physical to compact coordinates. Neither proof verifies the
Rust implementation. Seven prover-side evaluations and a public
description of their weights do not prove the existence of an
opening, a commitment to that vector or an authenticated degree bound.

[Recover](Recover.lean) checks restoration from the line through the
two endpoints and the quotient at the tower point. It proves the
three denominators are nonzero when the endpoints differ and the
tower point has nonzero high limb. This concerns the algebra of the
slot for any supplied shift. In the circuit the shift comes from
the frame and restored public words.

[Share](Share.lean) uses additivity in the 29 offset words. It proves
the two orders of translation agree, public reconstruction inverts
the public part, and the original and reconstructed triples have the
same residual even when it is nonzero. The three-site check determines
the third translated cubic under the interpolation hypotheses. For
each scalar, subtracting the known 29-word contribution gives exactly
the original query on the source and private offsets. The bridge
assumes that one source and one offset vector are used throughout.

[ArityBound](ArityBound.lean) counts a specific sumcheck encoding on
this 494,140-word input. On an axis of size a the product of two
interpolants reserves slots through degree 2(a−1). Omit one slot
using the previous claim. Since a ≤ 2^(a−1), a product of axis
sizes above 2¹⁸ requires a sum of at least 19 for a−1. Nineteen
binary axes attain the minimum of 38 elements. They cost 304, 608
or 1,216 bytes at fixed widths of 8, 16 or 32 bytes, before a terminal
opening, commitments or framing. This excludes the two extension
encodings under 306 bytes. It says nothing about other encodings
or the security of any of these choices.

On the physical table there are 2²⁰ coordinates. The same argument
now requires 40 elements, or at least 320, 640 and 1,280 bytes at
the three widths. This exceeds 306 bytes even at the smallest width.

For the combined stack, even the 3 × 2²⁰ live positions exceed 2²¹.
This encoding takes at least 44 elements, or 352, 704 and 1,408 bytes,
without the final opening. These counts include no security estimate.

### Removing factors from the public weights

Consider a fixed transcript that groups the 22 bits in any order.
For g bits use k = 2^g interpolation nodes and strip a public factor
of degree d from every suffix polynomial in that round. After omitting
one coefficient, reserve 2(k−1)−d elements. Even a factor of degree
k−1 is allowed if all remaining public polynomials are scalar multiples
of the same polynomial. This gives a test on the original table. Fix
all earlier variables at interpolation nodes. Every two-by-two face
crossing the current and later bits then has determinant zero.

[AxisFaces](AxisFaces.lean) certifies 189 of 190 pairs of physical
index bits at the measured cutoff. The pair (0,2) is excluded. For
each certified pair a face of the early block
has exactly one nonzero diagonal product of the layout **slopes**
(the coefficients of η). This uses t ≠ 0 and includes the low pad
correction. [FaceRank](FaceRank.lean) proves that for arbitrary fixed
original weights the determinant in η has degree two with nonzero
leading coefficient. At most two distinct η can annul this face.
Thus no identity valid across all η and earlier interpolation nodes
can remove the whole public degree if a certified pair crosses
the cut. The argument gives no such restriction for a cut whose
only crossing pair is (0,2).

[FactorCost](FactorCost.lean) formalizes that specialization requirement
for a full discount. With its certified-pair hypothesis, every
earlier index round costs at least k ≥ 2g elements. The last index round can save one. Even with selector-only
rounds free this costs at least 39 elements. With both selectors counted
it costs at least 41. The eight-byte versions take 312 and 328 bytes
before a terminal proof. The result is specific to the fixed message
layout, measured cutoff and the stated specialization rule. It does
not cover adaptive lengths, another basis that mixes axes, other
transcripts, or proofs using different commitments.

## From a sealed table to a weighted claim

[Panel](Panel.lean) proves that inserting the private offsets and
pads into a vacant block and replacing its weights preserves the
desired inner product. [PanelSupport](PanelSupport.lean) supplies
vacancy for the scatter with its anchor corrections, assuming the
support bounds. In this early equation the pads have zero weight.
The combined equation below assigns both pads their late weights.

[Branch](Branch.lean) proves the power and high-part recurrences on
the Boolean cube and their multilinear extension at arbitrary field
coordinates. [Merged](Merged.lean) proves that the selected fixed state
can be subtracted before the final six steps, so both contributions
share one low scan. Its compact form assumes the specified head
weights. These statements concern the equations implemented in
[functional.rs](../functional.rs). They do not certify Rust compilation.

[Scalar](Scalar.lean) bounds the set of passing scalars for a fixed
incorrect claim. [PanelQuery](PanelQuery.lean) identifies the physical
inner product with the offset functional and carries that bound through
the packing. For two fixed parents, if either is wrong, all jointly
passing pairs lie in a set of at most six values in the corresponding
coordinate. Under a uniform marginal on that coordinate the probability
is at most 6/p⁴, below 2⁻²⁵³. There is no product of error probabilities
here. This bound assumes the private equality is actually verified.
It does not establish that the source preimage is fixed or known,
that the transcript samples an independent field element, or that
adaptive recursive composition is sound in the quantum random oracle
model.

[Transpose](Transpose.lean) checks the two updated offset weights,
the public correction and direct target, and both negative pad terms.
The per-site split follows under the individual consistency hypotheses.
[Stack](Stack.lean) proves the 64-position correction, the joint
contraction and the 22-coordinate multilinear evaluation, using a
separate geometric sum for the two late blocks. The second block
contributes zero regardless of its contents.

[Late](Late.lean) treats the combined equality as E(ρ) + σ L(ρ) = 0.
For fixed inputs with a wrong early claim or a wrong late value, at
most six ρ permit every σ. For every other ρ at most one σ works.
The number of accepting pairs divided by the size of the whole pair
space is at most 7/p⁴, below 2⁻²⁵³. Joint acceptance requires passage
in each slot, including any incorrect one. Applying that bound requires
a uniform pair in the incorrect slot. These lemmas do not infer a
uniform pair from a hash transcript or authenticate a private vector.
Three evaluations do not by themselves determine a long polynomial.

[Interval](Interval.lean) proves the ascending prefix recurrence, the
equivalent descending reader and the complement of the eight allowed
regions. It derives the extra multilinear weight and the corresponding
inner product, including the two endpoints. [LayoutTest](LayoutTest.lean)
identifies the coefficients of the layout polynomial with the forbidden
source words, the last V entry and the difference between the first U
entry and the first pad word. [Scoped](Scoped.lean) relates the physical
mask to these equations.

For fixed inputs, the combined equality adds η Z(t) to the earlier
residual. If the layout is wrong, R is nonzero of degree at most n+1.
At each of at most n+1 roots any η may pass. Else at most one η passes.
For independent uniform draws within a slot the fraction is at most
(n+2)/p⁴, below 2⁻²³⁵ for n = 2²⁰. When the layout is correct the earlier
7/p⁴ bound applies to incorrect component claims. Joint acceptance
implies passage in each slot. It suffices to have the stated four-scalar
marginal in one fixed incorrect slot. These counts assume a genuine
check of the private sum over the same inputs. No theorem here turns
the public weight computation into that check.

[Compose](Compose.lean) connects component agreement to the full
product residual. With the source, pivot, multilinear weights, pads
and late vectors fixed across all sites, a coefficient mismatch
gives a nonzero polynomial of degree at most 2n. Either all three
sites lie in a fixed set of at most 2n roots or the scalar exception
bound applies to that instance. The endpoint count is below 2⁻²¹⁴
as a fraction of the explicit pair denominator above. It requires
distinct admissible endpoints and the same residual across the
counted choices. This does not assign that probability to a hash
transcript or a prover choosing its own inputs adaptively.

[DegreeEnds](DegreeEnds.lean) sharpens that degree calculation when
the layout check holds. The constant and degree-2n coefficients of the
residual are L₀−U₀ and −Vₙ₋₁. Both vanish. Removing the leading zero
and dividing by the indeterminate leaves degree at most 2n−2. A fixed
nonzero residual therefore has at most 2,097,150 distinct nonzero
roots. This conclusion requires the endpoints themselves, not just a
single passing sample of the combined equation.

## Single-point reduction

[StackDiagonal](StackDiagonal.lean) proves the middle coefficient,
degree, split and single evaluation identity in an arbitrary field.
The three products are summed before splitting. For a fixed false
target and two fixed n-word halves, the residual polynomial has at
most 2n roots. Requiring Qₙ₋₁ = 0 lowers the bound to 2n−1.
If P₀ = 0 the origin always passes and there are at most 2n−2
nonzero roots. The implementation includes the origin in the draw.

[NttDiagonal](NttDiagonal.lean) relates the recursive radix-two
transforms to that polynomial, including the chunk reversal, inverse
twiddle, normalization, slices and independent Horner check.
[DiagonalProfile](DiagonalProfile.lean) checks modular powers of the
Goldilocks generator and the scale for 2²¹ entries. Its arithmetic
uses the numerical root 6553637399136210105. Connecting the field
model to optimized Rust operations and parallel schedules still relies
on the implementation.

[Homogeneous](Homogeneous.lean) proves that branch weights (z^(2^i),1)
evaluate reversed coefficients. It covers the fixed-path subtraction,
64-word panel, three lanes, seven intervals and two endpoint adjustments.
The reader and circuit prefix sums agree without division. The panel
theorem assumes the specified head, tail and pad layout.

[JointDiagonal](JointDiagonal.lean) connects the three live blocks to
the earlier layout check. It assumes the base dot identity, support
mask, fixed sources and packet, actual evaluations and public checks.
Let q = p⁴ and d = 2n−1. After four uniform draws the prover may select
arbitrary halves before the final uniform draw. The first test admits
at most (n+2)q³ tuples for a bad claim. Even allowing all q final draws
on those tuples and d elsewhere, the acceptance fraction is at most

```text
[q⁴ d + (n+2) q³ (q−d)] / q⁵ < 2⁻²³⁴.
```

With two parents either bad claim suffices. Both pairs of halves may
depend on all eight first draws and must precede both final draws.
The numerator and denominator each acquire a factor q⁵. The same
strict inequality holds with d = 2n if the last coefficient of Q is
unrestricted. The model does not establish commitment authentication,
the law of the real transcript, Fiat–Shamir soundness or recursion.

## Masked packet

[Image](Image.lean) checks multiplication by the challenge weights
in the quotient algebra, preservation of the residual at the three
points, and unique recovery of the third cubic from the free pair
under the public equation. For fixed offsets and pads it proves
cancellation of the translation. This last fact assumes the same
offsets for both openings. It does not bind them to a vector digest.

[IdealShare](IdealShare.lean) handles the packet with the private
offsets inside the source digest. After replacing both compressed
seals, fix the seed, public shifts, underlying free values and 13
private tail words before drawing the 16 independent uniform head
words. The response is an affine translation of those heads with a
unique inverse. This needs no uniformity of the seed or public shifts.
The exact histogram identity extends to a second state selected by
the first published response. Further computation must see those
heads only through the responses and use the common continuation.
Under the assumed seal laws, publication identities and independence
conditions, the four-seal distance stays below 2⁻²²². After a common
acceptance event of reference probability at least one half, it is
below 2⁻²²¹. These hypotheses have not been verified for the wallet.
The result excludes arbitrary retries, extra opening messages and
end-to-end simulation.

The following counts also study a distinct conditional model with
direct dependence of the wrapper on the offset words. Its additional
prefix argument is unnecessary for the translation after seal
replacement above.

[Triangular](Triangular.lean) and [MaskedView](MaskedView.lean)
handle 16 free coordinates. For independent uniform A in F¹⁶, B in
F¹³ and s in F²⁸, let Y be an arbitrary 384-bit function of A and B
with other inputs fixed. Write T(s)[i,j] = s[i+j]. The distance of
(Y,s,A+T(s)B+h(Y,s)) from (Y,s,uniform) is at most
½ √(2³⁸⁴ / p¹³), below 2⁻²²⁴. The reference preserves the actual
distribution of Y. A fixed shift after observing Y and s is a
permutation. Deterministic completion of a valid packet preserves
the bound. [MaskedParents](MaskedParents.lean) allows the second
fresh experiment to depend on the first public view, giving a
distance below 2⁻²²³.

[PrefixSeed](PrefixSeed.lean) replaces an independent seed draw by
a change of variables. Fix the complementary tapes, including the
two folded eighth pads. In the intermediate experiment the wrapper
may depend on A and B but is independent of the 14 quadratic masks
of the first two shortened rows. Translate the first seven masks
using the wrapper, then the next seven using that wrapper and the
visible first row. The inverse subtracts the same shifts in order.
Consequently the average can be indexed by the visible prefix,
reconstructing both original mask rows inside the continuation.
For the count above this requires that the shift be a function of
the wrapper and reconstructed prefix with the other tapes fixed.
It supplies no independent challenge after the product seal.
Guard failures need a common extension and censoring rule.

[PacketHybrid](PacketHybrid.lean) first replaces the four compressed
seals. Only then does it replace both free pairs using the prefix
argument. The two steps must have the same
intermediate distribution. Under the stated conditional draws and
exact publication identities, including recomputation of the outer
wrapper, the resulting distance is below 2⁻²²¹. For a common public
accept event with reference probability at least one half, real
acceptance is positive and the conditional distance is below 2⁻²²⁰.
The proof assumes the distribution identities and the probability
bound. It does not verify them for the wallet or cover arbitrary
private dependence across descendants, retries, quantum extraction,
Fiat–Shamir security or opening soundness.

[SixSeals](SixSeals.lean) extends the conditional packet argument
to the source, product and split seals of both parents. Each draw can
depend on the previous publications. The proof assumes fresh conditional
coin laws, deterministic public images, and one common intermediate
mass table for the seal and packet replacements. Under these premises
the six-seal contribution to total variation is below 6 · 2⁻²²⁴.
With both packets the bound is below 2⁻²²¹, or below 2⁻²²⁰ after a
common acceptance event of ideal probability at least one half.
Correspondence to the adaptive Rust transcript, retry leakage and
the distribution of an eventual opening remain open.

## Sampling and source arithmetic

The [staged sampler](../sizing.patch) uses nine calls per routed step
for 346 round and wire words, 110 encoding words, eight cubic words,
three groups of 41 commitment words, 29 offset words and
two eight-word routing salts. Each call requests 12 extra 64-bit words.
It takes the first requested number below p and fails on exhaustion.
[Sampling](Sampling.lean) proves that every canonical output vector
has the same positive number of input tapes. The bijection preserves
the entire acceptance pattern. Uniformity conditional on success requires
equiprobable tapes. Independence across calls requires independent tapes. With ideal
uniform source bytes, failure of any call requires 13 rejected positions
among at most 358. PairCount checks the conservative union bound
9 · 358¹³ · ((2⁶⁴−p)/2⁶⁴)¹³ < 2⁻³⁰⁰.
The actual randomness source remains an implementation assumption.

[Source](Source.lean) checks the reference byte schedule, Boolean
identities, complement update and carry rules. Its 2,256 gates per
block describe the reference calculation. [PackedSigma](PackedSigma.lean)
checks the current phase and half selectors, input mapping, zero
padding, bit permutation, weight equivalence and limb bounds. Neither
module verifies the full Rust SHA-384 implementation.

[DiagonalProfile](DiagonalProfile.lean) computes 65,537 blocks for Y,
262,145 for U and V, and 524,289 for P and Q. Each compressed seal
adds two tag blocks and three final blocks. At 1,808 gates per block,
direct replay in both parents takes 3,080,781,376 custom gates before
input packing and public wrappers. This is a count for these gates.
The source wrapper itself takes three blocks. The model also counts
the backend blinding rows at degree 2¹⁵. Four octary folds require
4,828 rows and leave 27,940 for the circuit including finalization.
Three arity-16 folds would require 7,072. Aligned plan rows measure
the separate reduction. The final degree comes from the Rust builder.

## Claim and one round

An axis of size K carries one vector wⱼ for each term j. The model
enumerates all valid digit tuples. A tensor D can be sparse, with zero
on unused addresses. The same D is used by every term. The incoming
claim is

```text
Σⱼ cⱼ Σₓ D(x) ∏ₛ wⱼₛ[xₛ].
```

[Groups](Groups.lean) covers two fresh projections, each of which can
expand into many separately labeled products, and four existing D reads, two per slot.
For an existing read at u, the weight on axis s at digit i is uₛ^i.
[Routing](Routing.lean) proves that the resulting linear form is exactly
the original monomial evaluation. The labels can distinguish projections
with different local coefficients. Sharing D requires the same address
layout and source definition.

[Diagonal](Diagonal.lean) and [JointRound](JointRound.lean) form one
polynomial by summing the following product over suffixes y and terms j.

```text
cⱼ (∏ₛ>₀ wⱼₛ[yₛ]) (Σᵢ D(i,y) T^i) (Σᵢ wⱼ₀[i] T^(K−1−i)).
```

The model represents polynomials as finite lists and adds repeated
exponents when extracting coefficients. For K positive, the coefficient
at K − 1 equals the incoming claim and the degree is at most 2K − 2.
At the current challenge t the next claim uses the updates

```text
D′(y) = Σᵢ D(i,y) t^i
c′ⱼ   = cⱼ Σᵢ wⱼ₀[i] t^(K−1−i).
```

[Reconstruct](Reconstruct.lean) shows that the middle coefficient can
be supplied by the incoming claim. Each side then needs at most K − 1
coefficient slots. [Groups](Groups.lean) checks that axis sizes 128,
128, 128, 256, 64, 64 give 1,524 remaining slots per batch or 24,384
bytes at 16 bytes per slot. The count describes dense coefficients
before framing. It is independent of which messages stay private.

## Terminal value

Each successive round uses its own coordinate of u. The algebraic
identities hold for every vector, including vectors with zero entries.
After h rounds, the remaining tensor entry is

```text
D(u) = Σₓ D(x) ∏ₛ uₛ^(xₛ).
```

The final claim equals D(u) times the sum of the final coefficients.
Each final coefficient is its initial value times the product of the
reversed weight evaluations. `complete` proves acceptance of the honest
sequence with this terminal value. `honest_end` and `recover` state the
nonzero-multiplier condition required to isolate D(u) by division. The
multiplicative check itself does not divide.

## Scope of the count

[Adaptive](Adaptive.lean) considers a fixed incorrect incoming combined
claim. A deterministic sender may choose the next polynomial as a function
of the entire history before the current draw. Each branch enumerates the
same N distinct field elements. The terminal test uses the true folded
tensor entry. Invalid degrees, zero axis sizes and incorrect middle
coefficients are rejected. The number A of accepted sequences satisfies

```text
A · N ≤ N^h Σₛ 2(Kₛ − 1).
```

For the six sizes above, independent uniform coordinates from a
nonempty domain give the conditional bound 1,524/N after combination.

## One batch

[Mix](Mix.lean) enumerates two independent sets of 54 coefficients by
concatenating them into 108 coordinates. The list of possible field
elements has N distinct entries. In each slot the first 52 positions
represent fresh projections. When the slot has no fresh capture, their
discrepancies are set to zero. Positions 52 and 53 represent the two
inherited reads and remain eligible. Slot flags and discrepancies must
be fixed before the draws. At least one eligible discrepancy must be
nonzero.

Fixing all other coefficients leaves at most one value for a coefficient
at a nonzero discrepancy to cancel the mix. `difference` identifies the
mixed discrepancy with the difference of corresponding linear
combinations. `two_slots` bounds the number C of canceling choices by
C · N ≤ N¹⁰⁸, including the ignored draws of inactive slots.

[Composition](Composition.lean) allows the labels, weights, coefficients
and message strategy to depend on the full mix. For every assignment
the incoming claim minus the true linear form must equal the same fixed
discrepancy vector dotted with that assignment. The count charges all
six-round continuations when the mix cancels and uses the adaptive
bound otherwise. For A accepted sequences out of N¹¹⁴,

```text
A · N ≤ 1,525 · N¹¹⁴.
```

## Two sequential batches

[Sequential](Sequential.lean) records the mixing coefficients and
the history of each accepted path, with round coordinates newest
first. The second strategy can depend on that complete first history.
Each accepted first path gets its own full set of fresh second draws.
The same tensor D and the same fixed discrepancy vector must explain
both batches. The two terminal tests use the true folded entries.

For B pairs of accepted sequences out of N²²⁸, `two_slots_squared` gives

```text
B · N² ≤ 1,525² · N²²⁸.
```

With independent uniform interactive draws this gives 1,525/N for one
batch and (1,525/N)² for both. Immediate rejection of disallowed values
can only reduce the count with the same denominator. The proof does
not analyze retry policies or conditioned sampling. It assumes a fixed
tensor and correct terminal reads. It does not establish that a concrete
implementation produces the specified component discrepancies. Fiat–Shamir
sampling, sparse storage, address generation, masking, commitments,
recursive circuit wiring and Rust correspondence remain outside these
arithmetic results.

## Selector alignment and masks

[Selector](Selector.lean) shows that interpolating inside 256-row blocks
preserves a selector that is constant in each block. Multiplication by
that selector and summation preserve a strict degree bound of eight
on each gate line. The eighth coefficient therefore vanishes. This
assumes the individual gate degree bounds. It does not derive them from
Rust. The mask identity checks that both original pads receive the
weight of the first coefficient. For a fixed coefficient and a fixed
second pad, each masked value has a unique first pad. This algebra
alone does not prove hiding of the larger transcript.

## Joint distribution of the masked words

Run `./replay-packed.sh` with the same Lean version. It replays the
[point model](../../point/formal) and checks the two-point interpolation
lemmas from [the gap model](../../gap/formal). The optional argument is
the path to the experiment's `mobile` directory.

[Packed](Packed.lean) gives a bijection between the full coefficient
tape and the shortened tape together with eight private extension words.
For each shortened round the projection replaces the first word by the
sum of the first and eighth words. This models the mask rule when the
unmasked eighth coefficient is zero. The inverse subtracts the saved
eighth word. The challenge policy pads each shortened row with a zero.
The proof of `same_draws` permits the next challenge to depend on every
earlier visible row.

[Transcript](Transcript.lean) feeds only the zero-padded visible tape
and the masked wires to the slot, weight, challenge and retention rules
of the point reduction. The private table can still depend on the full
pad assignment. The guarded challenges and a right inverse for the
78-by-92 base-field map are hypotheses, as in
[TerminalJoint](../../point/formal/TerminalJoint.lean).

Let p denote the base-field order and let the extension have order p².
The earlier counting experiment fixes any additional block words and
uses every assignment to the 346 outer and 92
point mask words once at a common fixed prefix. The 112 coefficient,
53 wire and 39 point messages occupy 204 extension words. For one
retained transcript there are p¹⁶ choices of the omitted words and
p¹⁴ inner mask assignments per choice. Thus p³⁰ of the p⁴³⁸ draws
give that transcript. Rejected transcripts have count zero.

For the earlier gap construction, [Boundary](Boundary.lean) treats disclosure of
F and A at two admissible points. Each point must be nonbase, they
must lie in distinct conjugacy classes and the weight polynomial must
be nonzero at both. The data, weights and points may depend on the
earlier sample. They must be fixed independently of eight further
uniform base words used as two cubic pads. Exactly one of the p⁸
pad assignments produces any specified four extension values.
`Route.Transcript.distribution` therefore gives p³⁰ draws out of p⁴⁴⁶
for each retained joint transcript before conditioning on release.
The routed request itself omits these four values.

These are conditional counts for the specified messages. They exclude
the early and late seals, the routing coordinates and graph outputs,
the statement and key, and any opening or recursive proof. The model
does not derive independence after committing to the pads or sampling
from the actual hash transcript. It proves neither end-to-end hiding
nor authentication of a private tensor. Rust correspondence also
requires the selector degree premise and the stated encoding maps.

## Joint count with both masked evaluations

[JointView](JointView.lean) counts the 204 visible quadratic words
together with the evaluations of X and V at u, v and τ. These six
evaluations occupy 16 base coordinates. Fix the eight cubic pads and
both independent reference seals. The prefix, block placement and
selection must satisfy `Valid` and `Compatible`. In particular, at the
specified transcript the low fold must be common to all histories.
Substituting block words with the same fold must preserve membership
in that transcript. The ranks must hold on every retained history.
The remaining draws and offsets can depend on that history and fold.

With the 18 extra block words there are p⁴⁵⁶ draws. In a retained
transcript, one valid matrix gives a representative block for each
of the p² values of δ. For any representative the earlier count gives
p³⁰ histories. For each such history there is exactly one block in
its fiber giving the specified X and V. Thus there are p³² draws per
retained joint view and zero for rejected transcripts. This counts
the existing low fold once, without introducing a new random draw.
U follows from the equations in each history. The count does not
treat U as eight more freely chosen coordinates.

[Aligned](Aligned.lean) proves the transcript condition in the
[adaptive terminal model](../../point/formal/TerminalAdaptive.lean).
It assumes that changing the block leaves the outer tape and other
entries unchanged. Inside one zero-weight block, the private table
is a fixed baseline plus 18 single-slot additions. The selection
uses the same embedding and low basis weights. The first five pairs
of coefficients agree because their public weights vanish throughout
the block. Its two folded tables then agree at every address if δ
agrees. A candidate tape fixes its own challenge path, so the
substitution preserves the event of hitting that tape even under
adaptive challenges. This supplies `Compatible` under the table and
rank hypotheses of `Geometry`.

These statements do not verify the Rust embedding or the order of
every Fiat–Shamir input. Privacy for an actual opening would also
need to account for the commitment coins, additional proof messages,
rejections, retries and the recursive use of these data.
