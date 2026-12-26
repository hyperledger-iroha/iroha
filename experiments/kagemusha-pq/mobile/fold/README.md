# A recursive terminal check against the original FRI commitments

This isolated profile takes the [ten tensor targets](../tensor/README.md)
to a single evaluation of a 22-variable multilinear polynomial. It checks
that evaluation against the original four PLONK oracle commitments in both
parent verifiers. The verifier reconstructs the fixed columns locally.
The authenticated rows and Merkle frontiers are still too large to ship.

This is a separate experiment from the [joint WHIR profile](../joint/README.md).
There is no WHIR root, proof or assumed receipt in this relation. Its
hiding claim would have to come from the original blinded and salted
FRI construction. Adaptive hiding and post-quantum soundness remain open.

## Evaluation and decision

For N = 32,768 let Pⱼ be the committed polynomials, in fixed, wire, product
and quotient order. Their widths are 47, 53, 10 and 16. Append two virtual
columns Z₀(gX), Z₁(gX) made from the first two product polynomials, where g
has order N. Their coefficients are gᵏ times the corresponding coefficients
of Z. The polynomial table now has 128 columns and N rows. The virtual
columns have no independent witness or root.

The [native verifier](rotated.rs) continues the transcript after absorbing
the ten tensor projections. It separates the domain with
`KP/ROTATED/FRI/1` and takes ten nonzero quadratic-field weights. It
combines the normalized projection weights on the raw evaluations
Y = (Pⱼ(z), Z₀(gz), Z₁(gz)) into one vector W. The initial sum is
the same combination of the ten targets. Seven degree-two sumcheck rounds
reduce the product W·Y to a point r. For each round check G(0)+G(1)
against the incoming sum, absorb the three coefficients before drawing
the challenge and check the last product with nonzero W(r).
The public claims determine all coefficients, so no sumcheck message
travels separately. The [recursive verifier](circuit.rs) performs the
same checks.

For z outside the subgroup, define S(z) = (zᴺ−1)/(z−1) and let
uᵢ = z^(2ⁱ)/(1+z^(2ⁱ)). The value of a coefficient column's multilinear
extension at u is Pⱼ(z)/S(z). Hence the terminal value at (u,r) is
A = Y(r)/S(z). Both code paths observe the 15 row coordinates, seven
column coordinates and A before sampling FRI alpha.

Let wⱼ = eq(r,j)/S(z), where eq is the multilinear Boolean equality
polynomial with low-bit-first indexing. The [FRI changes](backend.patch)
append the following two expressions, retaining the existing 126 + 2
checks in the tensor basis.

| Evaluation point | Polynomial to open | Claimed value |
| --- | --- | --- |
| z | ∑ⱼ₌₀…₁₂₅ wⱼ Pⱼ(X) | A − B |
| gz | w₁₂₆ Z₀(X) + w₁₂₇ Z₁(X) | B = w₁₂₆ Z₀(gz) + w₁₂₇ Z₁(gz) |

Both expressions have degree below N. The second uses S(z) because
it represents a rotation in the common table. The original shifted
tensor projections keep S(gz). Each new expression uses the original
polynomials before the tensor change of basis. The local vector of
weights gains α¹²⁶ times the corresponding w, and the shifted vector
gains α² times its w. With three shifted claims the FRI combination is

    α³ (R₀(x) − R₀(z))/(x − z) + (R₁(x) − R₁(gz))/(x − gz),

where R₀ and R₁ are the full α-weighted batches. In the sparse decoder
the same expressions reconstruct the omitted evaluations. Both
denominators and all four original commitment deadlines remain.
A false split preserving A changes both numerators. The [wallet
test](wallet.patch) interpolates G independently at 0, 1 and −1 on a
genuine Send, reconstructs the weights bit by bit and checks rejection
of each changed projection, each changed terminal and a compensating
pair of changes with frozen FRI challenges.

## Circuit costs

The [paired gate](paired.rs) consumes two adjacent pairs from each
vector. Nineteen quadratic-field slots use 38 routed wires. The first
generator computes the three accumulated coefficients. The second
waits for the transcript challenge to fold both vectors. Fourteen base
equations of degree two constrain the results. The final short pair
uses zeros. [Tests](gate_tests.rs) cover scalar and recursive evaluation,
changed wires, a proof of all rounds and the two-stage dependencies.

For every tree and parent, the [shared Merkle check](../root-pairs.patch)
hashes the final pair of the first path normally and saves its oriented
inputs (a,b) and constrained direction s. For later direction t the
quantity f = (s−t)² is zero for the same direction and one for the
opposite direction. Check the running digest against a+f(b−a) and the
supplied sibling against b−f(b−a), component by component. The ordered
inputs to the final compression are therefore identical. Cache slots
are local to one tree and one parent. All lower hashes, leaf data,
ordered query bits, sibling words and root checks are retained.

The sizing pass with a virtual inactive key uses 25,432 step rows and
160 rows for placement and public inputs. Rebuilding with the pinned
inactive key needs four additional rows for constants. The active
circuit therefore uses 25,596 rows before blinding, 7,072 blinding
rows and 100 padding rows for a total of 32,768. The [wire mask
study](../mask/README.md) checks this placement on the active circuit.
Expanded proofs use 131,554 bytes.
The wire format uses the existing tensor layout, with a different
circuit pin. There is no new public terminal field.

## Hard limit of this encoding

Even a hypothetical single distinct position among all 22 draws must
carry 664 bytes of initial private data with maximal salt sharing.
At least one 15-element extension opening per fold costs 720 bytes
when the last fold is sent. A single path per tree costs
32 × (3×21 + 17 + 13 + 9) = 3,264 bytes. With the 1,458-byte transcript,
four-byte occupancy and at least two 32-byte sender heads, the total is
6,174 bytes before standalone framing and signature.

For m distinct leaves of a depth-d binary tree, the number of siblings is
2 + ∑ᵢ₌₁…d−1 nᵢ − m, where nᵢ counts occupied prefixes. Since every nᵢ
is at least one, the frontier saves at most m−1 digests relative to a
single path. Each additional initial position costs 664 bytes and saves
at most 96 bytes over the three private trees. Each extra fold position
costs 240 bytes and saves at most 32. Thus the one-position calculation is
a lower bound while the last fold is sent. Omitting that fold requires
at least eight distinct final positions. Already eight initial rows cost
5,312 bytes. The 5,120-byte requirement fails in either case.
This bound is specific to these fields and this codec.

## Reproduce

From experiments/kagemusha-pq with the pinned crates cached, run

```sh
run=$(mktemp -d)
python3.12 -B mobile.py --fold-study "$run/stage"
cd "$run/stage/wallet"
export RAYON_NUM_THREADS=6 RUST_MIN_STACK=16777216
cargo test --release --offline --locked --lib --tests --example settlement
cargo build --release --offline --locked --bin kagemusha-pq-recursive
w=${CARGO_TARGET_DIR:-target}/release/kagemusha-pq-recursive
pin=10817542bd94221cadba620b59d945509565f198d2abff327b3f0691e6cebb3c
"$w" pin
"$w" prepare "$pin" "$run/setup.norito"
sha=$(shasum -a 384 "$run/setup.norito" | cut -d ' ' -f1)
"$w" run "$pin" 1 "$run/public" "$run/setup.norito" "$sha"
"$w" verify "$pin" "$run/public" "$run/setup.norito" "$sha"
```

These commands generate fresh local test identities and use the locally
approved setup. Verification takes only the public export and local
parameters. The signed histories, replay checks and settlement tests
are functional evidence. They cannot establish extraction, simulation,
quantum security or production custody.
