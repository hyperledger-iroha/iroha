# One masked equation at two points

This experimental profile stages an isolated recursive wallet. It still
requires FRI in native verification and in both parent slots. The terminal
costs **112,664 bytes** against a 2,712-byte limit. The opening fails the
size gate. This profile has no production or settlement authority.

## Arithmetic

The [affine reduction](../affine/README.md) computes ten normalized
targets in two sets of five. Each set covers wires, permutation products
and partial products, quotient chunks, shifted products and fixed columns.
Six targets follow from known evaluations. The four other targets enter
the transcript before the independent mixing challenges for their
equations, the 100 local values and the two PLONK identities. The fixed
contribution uses the [public setup check](../setup/README.md).
The private data face Y has 128 slots with 47 known and two padding
slots zeroed. Every slot has an independent opposite-face polynomial M.
There are three commitment deadlines, all before z.

| Packed groups | Live data and opposite-face mask addresses | Count |
| --- | --- | ---: |
| 12–47 | 47–99, 175–227 | 106 |
| 48–54 | 100–109, 228–237 | 20 |
| 55–81 | 110–125, 238–253, 128–174, 254–255 | 81 |

Each slot has 32,768 base-field coefficients. Groups 0–11 are public.
Each of the 70 private groups above has its own lane-zero blind.
Two further full random groups contribute eight additional mask lanes.

Let W and s be the private local weights and value. At the shifted point
b = gz, V has two fresh nonzero weights on slots 100 and 101. The
claimed shifted values p and q are already absorbed. Define

    S = s + V[100] p + V[101] q
    D = W·M(z) + V·M(b)
    B = (1−τ) Y + τ M

The prover sends D before sampling τ, with τ and 1−τ nonzero. Starting
from S + τ(D−S), each of seven rounds sends the constant a and quadratic
coefficient h of the sum of two products. If the prior sum is e then
the linear coefficient equals e−2a−h. Both products fold on the same
challenge r and the next value is a + r(e−2a−h+rh). This costs 15
extension elements including D. The final obligation is

    P(T) = Σⱼ χᵣ(j) Bⱼ(T)
    u P(z) + v P(b) = e

Here χᵣ is the multilinear equality vector in little-endian order, with
u = W·χᵣ and v = V·χᵣ. Both are checked nonzero. The same
[arithmetic](endpoint.rs) drives the prover, independent verifier and
recursive builder. No separate phase answers or fourth commitment
are needed. The rank refers to the two point-weight products.

## What the control actually discloses

Each packed polynomial G(X) interleaves four lanes in X⁴. Multiply G by
the reversed slot weights, with a zero coefficient for lane zero, and
sum the products to obtain C. Let R be its remainder modulo
(X⁴−z)(X⁴−b). At t in {z,b} the cubic component is R₃ + t R₇ = P(t).
The verifier rejects u + v = 0 and reconstructs

    R₃ = (e − (uz + vb) R₇) / (u + v).

Sending the seven other coefficients therefore reveals both projected
blended answers. The proof must account for both. All seven are absorbed
before the 72 degree guards. The verifier authenticates the quotient and
source polynomials using the existing 22-query FRI control. A sumcheck
alone gives no authenticated link to the three source commitments.

| Component | Bytes |
| --- | ---: |
| Ordered seal, setup, three commitment roots | 216 + 368 + 96 |
| 59 initial claims and 15 reduction messages | 944 + 240 |
| Seven remainder coefficients | 112 |
| 22 rows and salts | 14,784 |
| Three paths per query | 48,576 |
| FRI tail | 49,192 |
| Canonical Norito frame | 53 |
| **Calculated framed opening** | **114,581** |

The first two rows occupy 1,864 bytes. The terminal includes the seven
residues, rows, paths and tail. Keeping those residues would leave only
2,600 bytes under the requested terminal cap. The 16 spare bytes in the
larger aligned transport allowance remain unused.

## History changes the available space

The 2,712-byte cap applies alongside the 5,120-byte complete monetary proof
cap. [policy.rs](policy.rs) counts lengths using the Norito prefix functions
for this layout. A compact statement includes every occupied 32-byte
head when restored, even if transport can inherit some of them.

| Sequential example | Heads at redemption | Full proof with 2,712 bytes | Maximum aligned terminal under both limits |
| --- | ---: | ---: | ---: |
| Three transfers, one Load | 10 | 5,099 | 2,712 |
| Four transfers, one Load | 12 | 5,163 | 2,664 |
| Ten transfers, four Loads | 29 | 5,707 | 2,120 |

Each of four wallets has eight event slots including Bootstrap. Each
reserves the last available event for redemption. A redeemed state
cannot send or receive again. The only peer states incorporated by a
credit are Send states. Thus a live history in a serial execution has
at most seven heads per wallet. Redemption can add one more.

For the last row, load 25 units at each of A, B, C and D. Transfer
one unit each time with zero fee, completing each acknowledgement
before the next request. The sequence is A→B, A→B, B→C, C→A, C→A,
D→B, D→C, A→D, B→D, C→D. Prefix union and append give D the lengths
(7,7,7,7) before it redeems. All four balances stay positive.
The full statement then has room for 2,125 terminal bytes if arbitrary
byte lengths are available. The current word layout fits 2,120 bytes
and leaves a 5,115-byte proof. One more word would require 5,123 bytes.

This is a size calculation over the wallet operations, without signatures
or a new proof. It assumes this statement representation and the fixed
1,864-byte prefix. A different representation needs its own count and
must still support offline history checks, replay rejection and settlement.

## Fixed challenges and privacy

For two inputs with the same S, translating each mask evaluation by
(1−τ)(Y−Y′)/τ keeps the blended values and D unchanged. This also
preserves all seven sumcheck pairs. At each point the differences in
the three lower components of the packed projection can be absorbed
by the lane-zero blinds in groups 55, 54 and 47. Their weight vectors
are triangular because the groups end with three, two and one live
slots respectively. This calculation assumes nonzero pivots.

A base polynomial of degree at most three realizes any pair of changes at
z and b when their conjugacy pairs are disjoint and non-real. Interpolate
a base line at z, then add its minimal polynomial times a line fitting
the residual at b. Further multiples of both minimal polynomials can
fit distinct queried fourth powers. Two full random groups with independent
extension weights can then cancel the remaining protected quotient
difference coefficient by coefficient.

These identities assume fixed challenges and fixed query positions.
They do not simulate commitments, prove hiding for adaptive Fiat–Shamir
transcripts, handle every correlation or certify quantum knowledge
soundness. The construction still needs independent review. No
cryptographic security conclusion follows from a circuit size or a
passing arithmetic test.

## Reproduction

From the experiment root, with the cached pinned crate and a fresh
directory outside the checkout, run

~~~sh
dir=$(mktemp -d)
python3.12 -B mobile.py --rank-two-study "$dir/stage"
cd "$dir/stage/wallet"
export RUSTUP_TOOLCHAIN=1.99.1 RUST_MIN_STACK=33554432 RAYON_NUM_THREADS=7
cargo test --offline --release --locked --lib recursive::packed -- --test-threads=1
cargo build --offline --release --locked --bins
target/release/control-wallet pin
~~~

A host build reached 23,551 then 23,929 and 23,929 gates at 32,768
rows with 228 public inputs. This checks convergence of the circuit
shape only. [Replay the field identities](replay.sh) with Lean 4.30.0
and leanchecker from this directory using
`bash replay.sh ../setup/Cube.lean`. The proof starts after the affine
reduction. [RankTwo](RankTwo.lean) proves the sumcheck updates.
[Packed](Packed.lean), [Assembly](Assembly.lean), [Reduction](Reduction.lean)
and [RankLayout](RankLayout.lean) connect the interleaving, quotient,
seven rounds and exact 207 plus 49 slot permutation.
[Translation](Translation.lean) checks the mask and triangular identities.
[Lift](Lift.lean) verifies simultaneous interpolation in quadratic coordinates.
The models do not prove the Rust implementation or the recursive protocol.

The optional [fixed-view test](view.rs) runs in the staged mask test
module. To exercise it, from this directory use the same temporary
directory as above after building the unmodified profile.

~~~sh
python3.12 -B ../../mobile.py --rank-two-study "$dir/view"
cp policy.rs "$dir/view/wallet/tests/rank_two_policy.rs"
(cd "$dir/view/wallet" && cargo test --offline --release --locked --test rank_two_policy)
cat view.rs >> "$dir/view/wallet/src/recursive/packed/mask_test.rs"
(cd "$dir/view/wallet" && cargo test --offline --release --locked --lib fixed_challenge_joint_mask_view)
~~~
