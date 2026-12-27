# One multilinear claim for the masked coefficient table

The `--line-study` experiment extends the [rank-two study](../rank-two/README.md).
It computes a degree-15 restriction privately inside the prover and checks
it with an independent dense dot product. The two recursive readers and
the offline verifier retain all FRI checks. The wire carries the existing
FRI proof. **The two private reductions still need a public opening.**

## Reduction

After the ten targets, affine identities and fixed columns have been
checked, the existing sumcheck sends a mask scalar D and seven coefficient
pairs. Let r be its seven column challenges and τ its mask challenge.
The data polynomial in each column has coefficients A[j,i]. The 47
fixed and two unused slots on this private face are zero. M[j,i] is
the opposite face, with one fresh mask polynomial for each of 128 slots.
The three commitment phases fix 106, 20 and 81 occupied slots before z.
The line acts on all 207 × 32,768 coefficients. Independent packing
blinds still belong to the control commitments.

Write b = gz for the shifted point. The scalar answer e, with weights
u and v, satisfies the following identities for honest inputs.

    C[i] = Σⱼ χᵣ(j) ((1−τ) A[j,i] + τ M[j,i])
    e    = Σᵢ C[i] (u zⁱ + v bⁱ)
    aₖ(t) = z^(2^k) + t (b^(2^k) − z^(2^k))
    H(t) = Σᵢ C[i] ∏_{k where bit k of i is 1} aₖ(t)
    e    = u H(0) + v H(1)
    H₀   = (e − v Σ_{k=1..15} Hₖ) / (u+v)

The prover computes H by splitting the coefficient array at its highest
remaining bit. The reader can restore H₀ from the 15 high coefficients.
[The shared arithmetic](line.rs) absorbs the tag as extension elements,
then all 15 high coefficients in ascending degree, before sampling ρ on
a clone of the original transcript. Let L = ∏ₖ (1 + aₖ(ρ)). The remaining
claim on the original 23-dimensional table is

    MLE(A || M, (aₖ(ρ)/(1+aₖ(ρ)))ₖ || r || τ) = H(ρ)/L.

Row coordinates start with the least significant bit. One product
inverse recovers all 15 denominators. The arithmetic rejects u+v = 0,
ρ in {0,1}, L = 0 and a first column challenge fixed by conjugation.
It also requires the previous guards on z, b, u, v, τ and 1−τ.
The private audit propagates failures to the experimental prover.
It never supplies the dense table to a recipient or emits its contents.

## One linear query on the full oracles

[The private checker](anchor.rs) reconstructs all 64 aligned blocks of
each original root in order. It uses no queries, authentication paths,
cached tree nodes or FRI proof as inputs. The producer regenerates the
salted blocks from private coefficients and absolute 512-row RNG streams.
The checker hashes and evaluates the same blocks before dropping them.
The 25,165,824 leaves contain 5,637,144,576 bytes in total. This is work
across the stream. Only one block of at most 131,072 × 40 words is live
at a time in addition to the weights, scratch and existing prover state.
Nothing from the stream can be sent to a recipient.

Put M = 2²³ and L = 2¹⁷. For each packed group g, let Yg(j) be its
committed values at xⱼ = shift · ω^rev₂₃(j) and u = 1/xⱼ.
[Orthogonal](Orthogonal.lean) identifies the unique degree-below-M
interpolant under explicit field hypotheses. Write its coefficient
index as l + 4i + Lh, with two lane bits, 15 row bits and six high bits.
Set P(t,x) = ∏ₖ (1 − tₖ + tₖ x^(2^k)) in low-bit-first order. For the
15 row coordinates t of the claim, [FullDomain](FullDomain.lean) derives
three low-lane multilinear evaluations and a high-block test
by summing the following weights times Yg(j) over j.

    Vg,l = Σⱼ Yg(j) uˡ P(t,u⁴)/M                         l = 1, 2, 3
    Vg,4 = Σⱼ Yg(j) P(a,u) (P(b,uᴸ) − P(b,0))/M

The second expression discards exactly h = 0. It visits every other
coefficient, including the blind lane. The 17 coordinates a, six b,
seven group coordinates d and scalar η are drawn after binding the
three roots and the reduced point and value on the cloned transcript.
The private checker also requires each of the 72 separate high tests
to vanish and all low evaluations to agree with the coefficient domain.

[DegreeCount](DegreeCount.lean) proves the fixed-input zero count for
a nonzero high table, at most 23/|E| of independent uniform draws.
Adding a fixed residual to η times the d-weighted sum of the high
tests gives at most 31/|E| if that residual or any high coefficient
is nonzero. These counts are before rejection. The Rust branch rejects
zero η and Boolean values among the 30 coordinates. The counts do not
establish soundness for adaptive Fiat–Shamir transcripts.

## Masked sumcheck over the four projections

[The shared arithmetic](fold.rs) forms 72 vectors Wg. The first three
entries are the equality weights of the associated slots in the original
256-column table, with zero for pads and unrelated blinds. The fourth
is η χ_d(g). The joint claim is the sum of the four component products
over all groups. The seven group coordinates still test the high blocks.

To reduce the claim, transpose the 72 × 4 table. Each of two rounds
folds the projection index, keeping all 72 group entries in parallel.
[FourFold](FourFold.lean) checks both quadratic rounds with zero padding
from 72 to 128 groups. Rust omits the zero groups. Each round sends
its constant and quadratic coefficients. The previous sum determines
its linear coefficient. This order uses four extension words. Folding
the group index first would require fourteen.

For each of the first 28 leaf quartets in the last blind group, take the
mean of its four evaluations. [Quartet](Quartet.lean) shows this recovers
the lane-zero polynomial at the common fourth power. The prover computes
the same values independently by Horner evaluation. [Vandermonde](Vandermonde.lean)
checks distinctness and the permutation on 28 uniform low coefficients
with the high tail fixed. Add each mean j into coordinate j mod 8.
For any fixed last 20 means this translates the first eight.
[PadMix](PadMix.lean) checks the distribution. Consecutive coordinates
form four extension elements, or two pairs (Aᵢ,Bᵢ). Each contributes
a zero-Boolean-sum term

    mᵢ(X) = Aᵢ (X−1/2) + Bᵢ (X²−1/2).

[PadRounds](PadRounds.lean) proves an adaptive bijection for the masked
rounds under a common prefix with independent uniform pads. Actual roots
depend on the blinds and the RNG is seeded. This theorem does not
justify publishing the transcript or reusing pads. The [phase proof](../phases/README.md)
gives the hypotheses for the earlier algebraic messages.

At the two final coordinates s, write Wg(s) and Vg(s) for the
multilinear evaluations across the four entries of each vector.

    final = Σ_g Wg(s) Vg(s) + Σᵢ mᵢ(sᵢ).

The reader derives 72 group weights Wg(s). Each Vg(s) applies the
same weighted sum of the four kernels to a different group of leaves.
The query thus separates into a group factor and a leaf factor, plus
the additive mask. The complete right side is linear over the base field
in the private leaf words.
[The tests](anchor_tests.rs) compare two native and symbolic reductions,
including subsequent transcript draws, and check the salted commitment
at the end of the domain. The signed control still uses FRI. Neither the
masked rounds nor the final scalar authenticate this functional to a
public verifier. TODO: prove that last equality against all three roots
in zero knowledge in the recipient and in both recursive slots.

## Interactive bounds and recursion cost

[RoundCount](RoundCount.lean) bounds matches in two adaptive quadratic
rounds by 4/q given independent uniform challenges, a nonzero initial
difference and exact terminal comparison. Here q = |E|. Each message
pair is fixed before the corresponding draw. For the combined test,
[Conditioned](Conditioned.lean) counts A = (q−1)(q−2)³⁰ retained guard
tuples. If the initial residual or high table is nonzero and fixed
before these draws, the number C of identical final values satisfies

    q C ≤ (4 A + 31 q³¹) q² ≤ 36 A q²

at q = (2⁶⁴ − 2³² + 1)², out of A q² equiprobable outcomes. These
hypotheses exclude a prover choosing a different table after the draws.
The result neither supplies a public terminal comparison nor applies
the interactive bound to the hashes used in Rust.

[TreeCost](TreeCost.lean) counts literal recomputation with the current
three-row Poseidon2 permutation and rate eight. Widths 40, 11 and 33
cost 15, 6 and 15 rows per leaf respectively. Counting each internal
hash once adds three rows per join. For N circuit rows and 256N
leaves per tree, one parent already costs 11,520N − 9 rows. At
N = 32,768, two such evaluations would need 754,974,702 rows before
the other constraints. This rules out enlarging this particular
circuit while preserving its expansion and packing.

## Limits and byte accounting

The control prefix contains the pair seal (216), setup claim (368),
three roots (96), initial claims (944) and endpoint tape (240).
That totals 1,864 bytes. The FRI terminal including residues still costs
112,664 bytes. With a 2,120-byte cap *after* this prefix the 15 new
quadratic-extension words consume 240 bytes, leaving **1,880 bytes**.
The two projection rounds would use another 64 bytes and leave **1,816
bytes** for authentication. If the cap also includes the original 240-byte
endpoint tape, the three tapes would use 544 bytes and leave 1,576.
[Ordinary Merkle frontiers](Frontier.lean) already exceed 1,880 with
one word per common position across all three trees. These figures
are width calculations. No compact payment is emitted.

At 2,120 bytes under the first convention the existing Norito lengths
would give a 4,036-byte opening. Each of four wallets reserves its last
slot for exit. Live histories contain at most 28 heads, since only a
Send can be imported and exit has no successor. A redemption adds at
most one. Including all 28 heads in the transfer gives at most 8,331
signed bytes and 5,083 restored proof bytes. With 29 heads the restored
proof would require 5,115 bytes. These are width projections only.

## What the proofs establish

[PowerRows](PowerRows.lean), [RowProjection](RowProjection.lean),
[PowerLine](PowerLine.lean) and [NormalizedLine](NormalizedLine.lean)
connect the honest two-point equation to the single multilinear claim.
[HighSplit](HighSplit.lean) and [LineInverse](LineInverse.lean) check the
implementation order and the inverse pass. [LineDomain](LineDomain.lean)
identifies exceptional coordinates. [FixedLine](FixedLine.lean) proves
uniqueness for a fixed table and message agreeing at 16 distinct
admissible challenges. One sample does not establish that premise.

[BasePair](BasePair.lean) interpolates a base-field cubic at z and b.
The two conjugate pairs must be disjoint and their conjugate fourth
powers distinct. [Residual](Residual.lean) corrects an endpoint-zero
residual by (X−z)(X−b)(a+cX⁴) to add the conjugate zeros. This correction
vanishes along the whole line because a₁ = (z+b)a₀ − zb and the X⁴
factor occupies a disjoint bit. [Parity](Parity.lean) splits the result
into even and odd base-field mask updates using the first column challenge.

[AdaptiveLine](AdaptiveLine.lean) proves a bijection of base masks for
each admissible packet under a common prefix, points, weights and joint
answer. Each challenge may depend on the observed packet prefix.
[LineCounts](LineCounts.lean) gives equal counts for every deterministic
observation with a common abort value under uniform enumeration of
all base masks. [Reference](Reference.lean) gives one reference table
depending only on the fixed parameters and answer. A single shifted
slot with nonzero weight suffices. This statement concerns only the
distribution of the two tapes.

The proof assumes masks remain uniform after fixing the prefix. The
actual roots depend on the masks. Earlier disclosures, seeded mask
streams, distinct failure outputs, commitment hiding, the final opening,
quantum soundness and recursive composition remain outside the theorem.
The Lean model checks field identities. Correspondence to Rust is manual.
TODO: bind the single claim to all three phases in the offline reader
and both recursive slots with a hiding, independently reviewed argument
before removing FRI.

## Replay

From this directory with Lean 4.30.0, leanchecker and the pinned Rust
toolchain available, use a fresh staging directory.

~~~sh
set -eu
bash replay.sh
dir=$(mktemp -d)
python3.12 -B ../../mobile.py --line-study "$dir/source"
cd "$dir/source/wallet"
cargo fmt --package kagemusha-pq-recursive --check
RUST_MIN_STACK=33554432 cargo test --locked --offline --release --lib \
  recursive::packed::line:: -- --test-threads=1 --nocapture
~~~

[Arithmetic tests](tests.rs) check the restriction, transcript,
singular inputs and agreement of 56 native and symbolic outputs across
two different prefixes. The [projection tests](anchor_tests.rs) compare 204
additional outputs in a separate two-slot circuit. Both counts exclude
public authentication. The private audit runs for each genuine proof
produced by this profile. Delivery, settlement, security review and
device qualification remain separate gates.
