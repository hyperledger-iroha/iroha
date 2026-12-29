# Checking a masked multilinear evaluation with column images

**Rejected for the wallet.** The response body alone takes 1,945,616 bytes.
The [point reduction](../point/README.md) leaves 610 bytes at 29 restored
heads with the 48-byte seal retained. This experiment keeps the actual
FRI proofs in both monetary parent slots. Only the experimental prover
runs the additional equation. It does not add a payment format, a
settlement rule or a security parameter set.

## Reproduction

Use the [monetary run instructions](../monetary/README.md#running-the-experiment)
with `--column-study` and a fresh directory. The release binary checks
each equation locally and pipes its bounded Norito frame to a fresh
invocation of itself in `check-column-equation` mode. That mode reads
one frame on stdin. The [separate implementation](reader.rs) has no
private vector, witness, masks, salt or wallet keys. The caller checks
that the statement matches the actual reduction. The process checks
only the statement in the frame. Never accept the result as evidence
of an authorized transfer. No diagnostic frame is saved.

The sizing run is a different stage. It uses the strided private
ordering from the point study and a distinct seal domain. From the
experiment directory, with Rust 1.99.1 and the offline dependencies
available, run

```sh
umask 077
python3.12 -B mobile.py --column-sizing "$NEW_PATH"
cd "$NEW_PATH/wallet"
RUST_MIN_STACK=33554432 cargo test --release --locked --offline --lib \
  wallet::tests::proved_payment_rejects_changed_ancestors_and_settlement_forks \
  -- --test-threads=1 --nocapture
```

Run `cargo test --release --locked --offline --lib column_packet::`
in either staged wallet for the reader vectors and codec limits. With
Lean 4.30.0 and leanchecker on PATH, run `bash mobile/columns/formal/replay.sh`
from the experiment root. See [proof scope](formal/README.md).

## Data and challenge order

The [prover](columns.rs) uses the existing 2²⁰-word masked Goldilocks
table X. Write E = F[ω]/(ω²−7). Each column xᵢ contains the little-endian
bytes of 1,024 canonical F words followed by 1,152 fresh uniform byte
samples. A public 128 by 9,344 matrix A is expanded from SHA-384
counter blocks, rejecting words outside F. Uᵢ = Axᵢ. The domain-separated
SHA-384 of the canonical column images replaces the 48-byte seal before
any transcript challenge. The old salted digest is only a private
consistency check.

The point reduction still checks all 173 outer and 39 terminal messages.
For the derived point, let β and α be the multilinear basis weights of
the low and high ten coordinates respectively. Define

    L(x) = Σₖ βₖ Σ_{b=0}^7 256ᵇ x[8k+b]
    y    = Σᵢ αᵢ L(xᵢ).

The [ring computation](seven.rs) also checks y using all private words.
It embeds ω as 2⁴⁸(1−2t+2t²+2t⁴), with t = X¹⁶ in F[X]/Φ₂₂₄.
It contracts the high coordinates first and reads one coefficient of
the product of the remaining vector with the reversed weights. This
cross-check supplies no authentication.

1. Sample sixteen integer masks rⱼ in [−B−J,B+J) per coordinate,
   with B = 2⁴⁷ and J = 1,024 × 255². Set ηⱼ to 256ʲ for j below 8
   and ω·256^(j−8) otherwise.
2. Compute Tⱼ = Arⱼ and γ = Σⱼ ηⱼ L(rⱼ). Hash the preceding public
   context, seal, point, y, T and γ. The context covers the 155
   public inputs, seal limbs, all masked messages and the weighted
   target. Derive a nonzero λ in E by canonical rejection with up to 32
   draws. Failure aborts.
3. Let cⱼᵢ be byte j of λαᵢ in the canonical two-word encoding.
   Form zⱼ = rⱼ + Σᵢ cⱼᵢ xᵢ over the integers. Discard the entire
   attempt on any coordinate outside [−B,B). Stop after 64 attempts.
4. The reader recovers Tⱼ = Azⱼ − Σᵢ cⱼᵢ Uᵢ and
   γ = Σⱼ ηⱼ L(zⱼ) − λy. It checks the seal and recomputes λ.
   The key identity is Σⱼ ηⱼ cⱼᵢ = λαᵢ. The tail contributes to T
   and never to L.

The [bounded codec](column_packet.rs) carries U in column order, λ
and the row-major responses z+B as six-byte unsigned integers. Both
field coordinates are canonical little-endian u64 values. Counters
and domains are fixed by the source. The zero-knowledge properties of
this experiment have not been established. Keep even the diagnostic
frames private.

| Item | Bytes |
|---|---:|
| 1,024 images of 128 field elements | 1,048,576 |
| Challenge | 16 |
| 16 × 9,344 biased responses | 897,024 |
| Opening body | 1,945,616 |
| Statement for the standalone reader | 432 |
| Norito overhead, including version | 63 |
| Measured frame | 1,946,111 |

The body exceeds the allowance by 1,945,006 bytes. For even a much
cheaper single-layer format sending one F word per column and one per
entry of a dense aggregate, splitting the table into C columns costs
at least 8(C + 2²⁰/C) ≥ 16,384 bytes. This accounting excludes every
authentication and hiding expense. It applies only when both vectors
are explicit. A different proof can avoid that format.

## Two verified parents

The [sizing patch](sizing.patch) retains a capture only after the
unmodified FRI verifier accepts its proof. The first verified two-parent
child uses exact proof bytes and all public inputs to find each earlier
capture. Missing, ambiguous and identical parent statements are rejected.
The diagnostic proof replays the pinned reductions, including the public
wiring calculation, on these two captures.

For each parent the [continuation](scalar.rs) constrains the nonzero
challenge, all 149,504 biased response words and the scalar equation.
Each word uses 24 base-four digits. A fixed-length Poseidon2 hash of the
tag, challenge and all biased words is compared with the native result.
The circuit sums the two 8 by 8 blocks of byte weights per table row,
subtracts B(Σ_{j=0}^7 256ʲ)² from each and folds at the first ten
coordinates of the same derived point. The two resulting γ values
must match the masks' original scalar images. All 1,286 public field
elements are compared to the host values. This extra hash is a diagnostic
check only.

The measured builder uses 469,430 gates before padding. The two sets of
range checks alone cost 299,008 rows, already exceeding 32,768. The
matrix equations, SHA-384 transcripts, challenge derivation for λ and
the point reduction's rank and minor checks still run on the host.
The sizing circuit requires a separate FRI proof. Its inputs are
diagnostic outputs and must never be used as parent receipts.

TODO: replace the explicit image and response vectors with a reviewed,
hiding opening. Establish knowledge soundness, adaptive transcript
privacy and quantum security. Authenticate both openings and all
guards inside the actual monetary circuit, recompute its routing
and demonstrate a recursive fixed point before changing any verifier.
