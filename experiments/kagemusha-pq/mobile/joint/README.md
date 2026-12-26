# One hiding WHIR opening for a signed Send

This experimental profile checks one [Plonky3 hiding WHIR](https://docs.rs/p3-whir/0.8.0/p3_whir/pcs/zk/index.html)
opening in each signed Payment. The cyclic proof binds the commitment and
reconstructs the full terminal statement in both parents. The offline
recipient and the public auditor check the actual WHIR proof natively.
The cyclic proof still uses the [tensor FRI verifier](../tensor/README.md).
The profile fails both size gates. Keep it outside operating wallets.

## Reproduce

Use a new directory outside any checkout. The staging tool checks both
registry archives, applies the [shared path constraints](../root-pairs.patch),
the [proof changes](backend.patch), the [adapter changes](adapter.patch)
and the [wallet changes](wallet.patch) to an isolated tensor build. It
does not install the four separate opening records of the hiding study.

```sh
# In experiments/kagemusha-pq, with the locked crates cached
run=$(mktemp -d)
python3.12 -B mobile.py --joint-study "$run/stage"
cd "$run/stage/wallet"
export RAYON_NUM_THREADS=6 RUST_MIN_STACK=16777216
cargo test --locked --offline --release -p whir-adapter
cargo test --locked --offline --release --lib --tests --example settlement
cargo build --locked --offline --release --bin kagemusha-pq-recursive
w=${CARGO_TARGET_DIR:-target}/release/kagemusha-pq-recursive
pin=ff84a2b2a1fba534ab8d5100c05f3476ceaeff962c3cf1dd9f195e57bfcaf08a
"$w" pin
"$w" prepare "$pin" "$run/setup.norito"
sha=$(shasum -a 384 "$run/setup.norito" | cut -d ' ' -f1)
"$w" run "$pin" 1 "$run/public" "$run/setup.norito" "$sha"
"$w" verify "$pin" "$run/public" "$run/setup.norito" "$sha"
```

The second process rebuilds the fixed columns locally from the approved
setup. The sample roster and keys belong only to this disposable test.
The independently approved circuit digest and whole-file setup hash must
come from a trusted local source. A peer cannot choose them.

## Commitment and challenge order

The [prover](hiding.rs) uses the same Goldilocks coefficient arrays as
the active or inactive PLONK proof. For N = 32,768 it concatenates 47
fixed columns, 53 wires, 10 products and 16 quotient pieces. With g the
PLONK generator of order N, it appends two copies of the Z columns with
coefficient k multiplied by gᵏ. Evaluating these at z gives Z(gz).
There are exactly 128 × N original or derived cells. The first 15 bits
index the coefficient and the top seven index the column.

All original commitment deadlines are unchanged. Before drawing zeta
(z), the prover absorbs eight canonical words of the joint commitment
after the quotient cap. Fresh OS-seeded hiding randomness is consumed per
commitment. The WHIR prover receives its private state by move and opens it
once for a signed Send. Small arithmetic conformance tests may use a wider,
shorter table padded to a supported power of two. Both wallet roles check
the fixed 128-column layout.

The striped salt test first requires the oversized generic 143-wire,
80-routed-wire fixture to fail at the 2²²-cell limit. Its positive case
uses 64 routed wires with the same 143 witness columns, circuit degree,
blinding and FRI parameters. It verifies two independent proofs, reconstructs
the three phase salts and checks rejection of each altered salt. The wallet
retains 53 wires and 40 routed wires.

After absorbing the raw openings and all ten normalized tensor values,
fork the challenger under `KP/JOINT/SUMCHECK/1`, observe the root and
draw ten nonzero weights λ. Let Y be the 126 local and two shifted raw
evaluations. Embed each original functional Lᵢ in these slots, retaining
its original normalization. W = ∑ λᵢ Lᵢ satisfies

    Σ λᵢ targetᵢ = Σⱼ Wⱼ Yⱼ.

Seven public sumcheck rounds fold adjacent pairs, low bit first. For
pairs (a,b) and (c,d), sum the products
(a + X(b−a))(c + X(d−c)) to obtain G. Check G(0) + G(1) against the
previous claim. Absorb the three coefficients in ascending order before
drawing r. Fold both vectors at r and continue with G(r). The
[recursive code](circuit.rs) computes G(0), G(1) and the leading
coefficient directly, then obtains the linear term by subtraction.
Require the final W to be nonzero and check the terminal product.

Set aᵢ = z^(2ⁱ) for 0 ≤ i < 15. The row point is uᵢ = aᵢ/(1+aᵢ).
The normalizer S(z) = ∏(1+aᵢ) = (zᴺ−1)/(z−1) is checked with the
subgroup exclusion. The terminal claim is the folded Y divided by S(z)
at (u, r). The two virtual columns also use S(z) here. Their earlier
tensor targets used S(gz). Every coordinate and the answer are
reabsorbed into the main native and recursive transcripts before FRI
alpha. No extra sumcheck messages or evaluation witnesses are sent.
The WHIR adapter reverses axis order for Plonky3 and embeds a+b√7 as
(a,0,b,0) in the quartic field with X⁴=7.

## Size and scope

The [signed transport](joint.rs) restores the canonical standalone proof
from the request and transfer. It authenticates that entire proof before
opening the nested record. The nested record occupies the end of the
projected transcript. The standalone version restores a further 65-byte
statement. A missing record, wrong arity, noncanonical field, wrong
evaluation or failed WHIR verification aborts acceptance. The original
FRI proof still has its own length and shape checks. Each transfer field
is bounded at 1 MiB, the frame at 2 MiB.

The 22-variable profile uses fold widths 6, 5, 5, leaving six variables.
The adapter retains a target of 144, the Johnson bound, no grinding
credit, query counts 336, 75 and 60, and 103 mask queries. It checks
the library's base-case report. There are 511,000 fixed payload bytes
including 78,080 blinded terminal bytes. Fourteen frontier counts take
28 bytes and the Norito wrapper takes 57. Each sibling adds 64.
At depth i at most min(2ⁱ,q) nodes can be occupied by q paths. Counting
missing children over all levels gives at most 8,203 siblings across
these trees. The codec test checks the 1,036,077-byte upper bound and
the restored transcript bound. Even without siblings, this encoding
cannot meet the 5,120-byte proof budget.

The joint root contributes to the Fiat–Shamir transcript of both parents.
A child verifies neither the WHIR row openings nor their authentication
paths inside its circuit. The prover constructs the rotation honestly
and the verified evaluation agrees at the derived point. A proof of
table identity, adaptive joint hiding, knowledge soundness, quantum
Fiat–Shamir composition and recursive extraction is still needed.
The [honest-verifier hiding construction](https://opencryptology.org/2026/391)
and a library error report do not establish these properties for the
combined wallet.
