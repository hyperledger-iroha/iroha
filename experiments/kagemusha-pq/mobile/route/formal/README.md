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

## Sampling and source arithmetic

The [staged sampler](../sizing.patch) uses five calls for 346 round and
wire words, 92 encoding words, eight cubic words and two eight-word
routing salts. Each call requests 12 extra 64-bit words. It takes the
first requested number below p and fails on exhaustion.
[Sampling](Sampling.lean) proves that every canonical output vector
has the same positive number of input tapes. The bijection preserves
the entire acceptance pattern. Uniformity conditional on success requires
equiprobable tapes. Independence across calls requires independent tapes. With ideal
uniform source bytes, failure of any call requires 13 rejected positions
among at most 358. PairCount checks the union bound
5 · 358¹³ · ((2⁶⁴−p)/2⁶⁴)¹³ < 2⁻³⁰⁰.
The actual randomness source remains an implementation assumption.

[Source](Source.lean) checks canonical splitting, local Boolean and
carry identities, the complement update and compression counts. It
does not formalize the full Rust SHA implementation. The inner X input
needs 65,537 SHA-384 blocks and the late input needs 262,145. With
3,160 custom gates per block, directly repeating both hashes for two
parents would add 2,070,950,240 such gates before input packing.
This count rules out that specific replay in 32,768 rows.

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
The ideal experiment uses every assignment to the 346 outer and 92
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
