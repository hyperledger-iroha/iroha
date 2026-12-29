# Routed monetary circuit and two private reductions

This opt-in experiment changes the active monetary relation and its circuit
pin. A payment is accepted only through the existing signatures, recursive
FRI proof, public history reconstruction and settlement checks. Neither
reduction nor the direct lattice commitment is a payment format. All
three run locally. None supplies a public opening.

## Running the experiment

From the experiment directory, stage a new private workspace with the
locked archive and cached dependencies. Use a fresh path and fresh
offline identities. The first command prints the wallet directory.

```sh
umask 077
python3.12 -B mobile.py --monetary-study "$NEW_PATH"
cd "$NEW_PATH/wallet"
cargo test --release --offline --locked --lib --bins -- --test-threads=1
cargo build --release --offline --locked --bin kagemusha-pq-recursive
wallet="${CARGO_TARGET_DIR:-target}/release/kagemusha-pq-recursive"
"$wallet" pin
```

Approve the pin independently. Use it as `PIN` below. The setup includes
a public proof for the empty relation. It contains no spending authority.
The trial writes only the public records under a new directory. The
last command rebuilds the verifier inputs locally.

```sh
"$wallet" prepare "$PIN" setup.bin
digest=$(shasum -a 384 setup.bin | cut -c1-96)
"$wallet" run "$PIN" 1 records setup.bin "$digest"
"$wallet" verify "$PIN" records setup.bin "$digest"
"$wallet" verify "$PIN" records
```

The three transfers are 10, 4 with a fee of 1, and 3 in alternating
directions. A load of 100 must reconcile to 91 and 8 plus the fee.
The active parent on an ordinary step is the local predecessor. Receive
also needs the payer's Send. Both slots verify proofs on every transition,
using a separate fixed empty key in each inactive slot. This is the
experimental four-wallet, eight-event profile, including a reserved final
event. It does not extend the production wallet policy.

A second stage, `--monetary-sizing`, adds [test-only measurement](measure.rs).
Run the following inside its staged wallet. The test captures real tapes
only in memory and proves the two query transformations with a separate
FRI proof. Both original cyclic FRI verifications remain required. The
extra circuit checks the Fiat–Shamir computation, public copy classes,
weighted recurrence, fixed columns, gate residuals and final target
including known offsets. Its output is the right side of an equation
whose left side still requires an authenticated read. Its two-slot
count excludes that authentication and the cost of a new fixed point.

```sh
cargo test --release --offline --locked --lib \
  wallet::tests::proved_payment_rejects_changed_ancestors_and_settlement_forks \
  -- --test-threads=1 --nocapture
```

## Monetary program

[The shared program](kernel.rs) is interpreted by the cyclic circuit and
by a [separate affine graph](graph.rs). It binds the grant, ownership,
slot and sequence, previous opening, operation, transfer nonce and
recipient, raw fee, state and event digests, and per-event intent
authorization. A parent supplies its own head and prior event position.
Each amount is a vector of four range-checked little-endian 32-bit limbs.
For a signed carry c the circuit stores c+2. With B = 2³² the split input
for limb i is

    oldᵢ + amountᵢ − debit · (2 amountᵢ + feeᵢ) + cᵢ + 2B.

It fits 34 bits. Low 32 bits give the new limb, high two bits give the
next biased carry. Both boundary carries are zero before bias. A received
fee still enters the authenticated terms. Only the payer is charged.
Load equals the enrollment allowance. Redemption empties the balance.

At each of 32 history positions let e be the insertion indicator,
k = 1 − e, H the child's four coordinates and t a private routing value.
The circuit checks

    u = t²                      t (u − k) = 0
    (k − (u − t)/2) H = active · own
    (k − (u + t)/2) H = receive · peer.

On insertion the parents must both be empty at that position. The
one-hot selection of H equals the new nonzero head. Else t = 1 takes
only the local parent, t = −1 only the payer, and t = 0 requires equality.
All four coordinates take the same route. This avoids wire metadata for
the routes. It retains the existing public history and both proof checks.

## Three measurements with distinct scopes

* [Local quadratic reduction](reduce.rs) covers the direct transition
  including both parent statements as private inputs. The graph has
  70,417 nonlinear rows, 565 permutations and 272,430 private base words
  before masks. Two lanes pack the rows in a 16-dimensional cube. The
  48-byte digest, 32 masked coefficients and two first factors occupy
  592 raw bytes. This excludes verification of both parent proofs.
* [Direct coefficient commitment](direct_lattice.rs) uses 526 monetary
  bits and 5,120 fresh random bits. Its 64 base-field elements cost 512
  bytes before any opening. This binds only a candidate representation
  of the balance calculation. The uniform matrix calculations in
  [the finite model](lattice/Hide.lean) do not imply hiding or binding
  for the fixed SHA-384-derived matrix in the executable.
* [Full table reduction](whole.rs) covers the 25,053 pre-finalization
  gates including the two FRI verifiers. It compiles public and fixed
  classes, substitutes aliases and gives a unique private word to each
  other used copy class. The 264 unconnected, reserved constant wires
  of RandomAccess gates use the pre-build constants. Compilation checks
  that no public class, constant or copy edge touches those slots.
  Finalization materializes constants in them in the original backend.
  No residual check is omitted. Public inputs must agree with the
  actual proof. The reduced table uses 32,768 positions with 53 private
  wire columns, two fixed columns and eleven selectors.

These are alternatives. Adding their byte counts would not give an
authenticated proof.

## Whole table equations

Order the rows by gate family. Every real vertex activates exactly one
family. On all padding vertices the selectors vanish. On the final
all-ones vertex each wire column has an independent extension pad.
For each gate family multiply its residual vector by successive powers
of t beginning at one, and weight by its selector. Call the sum f.
The selected degree is at most eight on each line under the gate-degree
hypotheses. The executable checks all actual vertex constraints and an
additional interpolation point each round. The latter is a regression
check. A complete correspondence proof still needs each gate polynomial.

The private SHA-384 preimage includes a fresh 32-byte salt, vector length,
canonical wire representatives and 173 quadratic extension masks. The
challenger absorbs the public inputs and the digest before t and the
15 endpoint weights β. Each round has a weighted endpoint average y
and uses fresh pads on the eight nonconstant coefficients. The message
precedes its challenge r. The verifier updates

    y ← y + Σⱼ mⱼ (rʲ − β)        j = 1,…,8.

The prover accumulates the identical expression using just the pads.
The weighted average of each basis element is zero. At the end the
prover sends the 53 padded wire values v before drawing 53 independent
mixing coordinates γ in the ideal experiment. Let L be the multilinear
evaluation of the real and padded wire table, and M the accumulated
pad term. The remaining public obligation is one affine equality

    M + γ · L = y − f(v, fixed, selectors) + γ · v.

The public code computes coefficients by scattering equality weights to
the original copy classes and moving known contributions to the right.
Each extension coefficient yields two base-word weights. The private
checker recomputes the salted digest and evaluates the dot product on
that same vector. The recipient lacks that vector. No payment can be
accepted from this calculation alone.

## Width and security limits

A 48-byte digest, 15 × 8 masked extension coefficients and 53 extension
claims cost 2,816 bytes with packed digest chunks. This is arithmetic
for a possible replacement. No such proof is serialized. Under the
experimental Norito envelope, let n count all remaining opening bytes and
metadata, h the restored history count and s the transmitted count.
Within the candidate size range the standalone proof would take
2,958 + 32h + n − [h ≤ 3] bytes. The signed transfer would take
6,206 + 32s + n − [s ≤ 3] bytes. The 29-head exit leaves 1,234 bytes
under 5,120. Changing the header, disclosure schedule or signature
layout requires new measurements. The current signed trial still pays
for FRI.

Run `bash mobile/monetary/replay.sh` from the experiment with Lean and
leanchecker 4.30.0 on PATH. The script uses a fresh temporary directory.
The 29 modules cover limb arithmetic, the history equations, finite
commitment models, degree and counting lemmas, the weighted recurrence
and the final affine read. [Guarded counting](fullproof/Guarded.lean)
and [the weighted bridge](correspondence/weighted/WeightedGuards.lean)
give a conditional 177/Q bound for one ideal interactive check with
Q = (2⁶⁴ − 2³² + 1)². The [two-check lemma](fullproof/TwoChecks.lean)
requires fresh second coins and the stated prefix hypotheses. Neither
bound establishes the implemented Fiat–Shamir or recursive security.
The pad bijection is conditional on a fixed public prefix. It does not
cover disclosure through the actual digest or an opening.

TODO: supply a hiding authenticated linear opening for the same vector,
verify it in both slots at a fixed geometry, prove knowledge soundness
and joint adaptive privacy under defensible quantum assumptions, and
qualify full signed sizes, settlement and performance on physical 4 GB
hardware. The experiment gives no production authorization.

## Measured control

The routed test fixture pins the active key to
`6632cd8337920217f738a961a5e62e962997cf9a490a681194a17f0128a8506e`.
This identifies the fixture. It grants no production authority.
Gate counts stabilized at 23,779 → 25,053 → 25,053 before backend
finalization with 155 public words and 32,768 rows. The expanded FRI
proof remains 131,362 bytes. The complete table read has 983,704 base
words including 346 words of padding randomness. A separate salt
uses 32 bytes.

A fresh signed host run gave the following lengths in bytes. Counts
depend on proof randomness. The restored columns include the omitted
history and statement suffix.

| Transfer | Signed payment | Restored Send | Signed credit | Restored Receive |
|---|---:|---:|---:|---:|
| 0 to 1, 10 units | 79,392 | 76,144 | 78,048 | 74,929 |
| 1 to 0, 4 units and 1 fee | 79,489 | 76,241 | 79,488 | 76,433 |
| 0 to 1, 3 units | 78,913 | 75,665 | 79,808 | 76,817 |

Exit proofs used 75,857 and 75,889 bytes. The third credit's opening
included 14,608 bytes of initial rows, 12,256 bytes of folded values
and 48,192 bytes of paths. Both size limits failed.

A separate price check generously grants conversion of the final
Goldilocks linear functional to one supported native multilinear point.
The [Akita implementation](https://github.com/LayerZero-Labs/akita/tree/5658dae258a29b1d407a54559b15ae7ae068dc04)
at the 2²⁰ dense profile uses 22 × 3 × 16 bytes in the root's second
stage plus two 256-byte payloads. These fields alone take 1,568 bytes.
Even replacing the digest allows only 1,282 bytes. The particular
masked verifier checks setup locally. The [setup accumulation construction](https://opencryptology.org/2026/3289/text)
defers public computations while retaining the opening. This comparison
is specific to that profile. No full lattice proof was generated here.

The separate test circuit took 2,986 and 2,982 gates for the two
target computations. A 16,384-row outer FRI proof of these computations
used 133,306 expanded bytes. Its public outputs matched the native
targets. This proof was never added to a payment.

At 32,768 rows the current FRI geometry requires 7,072 blinding rows.
Appending 5,968 gates without sharing to the 25,053 existing rows gives
38,093 including blinding, already 5,325 above this geometry before
finalization and authentication. A replacement that removes the original
parent verifiers would need its own fixed-point measurement. The
current calculation does not establish that such a replacement fits.
The conditional 177/Q analysis also falls short of certifying the
configured 128-bit security target.
