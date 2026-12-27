# Affine openings for both recursive parents

**Experimental only.** This profile replaces the [sealed wallet](../sealed/README.md)
evaluation and composition checks. It keeps all source roots, blinding, salts,
22 queries, paths and FRI. It exceeds both application size limits. It does
not invoke the separate [lattice companion](../coefficients/README.md).
The operating wallet is unchanged.

## Statement and original coefficients

Each packed group is a polynomial of degree below D = 131,072 over
Goldilocks. Write T = X⁴ and P(X) = Σ Xʲ fⱼ(T) with j from zero to three.
Each f has 32,768 coefficients. The four source trees still commit to
12 fixed groups, 18 wire groups, 4 product groups and 8 quotient groups.
There are 47 fixed columns, 79 private source columns, 36 mask columns
and six zero lanes. Group 30 contains a mask and the two Z polynomials
with the last lane zero. Both points use this same group. Groups 40 and
41 contain only masks.

The [wallet patch](wallet.patch) assigns a distinct domain and Norito
schema to this profile. Every proof binds the statement and fixed key,
then observes the wire root before β and γ, the product root before the
two α challenges, and the quotient root before z. For N = 32,768, g is
the primitive Nth root. Require nonzero real and imaginary coordinates
of z, gz ≠ conjugate(z), and zᴺ ≠ 1. The native verifier and
both recursive slots enforce these conditions.

| Wire indices, quadratic elements | Count | Purpose |
| --- | ---: | --- |
| 0–46 | 47 | Constants and permutation columns at z |
| 47–99 | 53 | Local wire evaluations at z |
| 100–101 | 2 | Both Z polynomials at gz |
| 102–105 | 4 | Product and quotient tensor values for each projection |
| 106–108 | 3 | Lower coefficients of the local cubic remainder |
| 109 | 1 | Shifted mask at gz |
| **Total** | **110** | **1,760 bytes** |

The prover evaluates all 165 original values internally. Only the first
102 entries above are absorbed before the tensor coordinates. The five
blocks in each of two passes are wires, products, quotient chunks, shifted
products and fixed columns. At point t in {z, gz}, the multilinear row
normalization is (t−1)/(tᴺ−1). Column coordinates use low-bit-first
equality weights and zero padding. Both leading weights form an invertible
two-by-two minor for each pair of projections. Six targets are derived.
After the four supplied ones complete the ten, the transcript absorbs
all ten in order. The child opens the existing 27-word seal over the two
ordered parent records. Each slot derives challenges from its own
transcript. Two uses of the same inactive proof give the same challenges.

## Linearization and one opening

[linear.rs](linear.rs) runs one arithmetic program over native quadratic
elements or symbolic extension targets. For permutation i, let U run
through its Z at z, four partial products and its Z at gz. The five
constraints have the form Uⱼ·Aⱼ − Uⱼ₊₁·Bⱼ. The products A and B depend
only on the first 100 evaluations, z, β, γ and the public permutation
constants. The Lagrange terms are L₀(z)(Zᵢ−1). All gate terms are already
known. The two α reductions therefore give two affine identities in
the ten local products and sixteen quotient chunks. The eight chunks for
each quotient enter with coefficients −(zᴺ−1)(zᴺ)ʲ. Both shifted Z
terms enter the known side and have a separate opening below.

Sample 106 nonzero extension challenges for the first 100 local evaluations,
four projection equations and both PLONK identities. Combining them gives
one linear equation with weights w on 126 local values and right hand side
s. Bind the weights to the packed polynomials by multiplying each P by

    W(X) = w₃ + w₂ X + w₁ X² + w₀ X³.

Mask and unused lanes have zero weight. For A = Σ WₖPₖ, the X³ coefficient
of A mod (X⁴−z) is the desired weighted sum. No product above degree three
can wrap into X³, since each multiplier and packed residue is at most
cubic. This is why three additional coefficients suffice. The verifier
uses R = r₀ + r₁X + r₂X² + sX³ and S = m + Z₀(gz)X + Z₁(gz)X².

[opening.rs](opening.rs) performs two exact divisions. After absorbing the
three r values and m, derive 42 independent source guard coefficients b and
one shifted coefficient h, all nonzero. The polynomial checked through FRI is

    Σ bₖPₖ(X) + (A(X)−R(X))/(X⁴−z) + h(P₃₀(X)−S(X))/(X⁴−gz).

The terms have degree at most D−1, D−2 and D−5 respectively for honest
inputs. Guard coefficients are drawn after all remainders and apply
directly to every source, including the pure mask groups. At each queried
point the recursive circuit computes the four coefficient dot products
and evaluates their cubic. It retains the complete Merkle and fold checks.
Every proof generation also checks both stock vanishing equations and
compares all ten projected values and the computed remainders before
calling FRI. The verifier has no access to the internal 165-element array.

## Conditional mask calculation

Fix the public context and fixed columns, challenges, query indices,
salts and first 106 sent elements. Consider two polynomial collections
satisfying these same claims. Model masks as independent uniform field
coefficients. Ignoring hashes, the following translation preserves the
queried values, transmitted remainders and the entire combined polynomial.

1. The three lower remainder coordinates receive the lane-zero masks of
   wire groups 12–14 through a three-by-three matrix over the extension.
   Its columns are the reversed triples of the first nine wire weights.
   If this matrix is invertible, choose changes of those three masks at z
   to cancel the three lower differences. All other lane-zero masks may
   have zero change at z. Also keep the shifted mask unchanged at gz.
2. For each group 12–39 choose the mask's values at each tᵢ = xᵢ⁴ to
   cancel the change of its queried row. Query quartets are distinct.
   Interpolate with z and its conjugate, and for group 30 include gz
   and its conjugate. Conjugate-symmetric data give a base-field
   polynomial by uniqueness. At most 26 coefficients suffice.
3. The change of the combined polynomial now vanishes at the queried
   xᵢ. The two guard coefficients b₄₀ and b₄₁ span the extension over the
   base field by a checked determinant. At each coefficient choose the
   unique pair of changes of P₄₀ and P₄₁ cancelling the combined change.
   This correction also vanishes at every xᵢ. Translation by fixed
   differences is bijective on the ideal mask vectors. The implementation
   samples coefficients from fresh ChaCha20 streams. The calculation
   establishes no corresponding bijection on seeds.

[Transpose.lean](Transpose.lean) and [Support.lean](Support.lean) check
algebraic steps of this argument. The wire minor is a condition of the
calculation, not an extra acceptance check. The unit tests cover the
full degree and all 36 masks for changes preserving all original column
evaluations. The three-by-three lemma covers the additional adjustment
under a nonzero minor. The proof does not model the commitments,
adaptive Fiat–Shamir sampling, the distribution of the visible evaluations
or repeated use of private ancestry. The single affine batch is conditional
on fixed source evaluations. A proximity, knowledge and quantum composition
analysis remains open. No deployment security follows from the tests.

## Reproduction

From experiments/kagemusha-pq use a new private directory and the pinned
toolchain. The fixture creates disposable test identities. Application
verification additionally requires an independently trusted issuer roster.

```sh
set -eu
umask 077
ulimit -c 0
out=$(mktemp -d)
export RUSTUP_TOOLCHAIN=1.99.1 RUST_MIN_STACK=33554432 RAYON_NUM_THREADS=7
python3.12 -B -m unittest discover
python3.12 -B mobile.py --affine-study "$out/stage"
rustc --edition 2024 -O --test mobile/affine/frontier.rs -o "$out/sizes-test"
"$out/sizes-test"
rustc --edition 2024 -O mobile/affine/frontier.rs -o "$out/sizes"
"$out/sizes"
export CARGO_TARGET_DIR="$out/target"
cd "$out/stage/wallet"
cargo fmt --package kagemusha-pq-recursive --check
cargo build --release --locked --offline --bins
cargo test --release --locked --offline --lib --bins -- --test-threads=1
pin=0bf5f1273bc9a7d6c1a9d0994b9c670a87e6db3e7918838364e6d0dbf8317a43
"$out/target/release/control-wallet" pin | grep -F "pin=$pin "
"$out/target/release/kagemusha-pq-recursive" run "$pin" 1 "$out/records"
"$out/target/release/control-wallet" verify "$pin" "$out/records"
```

To replay the field lemmas with Lean 4.30.0, from this directory run

```sh
set -eu
export LEAN_PATH=$(mktemp -d)
for module in Transpose Support; do
    lean -j2 -DwarningAsError=true -o "$LEAN_PATH/$module.olean" "$module.lean"
    leanchecker -v "$module"
done
```

## Size gate

The sealed opening shrinks by 880 bytes to 125,589. It still carries
96,448 authentication bytes, 9,504 source-row bytes including salts,
16,896 bytes of FRI values, 512 final coefficient bytes and an 8-byte
nonce. The remaining fields are 192 bytes of roots, a 216-byte seal,
1,760 bytes of evaluations and 53 bytes of framing.

[frontier.rs](frontier.rs) enumerates all 131,072 ordered power-of-two
fold schedules with 17 degree bits. It grants free paths, free source rows,
derived child values and reuse of overlapping cosets. For the allowed
case of 22 branches that never merge, each drop of b bits costs 22(2ᵇ−1)
quadratic elements. With k final bits add 2ᵏ elements. The minimum is
296 elements or 4,736 bytes. Even this exceeds the three-transfer fixture's
4,649-byte opening allowance. This comparison applies to explicit coset
answers at these widths and query count. It is not a general lower bound
on polynomial commitments or arguments for this relation.
