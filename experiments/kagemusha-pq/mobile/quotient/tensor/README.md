# A single tensor read at each of two points

Run `./replay.sh` with Lean 4.30.0 on PATH. The script reads
`Gap.lean`, `Weights.lean` and `Roots.lean` from
[`../../gap/formal`](../../gap/formal). The optional first argument
overrides that directory for isolated replay. Every module is built
with warnings as errors and replayed by `leanchecker`.

## The coefficient

[Pivot](Pivot.lean) works over an arbitrary field. Set n = 2²⁰,
W = 2n, m = n + 3 and δ = W − m. Use the original padded F and
the reversed weights G from the gap calculation. Define H = T^δ G.
Each of F, C, A′ and B′ occupies W coefficients, in increasing degree.
The test polynomial is

```text
R = H(F + T^(W+1) C) − A′ − T^(W+1) B′ − T^W y.
```

`pivot` proves that the coefficient at W is the coefficient at m in
FG minus y. Only A′ needs a width bound for this identity. Both high
blocks start strictly above W. `pivot_mle` identifies the coefficient
with the original multilinear evaluation minus y.

`honest` sets C = 0, A′ = T^δ A and B′ = B for the original honest
split A and B. All four blocks fit and the check holds at every point.
`honest_cubic` proves an additional option. For any C of degree at most
three, set B′ = B + HC. Since H has degree at most W − 4, HC still fits
the fourth block. The two extra terms cancel in the read.

## The tensor

[Separable](Separable.lean) defines the flattened coefficient table and
a tensor contraction with the following factors, low bit first.

| Bit | Weight for 0 | Weight for 1 |
|---|---:|---:|
| j from 0 through 20 | 1 | t^(2^j) |
| 21 | 1 | t^(W+1) |
| 22 | H(t) | −1 |

`one_tensor` proves that the contraction on the contiguous blocks
F, C, A′, B′ equals t^W y exactly when R(t) vanishes. This formulation
uses arbitrary pairs of field weights. It requires no normalization or
division by a sum of weights.

## Counting assumptions

The table, point weights and y are fixed before the two draws. F must
be the original padded source. The other three blocks may be arbitrary
polynomials of degree below W. `error_bound` then gives the
bound degree R ≤ d = 3W − 4 = 6,291,452. The largest possible term
comes from T^(W+1) HC.

For a wrong y, `read_count` bounds the number of accepted ordered pairs
of distinct draws by d(d − 1). It permits additional point rejections.
For two independent uniform draws from a set of size N with rejection
counted as failure, the corresponding probability bound is d(d − 1)/N².

The argument assumes authentication of the same table at both reads
and binding of F to its original representation. It supplies no opening
proof and establishes no hiding property, transcript security, circuit
correspondence or recursive verification.
