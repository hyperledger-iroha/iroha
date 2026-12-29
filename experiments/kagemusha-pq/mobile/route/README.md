# Public wiring in both parent reductions

This optional experiment checks a fixed arithmetic circuit with two
conditional parent reductions. **Both private tensor evaluations per
active parent still need a hiding opening.** Only the pinned FRI wallet
can authorize a transfer. The test builds a separate proof for the
arithmetic circuit. A verifier of that proof has no authenticated link
between a parent's tensor answers and the coefficients behind its seals.

## Reproduce

Follow the [monetary build prerequisites](../monetary/README.md).
From the experiment root, use an unused directory outside the checkout
and a local Lean 4.30.0 installation with leanchecker.

```sh
umask 077
bash mobile/route/formal/replay.sh
bash mobile/route/formal/replay-packed.sh
python3.12 -B mobile.py --route-study "$STAGE"
cd "$STAGE/wallet"
export RUST_MIN_STACK=33554432
cargo test --release --locked --offline --lib recursive::whole:: -- --test-threads=1 --nocapture
cargo test --release --locked --offline --lib wallet::tests::routed_round_trip_and_return -- --test-threads=1 --nocapture
cargo test --release --locked --offline --lib wallet::tests::proved_payment_rejects_changed_ancestors_and_settlement_forks -- --test-threads=1 --nocapture
```

The routing tests are local to the test executable. They borrow a
monetary assignment only after the original wallet verifies it. A
thread-local test history matches the complete original proof bytes
and all 155 public words. No additional transcript goes to the recipient.
The experiment leaves the ordinary wallet verifier and signature format unchanged.

## Rebuilding the same relation

[The circuit](layout.rs) starts with no assumed parent gate families.
Only a stable layout can be built into the test prover. It compares
successive ordered gate families, all row sources and constants, fixed
values, public aliases, public targets and private targets. The monetary
transition selects the active slots. Each inactive slot has a neutral
assignment, zero carry and no fresh contribution. Both inherited
terms reduce to the public identity D(0) = 0. Each active slot
reconstructs all 15 masked rounds, the 53 wire claims, both terminal
weights, 18 mask minors, the terminal point and both private queries. The host also checks rank and compares the intermediate
values. These host checks do not supply proof constraints.

The auxiliary plan rounds each gate family's length up to a multiple
of 256 by repeating its first real constraint with exactly the same
copy classes. The remaining vertices have zero selectors. Thus for
eight low bits each selector is constant on every interpolation line.
With gate degree at most seven, the eighth coefficient of the residual
vanishes. The prover checks it on every such round. The first coefficient
gets the sum of the original first and eighth masks. Both pads remain
in the committed vector, and both receive the same linear weight r−β.
The untransmitted eighth message is a constrained zero, included as zero
in the challenge derivation. The other seven rounds keep degree eight.

## Two private evaluations per parent

Let n = 2²⁰. The early vector X has n base-field coefficients. Its
terminal evaluation at the 20-coordinate point r should be y. Write

```text
G(T) = ∏ᵢ (rᵢ + (1 − rᵢ) T^(2^i))
C(T) = T X(T) G(T)
U(T) = C(T) mod T^n + L(T)
V(T) = floor(C(T) / T^(n+1)) + R(T)
```

Here floor means polynomial quotient. G has the multilinear weights in
reverse order, so the missing coefficient Cₙ is the claimed evaluation.
L and R are cubics with four fresh base words each. They shift only the
two sides of the product. The late vectors U and V each have n extension
coefficients, including an honest final zero in V. The identity permits
any value for that last coefficient when bounding the residual degree.

[The native reduction and circuit](narrow.rs) use the following test
at two different extension points t outside the base field, in distinct
conjugacy classes, with G(t) nonzero.

```text
t G(t) X(t) − U(t) − t^(n+1) V(t) = t^n y − L(t) − t^(n+1) R(t)
```

The source commitment is a SHA-384 digest of the 15-byte domain
`KP/GAP/SOURCE/1`, eight little-endian u64 words carrying the inner
digest in 48-bit limbs and eight canonical little-endian u64 pad words.
[The two-block circuit](source.rs) uses [two custom gates](sha_gates.rs)
and the same pad targets in both equations. Each slot costs 6,526 gates
for this check, including input and output constraints. The inner hash
covers the salted strided encoding. The late SHA-384 digest covers
`KP/ROUTE/MASKED-UV/1`, a fresh 32-byte salt, n as a little-endian u64,
then U followed by V in canonical extension coordinates.

The challenge transcript under `KP/ROUTE/MASKED-PAIR/1` absorbs all 183
public words, the early digest, r, y and the late digest in that order.
For each point the circuit derives 20 repeated squares starting with t,
two multipliers, eight pad weights, the public target and the adjusted
target. The routing transcript absorbs these 128 base words and the
eight late digest limbs before mixing the projections. Inactive slots
have zero outputs. Neither the pad words nor the adjusted targets are
sent. The route study uses bounded sampling of canonical field words
from fresh OS randomness for all five groups of masks and salts.

[The reference calculation](rails.rs) uses the witness to recompute the
diagonal, evaluate both equations by Horner's rule, sum the two triangles
of the product independently and recover all eight cubic coefficients.
The circuit checks the outer digest and constructs the queries. It still
needs a hiding proof binding the evaluations to the inner and late digests
with the stated lengths. No host comparison or routing carry discharges
that obligation.

## Routing equation

[The prover](route.rs) represents the fixed wiring as a sparse tensor D.
The first 21 bits index 64 times the row plus the wire. The last 20
bits index the table address. A reserved set of 256 unused addresses
contains the fixed coefficient, the public statement, the selector
and gate-constant channels. No private mask coefficient is stored in D.
[The address calculation](address.rs) removes the independently computed
mask tails from 38 projected sums after using their full values for the
guard checks.

Each batch samples 54 weights per parent. The first 38 mix the projections,
one mixes the known contribution, 13 mix selectors and constants, and
two mix the inherited D evaluations. Both batches cover both inherited
values from each parent. They use distinct indices and fresh salts.
All claimed components are fixed before the mixes. Each digit has a
forward polynomial for D and a reversed polynomial for its weights.
The middle product coefficient is the incoming claim. [The terminal
multiplier](contract.rs) contracts the same weights against the sampled
coordinates and must be nonzero. The public verifier can compute D at
these coordinates from the graph. The next circuit instead includes
both claimed evaluations in its own two batches.

The digit widths are 7, 7, 7, 8, 6 and 6. Only 1,524 extension
coefficients per batch travel inside the private circuit witness. The
two batches together use 48,768 bytes of coefficient values in memory.
The public graph contains no private coefficients from X, U or V.

## Sizes and scope

The [bounded Norito reader](routing_wire.rs) reconstructs both D values
before hashing all 183 public words. It checks the original 155 words
against the supplied local statement. The remaining 28 base words hold
two sets of six coordinates and their two reconstructed results.

| Inlined contribution | Bytes |
|---|---:|
| Early source seal | 48 |
| Eight degree-seven and seven degree-eight rounds | 1,792 |
| Masked wires | 848 |
| Terminal point reduction | 624 |
| Masked U and V seal | 48 |
| Two sets of six coordinates | 192 |
| **Total before the private opening** | **3,552** |

The diagnostic request additionally carries the 1,240-byte statement
and its own framing. The 29-head length model leaves exactly 498 bytes
inside the 5,120-byte monetary limit when these fields are inlined.
The modeled standalone proof uses 4,622 bytes before the opening.
Adding 499 would exceed the limit. No opening bytes are emitted.
The 4,844-byte request is a separate diagnostic, including 52 bytes
of framing. It cannot authorize a payment.

[The formal results](formal/README.md) cover the conditional interactive
routing calculation, selector alignment, the direct product identity,
fixed-point mask counts and local SHA-384 arithmetic.
They assume correct terminal reads of one fixed public table. They do
not prove hiding, Fiat–Shamir security, soundness of the other monetary
rounds, quantum knowledge extraction or recursive composition. The
auxiliary key has no monetary authority. A complete replacement would
need to establish all of these properties and close the layout again
with both private opening verifiers present.

## Reproduction checks

The three-leg test uses 22,903 pre-finalization gates and 23,808 aligned
rows in the reduction. Alignment repeats constraints only in the public
plan. The builder adds no-op rows, blinding and padding separately and
checks an exact final degree of 32,768. The stable plan has ten gate
families, 418,671 private classes before zero padding and 990,398
nonzero routing entries. The 183 public words include both complete
carries. The auxiliary FRI proof takes 131,586 bytes and stays local.
Neither the unused rows nor the auxiliary proof count as an opening.

The test checks the 4,844-byte canonical request on all 11 steps,
including three Receives. It checks 21 changes per batch per Receive.
The routing timer includes these negative checks. Each Receive
compares four private queries with the native calculation.
The separate role of the ordinary verifier is unchanged.

The [conditional mask count](formal/README.md#joint-distribution-of-the-masked-words)
covers the 3,264 bytes of masked messages. It also considers what
would be disclosed by four evaluation words in the earlier gap study.
The direct split has a separate fixed-point count.
Both analyses assume uniform masks at a fixed prefix. The two seals and
the routing coordinates are outside the count.
