# Two-parent tensor opening experiment

This is a separate cyclic wallet profile for qp-plonky2 1.6.0. It checks
the ten structured targets in an ordinary FRI opening argument. It has
no support for arbitrary multilinear row points. It does not make the
terminal proofs from `--direct-study` spendable.
The [hiding WHIR study](../hiding/README.md) exercises a separate
multilinear commitment on the same ten requests.

## Reproduce

From `experiments/kagemusha-pq`, choose a new directory outside any
checkout. The archive, workspace dependencies and test toolchain must
already be present. The private test identities are fresh.

```sh
set -eu
umask 077
OUT=$(mktemp -d)
python3.12 -B mobile.py --tensor-study "$OUT/stage"
cd "$OUT/stage/wallet"
export CARGO_TARGET_DIR="$OUT/target" RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216
cargo test --offline --locked --release --lib --tests --example settlement -- --test-threads=2
cargo build --offline --locked --release --bin kagemusha-pq-recursive
w="$CARGO_TARGET_DIR/release/kagemusha-pq-recursive"
pin=51ec577dd70a38cecbfb3ac609091a8e495e517568ded6230254c104d9008773
cd "$OUT"
"$w" prepare "$pin" setup.norito
sha=$(shasum -a 384 setup.norito | cut -d ' ' -f1)
"$w" columns "$pin" setup.norito "$sha" columns.norito
cache=$(shasum -a 384 columns.norito | cut -d ' ' -f1)
"$w" run "$pin" 1 public setup.norito "$sha" columns.norito "$cache"
"$w" verify "$pin" public setup.norito "$sha"
```

The last process derives public columns locally. It can also take the
cache and its digest. A real verifier needs independently authenticated
parameters and issuer pins. The CLI's public roster belongs to the test.

## What the verifier computes

Let N = 32,768, g a primitive N-th root and a either ζ or gζ in the
quadratic Goldilocks extension. For a coefficient table C, set

```text
P_j(X) = ∑_{k<N} C[k,j] X^k
u_i(a) = a^(2^i) / (1 + a^(2^i))
S(a)   = ∏_{i<15} (1 + a^(2^i)) = (a^N − 1)/(a − 1)
```

The equality weight for little-endian index k is a^k / S(a), since
choosing the high branch multiplies the low weight by a^(2^i). Hence a
multilinear evaluation at (u(a), θ) equals
∑ⱼ eq(θ,j) Pⱼ(a) / S(a). The verifier enforces ζ outside the base
field and ζ^N ≠ 1. Both scales share the denominator ζ^N − 1. This also
rules out zero denominators in every row coordinate.

The original commitment schedule and PLONK evaluations are unchanged in
order. After absorbing those evaluations, absorb the ASCII bytes of
`KP/TENSOR/BASIS/1` as field words, the degree log and the five widths.
Twice in succession draw independent extension coordinates for the five
column points in this order.

| Block | Row | Columns | Free column bits |
| --- | --- | ---: | ---: |
| Wires | ζ | 53 | 6 |
| Z and partial products | ζ | 10 | 4 |
| Quotient chunks | ζ | 16 | 4 |
| Z only | gζ | 2 | 1 |
| Public constants and permutation | ζ | 47 | 6 |

Unused column positions are zero. The shifted pair is the same product
table with its three high column coordinates set to zero. Each projection
is recomputed from the raw claims. Absorb the ten values before drawing
FRI α. Both native and circuit paths reject α = 0. During compact
reconstruction, stop after ζ to restore public evaluations and quotient
heads. Only the completed transcript determines projections and queries.

For each block, form T with the two normalized projection rows first and
coordinate rows e₂ through eₘ₋₁ afterwards. Its determinant is the top
left 2 × 2 minor. Enforce a nonzero determinant for all five blocks,
including the shifted pair. For a fixed transcript, T(P(a) − y) = 0
exactly when P(a) − y = 0. Every transformed polynomial has degree below
N. Linear combinations of full degree-bounded columns require no new
degree allowance. This equivalence concerns the vector before the
probabilistic FRI reduction.

With p = (1, α, …), the [circuit](circuit.rs) precomputes Tᵀp once
per parent. It checks authenticated base-field rows with the [dot
gate](dot.rs) and ordinary arithmetic for the shifted pair. Each output
lane has a quadratic constraint on twelve products plus the running
accumulator. The two batch numerators are pᵀT(P(x) − y), using the
appropriate block diagonal T. Divide the first by x − ζ, multiply by
α² and add the second divided by x − gζ. The exponent two is the
length of the second batch. The [prover](../tensor-backend.patch)
transposes the expression coefficients and streams 1,024 coefficients
at a time. It avoids retaining 126 extension copies of length N, a
potential 63 MiB of intermediate buffers.

## Scope and open work

Both active and inactive roles use the separate `/TENSOR-BASIS-1`
domain. Two full checks and the monetary step stabilize at 25,512 gates
before public-input hashing, constant placement, blinding and padding.
The degree stays at N with 7,072 blinding rows. A fifth selector gives
47 fixed columns and 126 + 2 opening positions. The expanded proof is
131,554 bytes. The compact format reconstructs the extra public column.
It transmits no projection vector or additional basis coefficients.

The [projection test](check.rs) independently folds actual PLONK
evaluations, reconstructs α and checks that changing each of the ten
values fails under frozen FRI challenges. It also checks prefix
independence, points, ordering and repeated application. The [gate
tests](dot_test.rs) compare scalar, strided and recursive constraints.
The staged wallet runs its normal negative, settlement and relay tests.

This study retains the cyclic profile's 22 ordered draws, six rate bits,
three arity-16 folds, grinding, blinding and shared per-index salt
derivation. The distinct 64-draw rectangular experiment is unchanged.
All 79 private row words, four wire salt words and three initial Merkle
frontiers still contribute to each distinct initial opening. With
22 distinct positions those row words alone cost 14,608 bytes. A
complete signed payment still needs a 3,309-byte ML-DSA-65 signature.

TODO: replace the entire disclosure mechanism. A new opening needs a
joint simulator covering correlated PLONK, masking, FRI and recursive
views. The values are deterministic functions of original claims, but
the changed transcript and FRI combinations require their own analysis.
Binding, proximity, extraction and quantum Fiat–Shamir composition remain
unqualified. The invertible basis and passing tests prove none of those
security properties. This profile cannot be selected for production.
