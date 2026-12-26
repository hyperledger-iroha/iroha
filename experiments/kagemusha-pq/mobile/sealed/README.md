# Joint commitment to two verified parent records

**Experimental. The child can open this commitment in the existing recursive
circuit. Authentication of the underlying coefficient tables still requires
the [padded opening](../padded/README.md).** This profile exceeds both size
limits. It is isolated from the operating wallet.

## Relation and transcript

Each parent verifier returns a record of 48 Goldilocks words. The first
24 encode the active or blank circuit key, fixed root, public input digest,
wire root, product root and quotient root. Next come the two quadratic
points z and gz, followed by both limbs of the ten ordered tensor evaluations.
The product root serves both points. Each parent has its own transcript.
Both the [native and circuit paths](wallet.patch) take these values from
the original tensor check. The circuit has no extra target-vector input.

The [commitment](pair.rs) is made by the child. Its message X concatenates
the wallet's previous record and the incoming record, in that order.
Inactive slots use the full blank relation with zero public inputs. Let
H be the configured four-word Poseidon2 hash. Each invocation starts
with the eight fixed words in `prefix`, with separate domains for the
randomness and message hashes. With independent field elements r and s
of lengths 16 and 19 respectively, compute

    B = H(prefix(true) || r)
    D = H(prefix(false) || X)
    T[i,j] = s[3+j−i]    for 0 ≤ i < 4 and 0 ≤ j < 16
    C = s || B || (D + T r).

The child circuit constrains r, both hashes and all 64 products. Native
generation uses fresh OS randomness and rejects noncanonical field words.
The 147 monetary public inputs and eight verifier-key words precede C.
The Norito opening `PrivatePairOpeningV1` contains its 27 words once, at the
front of its fixed field payload. The reader reconstructs the key locally
and restores the suffix before the proof transcript starts. The next child
checks the whole parent argument, including the public input hash covering
that suffix. The next holder does not need r.

The new circuit reaches 25,109 gates before finalization, up from 25,026,
and stays at 32,768 rows with 182 public inputs. The same verifier can
consume the return credit. The three measured signed payments occupy
129,964, 130,061 and 130,125 bytes. Each credit occupies 129,900 bytes.
The opening grew by 216 bytes. The wire still contains 165 extension claims,
22 initial queries, the hash paths and FRI. A child commitment arrives too
late to replace a parent's three earlier commitments to the source columns.

## Byte ledger

Each encoded opening has the same 126,469-byte layout. The largest
standalone proof in the three-transfer run was 126,941 bytes at redemption.
The third payment carried a 126,739-byte projection. It also carried
3,309 bytes of signature and 77 bytes of outer framing. Restoring its
public statement gave a 126,877-byte standalone Send proof.

| Opening component | Bytes |
| --- | ---: |
| Pair seed, randomness hash and masked digest | 216 |
| Phase and FRI roots | 192 |
| Evaluation claims | 2,640 |
| Queried public rows, private rows and salts | 9,504 |
| Source paths | 64,768 |
| FRI values | 16,896 |
| FRI paths | 31,680 |
| Final coefficients and nonce | 520 |
| Norito opening wrapper | 53 |

Even subtracting every path and the initial queried rows with their salts
leaves 20,517 bytes in the opening. Subtraction is a budget calculation
only. Verification still needs every one of those fields. For this run's
largest proof, unchanged outer framing leaves only 4,648 bytes for the
entire encoded replacement opening.

## Scope of hiding

For ideal independent uniform sampling in the field of order p, consider
only the 27 public words. For every nonzero difference of two possible r
vectors, the [Toeplitz bijection](Toeplitz.lean) makes the image uniform
over four field words when s varies. Fixing any output leaves exactly
15 seed coordinates free. This follows by taking the first nonzero
coordinate and solving four triangular equations.

Let m = p⁴, N = p¹⁶ and M be the number of possible B values. Conditioned
on a fiber of size k of B, r is uniform on that fiber. Averaging over s,
the collision probability of T r is 1/k + (1−1/k)/m. Averaging over B gives
E[1/k] = M/N. Cauchy–Schwarz gives distance to an independent uniform
four-word pad at most ½√((m−1)M/N), with both s and B public. Translation by
D preserves distance. For two fixed messages, the triangle inequality and
M ≤ m give an upper bound of p⁻⁴√(1−p⁻⁴) on the statistical distance of C.
This is the finite-field form of the [generalized leftover hash lemma,
Lemma 2.4](https://arxiv.org/pdf/cs/0602007#page=11). The Lean proof
checks the bijection, including the native and circuit indices.

For a fixed C, two distinct openings with differing r would yield a collision
in the randomness hash. Equal r and differing X would yield a collision in
the message hash. This conditional observation about ordinary binding does
not establish extractability, collapsing or quantum soundness of the proof.

**TODO:** Prove the complete transcript private under adaptive reuse of
parent proofs, account for publication conditioned on prover success and
prove recursive knowledge soundness. The distance bound covers the bare
commitment only. The public claims, prior observations, visible history
and proof randomness require separate analysis. The bounded history,
authority model and hardware qualification remain unchanged.

## Reproduce

From `experiments/kagemusha-pq`, use a new directory and the locked local
Cargo cache. The pin below identifies the isolated test circuit.

```sh
set -eu
out=$(mktemp -d)
python3.12 -B -m unittest test_mobile
python3.12 -B mobile.py --sealed-study "$out/src"
export CARGO_TARGET_DIR="$out/target" RUST_MIN_STACK=33554432 RAYON_NUM_THREADS=7
cd "$out/src/wallet"
cargo fmt --check
cargo test --locked --offline --release --lib --bin kagemusha-pq-recursive -- --test-threads=1
cargo build --release --locked --offline --bin kagemusha-pq-recursive
exe="$out/target/release/kagemusha-pq-recursive"
pin=b7a65e58148001be73efee371e34c2b03b98fa450b90c23cca558d82bc3de6bd
"$exe" pin | grep -F "pin=$pin "
"$exe" run "$pin" 1 "$out/records"
"$exe" verify "$pin" "$out/records"
```

Run the two proof checks here with Lean 4.30.0 and Std.

```sh
export LEAN_PATH=$(mktemp -d)
lean -j2 -DwarningAsError=true -o "$LEAN_PATH/Toeplitz.olean" Toeplitz.lean
leanchecker -v Toeplitz
lean -j2 -DwarningAsError=true Axioms.lean
```
