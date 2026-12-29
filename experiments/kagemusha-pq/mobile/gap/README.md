# Two-point check of the final multilinear evaluation

**Authentication remains open.** This experiment removes the explicit
aggregate response from the [column study](../columns/README.md).
The prover checks the coefficient identity locally. A separate reader
derives the two remaining target values. Neither can replace the existing
FRI proof. All acceptance, ancestry, signature and settlement checks
remain in force. No new packet is included in a signed record.

## Reproduction

Use the [monetary workflow](../monetary/README.md#running-the-experiment)
with `--gap-study` in a fresh directory. The monetary pin, four test
wallets and eight-event policy are unchanged. Before proving each
transition, the wallet pipes one bounded Norito request to a separate
invocation of itself in `derive-gap` mode. It checks the four returned
extension words against the private calculation. It saves no diagnostic
request or response.

For the sizing test use another fresh directory. Run from the experiment
root with Rust 1.99.1 and the locked offline dependencies.

```sh
umask 077
python3.12 -B mobile.py --gap-sizing "$NEW_PATH"
cd "$NEW_PATH/wallet"
RUST_MIN_STACK=33554432 cargo test --release --locked --offline --lib \
    recursive::whole:: -- --test-threads=1
RUST_MIN_STACK=33554432 cargo test --release --locked --offline --lib \
    wallet::tests::proved_payment_rejects_changed_ancestors_and_settlement_forks \
    -- --test-threads=1 --nocapture
```

Require the output markers `gap_parents verified_child=true exact_proofs=2`
and `whole_pair checked=true`. From the experiment root, run
`bash mobile/gap/formal/replay.sh` with Lean 4.30.0 and leanchecker
on PATH for the [arithmetic model](formal/README.md).

## What is committed before each challenge

The [point reduction](../point/README.md) supplies a masked base-field
table X of length n = 2²⁰, an extension point r with low bit first
and the claim y = Σᵢ Xᵢ χᵣ(i). Treat X as coefficients in increasing
degree. The [prover](gap.rs) draws eight fresh base words as the
coefficients of two polynomials P and Q of degree below four. Before
the first monetary challenge it seals the existing salted X digest and
all eight words under a new domain. The 48-byte source digest replaces
the previous 48-byte digest. It fixes a representation of F without
transmitting any coefficients.

```text
m    = n + 3
F(T) = P(T) + T⁴ X(T) + T^(m+1) Q(T)
G(T) = Σᵢ χᵣ(i) T^(n−1−i) = ∏ⱼ [rⱼ + (1−rⱼ) T^(2^j)]
F(T) G(T) = A(T) + y T^m + B(T) T^(m+1)
```

Both A and B must have degree strictly below m. The low pad product
ends at m−1. The high pad product begins at m+1. Consequently the
coefficient at m is the claimed multilinear evaluation. Multiplying
by each sparse binomial from high index to low takes a single product
buffer of 2n+7 extension words. The prover checks the omitted coefficient
and salts the concatenated A and B coefficients under a separate SHA-384
domain. A second algorithm checks the upper and lower triangles of
the convolution directly at both points.

The new challenger absorbs its domain, all 155 public words, the source
digest, r, y and the split digest in that order. It draws two extension
points z in succession. Earlier messages affect r and y. The new
challenger does not absorb the entire preceding tape again. Reject
base-field points, repeated conjugacy classes and zeros of G. For
each z the [reader](reader.rs) computes the outstanding target

```text
B(z) = (F(z) G(z) − A(z) − y z^m) / z^(m+1).
```

The separate process receives 1,624 bytes of derived statement data
and a framed packet in a canonical bounded request. It returns the two
challenges and the two B values. Both digests use eight 48-bit limbs.
Canonical extension words have two little-endian base limbs below the
Goldilocks modulus. The diagnostic fields never include a row, path,
matrix response, salt, wallet secret or coefficient vector.

## Size in the existing carrier

At 29 restored heads the previous point messages use 624 bytes,
leaving 610 bytes with the source digest already charged. The observed
standalone compact Norito packet takes 163 bytes. The complete reader
request is local IPC. The statement already follows from earlier
calculations and would not be sent again.

| Representation | Additional bytes | Left for authentication and remaining metadata |
|---|---:|---:|
| Split digest and four extension words inline | 48 + 64 | 498 |
| New packet in its own frame | 163 | 447 |
| Both point and new packets separately framed | 163 + 52 extra for point framing | 395 |

These are capacity calculations. An authenticated opening must bind
both points to the **same** F, A and B with their degree bounds and
the exact source encoding. A salted digest alone does not do this.

## Two-parent checks

The sizing build uses the point study's separate strided layout and
digest domain. It waits until the ordinary child proof verifies, then
matches each parent to one unique earlier verified capture using every
proof byte and all public inputs. The test measures the first qualifying
pair. It compiles the public routing without consulting any witness.
It partitions the address table into 38 disjoint buckets. The first
four slots provide the two initial folds. Each next interval supplies
two more entries of the partially folded table. The circuit checks
the 18 determinants per slot with one constrained inverse of their
product. The host compares every root and intermediate pair against dense
evaluation. The circuit exposes both final weights for comparison. Both host implementations still require
rank 78 for the original mask transformation.

The [projection compiler](monomial.rs) represents each intermediate as
a value multiplied by a product of distinct normalized axes. For a
high-only branch it records the new factor without a multiplication.
For a binary branch it factors out the low product L. The remaining
calculation is low + (H/L)·high, where H includes the current axis.
The compiler cancels common bits, reuses equal ratios and restores the
deferred products at all roots. Each inverse has an explicit circuit
constraint. The operation order and cache keys depend only on the
fixed index graph.

The [additional circuit](circuit.rs) takes its inputs directly from
each parent's preceding targets. It checks the split digest limb widths,
derives the two points, checks their exclusions and computes the pending
B values. The harness compares all public results with the private
reference before verifying a separate diagnostic FRI proof. It does
not put these computations or a new opening verifier into the recursive
monetary relation.

## Limits

The formal model proves the coefficient identity and a counting result
for wrong claims under explicit degree and prior binding hypotheses.
For fixed admissible points the eight fresh words map bijectively to
the four transmitted extension evaluations. This does not establish
joint hiding when the verifier also sees pad-dependent seals, derived
challenges, other messages or repeated payments. The host rank test
is still required. The circuit does not establish its equivalence to
the determinant conditions. No quantum Fiat–Shamir, knowledge soundness
or recursive composition result follows from these tests.

TODO: authenticate the six evaluations in both parents with no
additional trusted state. Rebuild the resulting monetary circuit to a
stable size and verify the whole offline chain, privacy and mobile costs
before considering any replacement for FRI.
