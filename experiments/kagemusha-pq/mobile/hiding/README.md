# Hiding WHIR measurement on a signed Send

This isolated build uses [Plonky3 HidingWhirPcs 0.8.0](https://docs.rs/p3-whir/0.8.0/p3_whir/pcs/zk/index.html)
on the four actual coefficient tables of the first Send in the
[two-parent experiment](../tensor/README.md). Both legs, credits and
redemptions retain all the ordinary tensor checks. The four additional
roots and proofs are outside the signed transaction. They cannot authorize
payment or serve as recursive parents.

## Reproduce

Use a fresh external directory and an offline Cargo cache containing the
locked dependencies, including one archive each for qp-plonky2 1.6.0 and
p3-goldilocks 0.8.0. From `experiments/kagemusha-pq` run

```sh
set -eu
umask 077
OUT=$(mktemp -d)
python3.12 -B mobile.py --hiding-study "$OUT/stage"
cd "$OUT/stage/wallet"
export CARGO_TARGET_DIR="$OUT/target" RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216
cargo test --locked --offline --release -p whir-adapter
cargo test --locked --offline --release --bin kagemusha-pq-recursive
cargo build --locked --offline --release --bin kagemusha-pq-recursive
```

Continue with the [tensor commands](../tensor/README.md#reproduce) starting
at the assignment of `w`. Use the binary from this build for both `run` and
`verify`. The latter requires the regular public exports plus
`roots.norito` and `whir0.norito` through `whir3.norito`. Expect
`verified_whir_tables=4 ten_targets=true` and both verified legs. Keep all
outputs local to disposable test identities.

## What is measured

The [hook](hiding.rs) commits at the corresponding proving phases,
before the original PLONK caps enter the transcript. Each commitment has
its own random source and is consumed once. A clone of the wallet
transcript supplies the two sets of points. Column j occupies entries
j·32,768 through (j+1)·32,768−1. Missing columns are zero.

| Record | Columns | Padded | Variables | Row points in request order |
| --- | ---: | ---: | ---: | --- |
| 0, wires | 53 | 64 | 21 | ζ, ζ |
| 1, products | 10 | 16 | 19 | ζ, gζ, ζ, gζ |
| 2, quotient | 16 | 16 | 19 | ζ, ζ |
| 3, fixed | 47 | 64 | 21 | ζ, ζ |

The products use one commitment. The shifted requests zero the upper
three column coordinates. The [adapter](src/lib.rs) reverses coordinate
order for lexicographic evaluation, embedding a + b√7 as a + bX² in
the Goldilocks extension with X⁴ = 7. The [field overlay](goldilocks.patch)
provides this basis locally. Tests cover arithmetic, roots, the generator,
point order and dimensions.

The distinct WHIR transcript uses Poseidon2 of width 16 with eight-word
digests. The configuration requests a 144-bit target, JohnsonBound, no
grinding credit, folds of 6, 5 and 4 bits, and log inverse rates 1, 4
and 6. The realized query counts are 336, 75 and 101 for 19 variables,
or 336, 75 and 60 for 21 variables. Each mask uses 103 queries. These
are library inputs and derived counts. They establish no end-to-end
security level. The wallet keeps its original grinding and FRI queries.

In a new verifier process the [wallet](wallet.patch) verifies the signed
request and payment and derives all ten values from the verified openings.
The [bounded Norito reader](src/wire.rs) uses the pinned schedule for row
counts and dimensions. It preserves repeated draws, bounds frontier
lengths, checks canonical words and consumes every byte. The manifest
limit is 1,024 bytes and each diagnostic record is limited to 4 MiB.
The verifier checks the expected values and verifies each WHIR proof
against its manifest root. Agreement at these points gives no proof of
equality between the complete tables behind two different commitments.

## Why this representation exceeds the limit

For a table of n variables let K be the sum of the fold widths in bits.
The [decoder](src/wire.rs) reads a terminal blinded message of length
2^(n−K). Each folded variable contributes one blinded sumcheck mask,
including at least three message elements and at least 22 randomness
elements under the adapter's minimum query policy. Every element uses
four eight-byte limbs. Even ignoring all queries, paths, commitments,
switch masks, other randomness and framing, these two arrays cost at least

```text
32 · (2^(n−K) + 25K) bytes.
```

The regression test minimizes over every integer 0 ≤ K ≤ n, even ones
the library might disallow. The minimum for n = 19 is 12,224 bytes at
K = 14. For n = 21 it is 13,824 bytes at K = 16. Each exceeds 5,120
bytes for a **single** table. The configured terminal reveals are 74,464
and 74,688 bytes respectively. The [ledger](src/ledger.rs) charges
these once inside the scalar total. This bound applies to the stated
encoding and mask policy. It says nothing about other commitment schemes.

TODO: a replacement must change the terminal argument as well as the
row openings. It must bind all prior commitments at their causal phases,
authenticate the approved fixed table and compose inside both parents.
Joint adaptive hiding, extraction, proximity, quantum Fiat–Shamir and
recursion remain open. No production or device qualification follows
from this measurement.
