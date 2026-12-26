# One multilinear claim for the masked coefficient table

The `--line-study` experiment extends the [rank-two study](../rank-two/README.md).
It computes a degree-15 restriction privately inside the prover and checks
it with an independent dense dot product. The two recursive readers and
the offline verifier retain all FRI checks. The wire carries the existing
FRI proof. **The 240-byte reduction still needs an authenticated opening.**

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

## Private check against all three roots

[The prover](anchor.rs) reconstructs the first 2¹⁷ leaves of each
depth-23 tree, including every blind, padding group and four-word salt.
It hashes the whole aligned subtree and folds six right siblings to the
original root. The checker takes these private blocks in sequence. It
uses no FRI values or coefficient arrays to compute the three answers.
The prover separately evaluates the original coefficients and checks
each contribution and the joint sum. Only the existing FRI proof is sent.

Let L = 2¹⁷. [Prefix](Prefix.lean) establishes that the first L points
form a complete coset with step ω = ω₂₃⁶⁴. At leaf j put
xⱼ = shift · ω^rev₁₇(j), uⱼ = 1/xⱼ. For row coordinates t and lane
ℓ in {1, 2, 3}, multiply each packed evaluation by

    Kℓ(j) = uⱼ^ℓ / L · ∏_{k=0}^{14} (1 − tₖ + tₖ uⱼ^(4·2^k)).

Sum over j, then apply the global column weights. Lane zero has weight
zero. The remaining 63 cosets have no role in this definition of the
coefficients. Agreement outside the first block does not follow.

[Orthogonal](Orthogonal.lean) proves interpolation and uniqueness in both
directions given distinct root powers, the period and inverse constants.
[Transpose](Transpose.lean) and [Chunks](Chunks.lean) derive the formula
and the shared fourth power for four adjacent leaves. [Aggregate](Aggregate.lean)
checks the sum across the three phases. [The phase model](../phases/README.md)
covers the algebraic messages under explicit uniformity and pivot hypotheses.
The three separate answers stay private. The model does not justify
revealing a block, salt stream, coefficient array or individual answer.

This relation still has **88,080,960 private input bytes** across the
three blocks, counting 2¹⁷ rows of 40, 11 and 33 words and 18 sibling
digests. This is neither a wire size nor a peak memory measurement.
[Frontier](Frontier.lean) rules out one shortcut with the current trees.
Even granting just one eight-byte word per common opened index across
all three phases combined, any nonempty common index set plus its three
ordinary binary Merkle frontiers needs at least 1,952 bytes. This bound
allows sharing within each tree. It says nothing about a different
proof of membership. TODO: prove the private relation succinctly and
in zero knowledge, including binding to the public verification context.

## Limits and byte accounting

The control prefix contains the pair seal (216), setup claim (368),
three roots (96), initial claims (944) and endpoint tape (240).
That totals 1,864 bytes. The FRI terminal including residues still costs
112,664 bytes. With a 2,120-byte cap *after* this prefix the 15 new
quadratic-extension words consume 240 bytes, leaving **1,880 bytes**.
If the cap includes the endpoint tape, both tapes together cost 480
bytes and leave **1,640 bytes**. Any increase in commitment size must
also fit the full proof and payment limits.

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
two different prefixes. The private audit runs for each genuine proof
produced by this profile. Delivery, settlement, security review and
device qualification remain separate gates.
