# Two tensor queries from the transmitted transcript

This experimental build tests the [four-block relation](../quotient/README.md)
alongside the pinned FRI wallet. **No public opening is implemented.**
A recipient can reconstruct the two queries. Only the prover has the
coefficients and salts to check their answers. Neither the local comparison
nor the separate process can authorize a transfer.

## Reproduce

Use the [monetary instructions](../monetary/README.md#running-the-experiment)
with `--twin-study` and a fresh private directory. Use the independently
approved circuit pin and fresh test identities. Keep all diagnostic inputs
local. There is no joint hiding proof for the transcripts. The wallet
also runs the shifted-quotient comparison on a different pair of points.
Neither set of diagnostic bytes enters the signed records.

To compile the next relation, use a second fresh directory. The commands
below assume the experiment root, Rust 1.99.1, the locked offline
dependencies and Lean 4.30.0 with leanchecker.

```sh
umask 077
bash mobile/twin/formal/replay.sh
python3.12 -B mobile.py --twin-sizing "$SECOND_PATH"
cd "$SECOND_PATH/wallet"
export RUST_MIN_STACK=33554432
cargo test --release --locked --offline --lib recursive::whole:: -- --test-threads=1
cargo test --release --locked --offline --lib \
  wallet::tests::proved_payment_rejects_changed_ancestors_and_settlement_forks \
  -- --test-threads=1 --nocapture
```

## Public reconstruction

[Both builds](alignment.rs) use the same private copy-class permutation,
strided source hash domain and verified gate order. The [reader](public_reader.rs)
requires a canonical compact Norito version-1 frame. It checks the exact
length, field encodings, digest widths and round trip. The body contains
the following fields in order.

| Field | Count | Bytes |
|---|---:|---:|
| Statement and pinned key | 155 base words | 1,240 |
| Source seal | 8 six-byte limbs | 48 |
| Masked rounds | 15 × 8 extension words | 1,920 |
| Masked wires | 53 extension words | 848 |
| Point reduction | 39 extension words | 624 |
| Split seal | 8 six-byte limbs | 48 |

The body is 4,728 bytes. The measured diagnostic frame is 4,780 bytes.
The statement travels in this local request to make it self-contained.
The inlined proof contribution apart from that statement is 3,488 bytes
before authentication, history and carrier overhead. The requested
opening cap remains 498 bytes.

The [child command](process.rs) reads the approved public setup of the
specified length and then a bounded request on standard input. The
trusted caller supplies the circuit digest and setup SHA-384 separately.
The child checks the inactive proof and all eight active key words,
rebuilds the routing plan and derives the public query, projection,
point reduction and both tensor targets. No challenge, query result,
witness or salt is supplied by the caller. The reply encodes 23 axes and
one target per evaluation, 768 bytes plus 52 bytes of framing. The parent
compares the entire canonical reply. This exercises a new process with
shared arithmetic code. The reply carries the two obligations. No
acceptance bit is returned.

## Private simultaneous check

Let u and v be the two unchanged, distinct extension challenges.
In E[T] modulo (T−u)(T−v), represent each remainder by a + bT.
The descending Horner step with coefficient c maps (a,b) to
(c−uvb, a+(u+v)b). This ring has zero divisors. In particular, T−u
can vanish at the first point while remaining nonzero at the second.
Both coordinates must agree. The [Lean proofs](formal/README.md)
establish exact equivalence to the two evaluations with no random mix.

The [streaming check](residue.rs) rehashes both sealed inputs. Put
n = 2²⁰, m = n+3, W = 2n and δ = W−m. In the honest encoding the
second block is zero. The two split blocks are shifted A and unshifted
B. Compute H from the 20 public weights and test in the quotient ring

    H F = T^δ A + T^(W+1) B + T^W y
    H = T^δ ∏ᵢ (rᵢ + (1−rᵢ) T^(2^i)).

For F, A and B together this visits n+8 + 2m = 3,145,742 coefficients
without allocating another four-block table. The original convolution,
masked reduction, salts and comparison study still consume memory.
The full tensor fold remains a test reference. No remainder is sent.
The correspondence proof covers the algebra only. Public binding of
the two inputs at their different transcript stages, zero knowledge,
degree enforcement and post-quantum soundness remain open.

## Recursive test

The [second reduction](successor.rs) uses the original verified Receive
and the exact two parent records. The diagnostic circuit exposes the
147 child statement words and eight original key words. It checks
all 1,478 additional registers against native computations via the
local witness. Those comparisons supply test evidence only. The
separate diagnostic proof uses its own key and never enters the wallet.

The test extracts the pre-finalization routing plan of this new circuit,
substitutes all known columns, and uses fixed zero targets for unused
private capacity. It checks that their query coefficients are zero.
It generates a fresh masked tape from the actual witness and replays both
tensor queries. It then compiles a further parent slot from the new graph
and compares the 38 projected roots to a dense calculation. The
`successor_slot` count records synthesis before blinding and padding.
The test also generates the next slot's witness. It checks all pre-build
gate residuals and compares the projected weights, reduced value, all
20 coordinates, both sets of axes, targets and seal words with native
arithmetic. This last pass omits polynomial commitments. Only the first
linked circuit is proved and verified in this test.
A common key and stable routing across all transaction roles, with
both authenticated openings, remain required for recursion.
