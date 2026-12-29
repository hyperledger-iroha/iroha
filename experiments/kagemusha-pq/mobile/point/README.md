# From a linear read to one multilinear evaluation

The [monetary study](../monetary/README.md) reduces the active circuit,
including the two FRI verifiers, to a weighted sum of 983,704 private
Goldilocks words. This experiment converts that sum into one evaluation
of a masked table on 20 variables. **The verifier still needs an
authenticated opening of that evaluation.** The wallet continues to
require both existing recursive proof slots, signatures and settlement
rules. The diagnostic uses fresh randomness, runs in memory and has no
payment acceptance interface.

## Running it

Use the [monetary study procedure](../monetary/README.md#running-the-experiment)
with `--point-study` in place of `--monetary-study`. The wallet pin and
the four-wallet, eight-event experimental policy are unchanged. Use a
fresh output path for each build. The optional sizing run from the
experiment directory uses another isolated stage.

```sh
umask 077
python3.12 -B mobile.py --point-sizing "$NEW_PATH"
cd "$NEW_PATH/wallet"
RUST_MIN_STACK=33554432 cargo test --release --offline --locked --lib \
  wallet::tests::proved_payment_rejects_changed_ancestors_and_settlement_forks \
  -- --test-threads=1 --nocapture
```

With Lean and leanchecker 4.30.0 on PATH, run
`bash mobile/point/formal/replay.sh` from the experiment root. It checks
the pinned source dependencies and rebuilds everything in a fresh
temporary directory. The [model](formal/README.md) lists the hypotheses.

## What the messages establish

Let F be Goldilocks and E its quadratic extension with ω² = 7. Given
the original word vector x, query w and claim y, [the encoder](point.rs)
reserves 92 positions in a 2²⁰-entry base-field table X. Each fresh
base-field pad is either ignored by the decoder or added to one of two
anchor cells when decoding. Encoding subtracts the same pad from its
anchor. The public table G puts the corresponding anchor weight or zero
at each reserved position. Thus ⟨G,X⟩ = ⟨w,x⟩ for every choice of pads.
The two anchor weights are C and ωC, with C nonzero. The digest covers
the entire encoded table and a fresh salt before the first challenge.
This local binding check requires the complete table.

Nineteen quadratic product rounds use two extension elements each.
Each sends the value at zero and the leading coefficient. The incoming
sum fixes the value at one. With two cells remaining, the last message
u = X₀ determines v = (y − G₀ u)/G₁ using the current claim y. A final
challenge t fixes the evaluation (1 − t)u + tv. The public reducer
returns the resulting point and scalar. The local prover checks that
scalar by a separate tensor contraction on X.

The implementation rejects excluded challenges, zero terminal weights,
singular projection minors and any rank below 78. The separate
[arithmetic reader](reference.rs) uses its own field arithmetic to
rebuild G, check the rank and derive the scalar at the supplied
challenges. It receives neither private words nor pads. Its diagnostic
buffer is local and is never sent to a wallet.

The 39 words occupy **624 raw bytes**. The measured, standalone bounded
Norito frame takes **676 bytes**. At 29 restored heads, the existing
carrier has 1,234 bytes left after the earlier 2,816 raw bytes and
framing. Direct inclusion would leave 610 bytes for the opening and
all additional metadata. Nesting the diagnostic frame would leave 558.
Replacing the 48-byte digest would give 658 or 606 bytes for the entire
new commitment and opening. These are capacity calculations. The
diagnostic is absent from signed records.

## What the two-parent test measures

The sizing test numbers the private copy classes to group repeated
Poseidon2 wire positions. It verifies that the remapping is a permutation
and checks the original target of every private occurrence. A separate
digest domain distinguishes this test layout. Both parent captures come
from actual verified wallet operations.

* The [subcircuit](sizing.patch) computes both weighted targets, replays
  both challenge streams and computes each terminal point and scalar.
  Both weight targets in each slot are connected to the output of the
  compiled routing calculation. The host independently derives them
  with a dense public table fold and checks all public inputs. The
  test proves this computation with a separate FRI proof. The minor
  and matrix-rank checks run on the host.
* The [projection compiler](project.rs) checks the two weights on both
  tapes using a sparse graph. For each row i and wire j referring to a
  private cell a, the contribution is γⱼ χᵣ(i) χᵤ(a mod 2¹⁹) to output
  ⌊a/2¹⁹⌋. Here u contains the first 19 coordinates of the new point.
  Identical subtrees share one computation. The tail includes every
  outer mask and every labeled duplicate.
* The [regular part](stride.rs) uses three blocks of 7,471 rows and
  addresses 128(k+2)+s. A small binary carry and borrow computation
  contracts the row and address weights over k. Fixed cells, aliases
  and differences from the template receive explicit signed corrections.
  Row and address coordinates x exclude one. Write each basis as
  the common product of (1−x) times the monomial with selected factors
  x/(1−x). The resulting sparse recurrence is a + b x/(1−x), so an
  absent high child costs nothing. Equal nonzero children must still
  be combined. The two products are restored outside the graph, with
  the row product applied only to the private routing terms. All
  inverses are constrained. The compiler picks the smallest graph
  from ten deterministic orders using only public indices.

In the measured two-parent run, starting with seven address bits
gave the smallest graph among the ten orders. Each projection pair
used 65,933 graph operations. The two slots added 12,353 and 12,354
builder gates for their projections. The 6,546 gates for the other
checks brought the combined count to 31,253. The separate proof
verified at 65,536 padded rows and 155,008 bytes with 1,270 public
field elements. These figures cover the diagnostic circuit. A full
child would need its monetary logic and authenticated openings, and
changing the parent verifier changes the routing table itself.

## Security boundary

The [joint count](formal/TerminalJoint.lean) assumes 438 independent
uniform base-field masks conditional on a common prefix and a right
inverse for the retained paths. Each retained transcript of 212
extension words then has exactly |F|¹⁴ mask assignments. The
[composition lemma](formal/TerminalComposition.lean) assumes the
outer 177/|E| error bound, fresh restricted interactive coins and an
exact terminal read. It gives at most 217/|E| under those hypotheses.
These hypotheses do not certify the implemented digest, Fiat–Shamir
challenges, opening, zero knowledge or recursive security.

TODO: authenticate the same encoded table at the claimed point,
establish joint hiding including the seal and opening, and bind both
projections and openings inside a closed recursive verifier. Remeasure
the complete signed chain and qualify it on physical 4 GB hardware.

## Checking the concrete mask layout

Run `bash mobile/point/check-masks.sh` with Rust 1.99.1 and Lean 4.30.0
on PATH. The [constructive inverse](inverse.rs) works backward from
the last message. After lifting a folded value it adds corrections
of the form (−r d, (1−r)d) to two pairs. These leave the folded
values unchanged. A two-by-two system determines the corrections.
The first non-base challenge allows splitting extension entries into
base-field pairs. The test re-evaluates all 78 unit directions and one
dense direction on five public fixtures. [Anchor](formal/Anchor.lean)
and [Support](formal/Support.lean) check local identities, support and
index counts. The executable rank guard remains required.

The same script checks [Projection](formal/Projection.lean). It proves
the normalized recurrence for an arbitrary ordered Boolean table and
the two scale factors for the body and tail. The Rust test compares
the actual index assignment and shared graph with the dense calculation
for each captured parent.
