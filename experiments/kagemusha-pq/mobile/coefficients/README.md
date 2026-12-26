# Coefficient commitments in the two-parent experiment

**Host research only.** This extends the [sealed wallet](../sealed/README.md).
The new circuit binds three lattice commitment payloads per parent. It keeps
the entire FRI verifier. A separate process verifies the masked q64 opening
on each of the two signed Sends that feed the third Receive. The new proof
is too large and the circuit does not verify it. Do not use this profile for
funds or as a substitute for the monetary verifier.

## What is checked

[wallet.patch](wallet.patch) streams the original ascending Goldilocks
coefficients through anonymous pipes to [the local prover](opening.rs).
Each polynomial has 32,768 coefficients. The companion returns a success
byte and a 256-byte commitment before the wallet draws the next challenge.
During proof generation this executable has access to secrets and belongs
inside the prover's trust boundary. No private columns, pads, digits, or
carries go to disk. The transport must stay local to the prover.

| Committed group | Columns | Commitment observed after the old root, before | Number of q64 variables |
| --- | ---: | --- | ---: |
| Wire | 53 | β and γ | 25 |
| Permutation and partial products | 10 | α | 23 |
| Quotient pieces | 16 | z | 23 |
| Private quotients and carries | 1,944 entries | Joint equation batching | 13 |

The native verifier and each recursive parent read the three new payloads
in identical order. A payload uses 36 LE56 words followed by one LE32 word.
The circuit checks 28 radix-four digits per long word and 32 bits on the
last word. The seal, fixed columns, 165 claims, ten tensor targets,
both shifts of the permutation products, full inactive relation, masks,
query count, paths, identity checks and authorization are retained.
The final two builds agree on 25,458 gates before finalization and 32,768
rows. The experimental pin is
`a01dff224268be86dccb761dd940cd14db2854a4cab45e110befc2f3f7f233fc`.
The earlier sealed pin remains a distinct control.

[public.patch](public.patch) obtains the two public statements only after
verifying the approved test roster, grant, requests and signed payments.
It outputs a 2,944-byte statement and 768 signed payload bytes per parent.
The former consists of z, gz, 81 pairs of evaluation coordinates, 182
public inputs, the circuit and fixed roots, and the other three roots.
The companion compares the latter bytes against the first three groups
in the same immutable Norito input it verifies. The printed acceptance of
that companion alone has no monetary meaning.

## Mathematics and remaining obligations

The [integer lift](lift.rs) uses p = 2⁶⁴ − 2³² + 1 and q = 2⁶⁴ − 59.
A coefficient is in the base field, so each coordinate of the quadratic
evaluation is a separate integer dot product with the corresponding
coordinate of the powers of z or gz. Both shifted claims reuse the same
two product vectors. The 47 fixed polynomials stay with the wallet.
The new argument covers the 79 dynamic columns and two shifted evaluations
that supply the wallet's ten projections. It has no independent assertion
about the fixed polynomials or the transcript that derives the projections.

With B = 2¹⁶, each component has eight digit equations. In digit k,

    conv(x,w)[k] − conv(h,p)[k] + t[k] − B t[k+1] = y[k].

Here conv(x,w) sums over all 32,768 positions, h is the quotient in
five digits and t[0] = t[8] = 0. Given the digit and signed carry bounds,
the absolute residual is below 2⁵⁰. [Coefficient.lean](Coefficient.lean)
shows why modular equality plus these bounds gives integer equality and
why summing the columns gives the canonical reduction modulo p. **The
prover checks these bounds locally. The q64 proof does not establish them.**
Canonical decomposition, padding and equality to the old authenticated
sources must be enforced before the lifted equations can replace FRI.

[reduce.rs](reduce.rs) derives 1,296 q64 extension weights from SHAKE256
over the fixed domain, statement and four length-delimited commitments.
A single degree-two sumcheck sends 25 pairs of extension values. The first
two axes put each value x in a quartet (x,a,b,c) with independent uniform
masks. Only the first cell has nonzero weight. The remaining axes are
low-bit first. Missing axes on small groups use zero extension on both
operands, giving the squared factor (1−r)² on the product. Replay
contracts powers of z and gz separately from the column and digit axes.
A single affine equation links the four masked terminal openings inside
the prover's and verifier's Whiteout residual checks.

For fixed weights and fixed first challenges r,s outside the base field,
let two inputs differ by H with weighted sum zero. Translate b and c by
mH and nH. Solve (1−r)m + rn = −(1−s)(1−r)/s over the base field.
The two coefficients on the left span the extension because r is
non-base. Translation is invertible, leaves all four weighted sums
unchanged and cancels H in every twice-folded cell. [Mask.lean](Mask.lean)
checks the algebraic identities. This conditional calculation leaves the
joint distribution of commitments, adaptive challenges, correlated
openings, quantum soundness and recursive composition unresolved.

## Replay

Use a private external directory and the pinned
[Akita source](https://github.com/LayerZero-Labs/akita/tree/5658dae258a29b1d407a54559b15ae7ae068dc04)
with its locked Jolt revision. The dependency directories below must be
from the same Rust 1.99.1 toolchain. Build Akita's q64 test dependencies
using `cargo build --release --locked --offline -p akita-zk --test akita_zk_e2e`
in the separate Akita source. Build the repository's Norito library with
only the base-codec feature in a separate release target at opt-level 2.
Keep that target distinct to avoid colliding transitive artifacts.
Use the two release/deps directories for AKITA_DEPS and NORITO_DEPS.
The local fixture is from Akita's dual Apache-2.0 or MIT test sources.
Only the setup count message is redirected to stderr to protect the pipe.

Run from experiments/kagemusha-pq with WORK set to an empty absolute
external directory. If WORK/catalogs is absent, [plan.rs](plan.rs)
regenerates six public catalogs. Their exact [hashes](parameters.sha256)
are checked before compilation. The schedule uses the upstream dense q64
test profile, cut configuration (2, 7, 256), pad geometry (256, 5), and
completion dimensions (21, 21). The release companion embeds these rows.

```sh
set -eu
umask 077
ulimit -c 0
python3.12 -B mobile.py --sealed-study "$WORK/base"
python3.12 -B mobile/coefficients/prepare.py "$WORK/run" "$WORK/base" \
  "$AKITA" "$WORK/catalogs" "$AKITA_DEPS" "$NORITO_DEPS"
cd "$WORK/run"
export RUST_MIN_STACK=33554432 RAYON_NUM_THREADS=7 CARGO_TARGET_DIR="$WORK/target"
(cd stage/wallet && cargo +1.99.1 build --release --locked --offline --bins)
cp "$CARGO_TARGET_DIR"/release/{kagemusha-pq-recursive,control-wallet,extract-public} .
pin=a01dff224268be86dccb761dd940cd14db2854a4cab45e110befc2f3f7f233fc
./kagemusha-pq-recursive run "$pin" 1 records
./control-wallet verify "$pin" records
./extract-public "$TEST_ROSTER_SHA256" records public
./coeff-driver verify-bound public/payment2.le64 payment-6.nrt public/payment2.groups
./coeff-driver verify-bound public/payment3.le64 payment-8.nrt public/payment3.groups
```

The roster hash must be the independently approved test roster. The
experiment uses disposable identities. Hashing an untrusted received roster
would establish only self-consistency. The proof indices are fixture-specific.
The release companion commits all three phases for every proof, verifies
the honest lift every time and generates the separate masked proofs only
at indices 6 and 8. No temporary files are a verifier dependency.

Run the arithmetic tests with `rustc +1.99.1 --edition=2024 -O --test
-C overflow-checks=yes mobile/coefficients/lift.rs -o "$WORK/lift-test"`
and execute the result. Run the staged wallet tests with
`cargo +1.99.1 test --locked --offline --release --lib recursive::packed`.
The two Lean files use Lean 4.30.0 and Std.

For a record-level check run [check_records.py](check_records.py) with
the companion path, the public extractor output directory and the two
Norito paths in order. It requires acceptance with the original statement
and rejects substitution of the other statement or any one of the three
other commitment payloads.

## Host size gate on 26 December 2026

The three signed payments were 130,852, 130,949 and 131,013 bytes.
The following sizes are for the separate arguments. They are excluded
from those signed controls. Neither profile is a qualifying replacement.

| Component | Second Send | Third Send |
| --- | ---: | ---: |
| Four self-describing groups | 1,884 | 1,884 |
| Outer sumcheck | 800 | 800 |
| Pads and claims | 400 | 400 |
| Masked prefix | 9,406 | 9,405 |
| Sigma, projection and internal sumchecks | 2,491 | 2,491 |
| Completion | 69,913 | 69,951 |
| Lengths and Norito overhead | 79 | 79 |
| **Complete separate opening** | **84,973** | **85,010** |

Even a free completion leaves over 15,000 bytes. The masked prefix alone
exceeds the 5,120-byte monetary proof limit. This result is specific to
this Akita and [Whiteout](https://opencryptology.org/2026/3534) experiment.
