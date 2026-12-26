# Public setup accumulation and a masked evaluation of ten targets

**Unqualified experiment.** The two-parent circuit replaces the fixed
column opening with a sumcheck and direct local evaluation of public
polynomials. The private 79 columns retain their full commitment, FRI
and 22 queries. A separate calculation inside the prover reduces all
ten targets to one masked evaluation. That calculation ends at an
unauthenticated claim. No recipient accepts it as an opening.

The study extends [the affine profile](../affine/README.md). The two
profiles have distinct circuit pins, transcript domains, transport
markers and opening schemas. No change applies to the operating wallet.

## The fixed columns

[The patch](wallet.patch) compiles both the inactive relation and the
monetary transition locally. Each public table has 47 columns of 32,768
Goldilocks coefficients. Its digest covers the two dimensions and the
twelve interleaved groups, including the last zero lane. The inactive
key is constant in the active circuit. The installed pin binds the
active circuit and public table. The recipient accepts neither a table
nor a key from the payer.

Put both public arrays into A(d,j,b) on 22 Boolean axes. The low 15
bits select the degree d. Six bits select column j, padding indices
47 through 63 with zeros. The high bit b selects the inactive or active
relation. For any extension point u let

    χ_u(x) = ∏ᵢ [1 − xᵢ − uᵢ + 2xᵢuᵢ].

The multilinear extension of A at u equals Σₓ A(x)χ_u(x). Each parent p
contributes its role bₚ, evaluation point zₚ and 47 claims yₚⱼ. An active
parent also supplies its inherited point uₚ and value vₚ as part of the
verified public inputs. Inactive public inputs are constrained to zero.
The inactive proof and its 47 evaluations are still checked.

[The setup verifier](setup.rs) absorbs a domain, fresh private salt, both
keys, each ordered parent record, role, all 47 evaluations and the
inherited claims. It samples independent mixing coefficients cₚⱼ and λₚ
from that transcript and requires all to be nonzero. For x = (d,j,b) use

    W(x) = Σₚ ( [b=bₚ] cₚⱼ zₚᵈ + bₚ λₚ χ_{uₚ}(x) )
    S    = Σₚ ( Σⱼ cₚⱼ yₚⱼ + bₚ λₚ vₚ ).

Only cₚⱼ is zero at padded columns. The inherited equality term extends
over the entire cube. The checked sum is Σₓ A(x)W(x) = S. In each round
the private tape gives the constant a and quadratic term q of the
sumcheck polynomial. Its endpoint sum fixes the linear term. For a
challenge r sampled after both messages the new claim is

    a + r(S − 2a − q + rq).

After 22 rounds the circuit evaluates W at the challenge point by
factoring powers, column weights and equality kernels. It constrains the
running sum to equal this weight times the new public value. The next
step inherits only the 22 coordinates and that value. Both the child
prover and the offline verifier evaluate A there using the locally
compiled coefficients. They separately reconstruct this proof's 47
current evaluations at z by Horner evaluation. The child circuit instead
obtains its parents' fixed evaluations as private witnesses checked by
the sumcheck. Thus neither predecessor's wire polynomials nor private
sumcheck tape need to be shared with the child.

The prover exploits the four terms of W that separate row and column
variables. For each term Wᵢ(d,k) = lᵢ(d)cᵢ(k) where k includes the role,
form Pᵢ(d) = Σₖ A(d,k)cᵢ(k). The first 15 rounds use four pairs of
length-32,768 vectors (4 MiB of quadratic entries). At the resulting
row point recompute the 128 column values of A and contract the four
weights. Seven column rounds finish the same tape. The dense 128 MiB
reference runs only in tests. These sizes exclude the public tables,
blinding, quotient engine, other scratch and the rest of the wallet.

This separation of public obligations draws on
[Holography Accumulation](https://opencryptology.org/2026/538) and
[Akita setup accumulation](https://opencryptology.org/2026/3289).
The implementation uses the existing Goldilocks field and Poseidon2.
It does not import the Akita opening or rely on a terminal server.

## The private opening problem

The fixed values are still absorbed in order before tensor challenges.
They supply two derived targets and enter the permutation and gate
checks. Once authenticated separately, their weighted contribution
is subtracted from the affine right hand side. Only private polynomials
remain in the guarded FRI composition. Both slots retain all ten targets,
the three private commitment deadlines, the two shifted product checks,
the ordered seal, independent degree guards for every private group,
the original masks, salting and the full opening verifier.

[The prover-side calculation](endpoint.rs) starts from the full affine
equation, before subtraction. Write A₀ = Σⱼ wⱼ fⱼ over 126 original
polynomials, A₀(z) = a. Fresh weights η combine the same two product
polynomials at gz into B, with shifted claim b. Form

    H(T) = (A₀(T) − a)/(T − z) + (B(T) − b)/(T − gz).

The prover checks both exact divisions. The quotient identity uses
the algebra of [multiple-point batching](https://opencryptology.org/2020/081).
No pairing or group commitment is used. The two base components of H
complete 128 columns. The other face has 128 independently sampled mask
polynomials. A salted digest of the extra columns precedes a fresh
non-base point r distinct from both evaluation points. The data face
evaluated at r is Y. With u² = 7, define

    Uⱼ = wⱼ/(r−z) + ηⱼ/(r−gz) for j < 126
    U₁₂₆ = −1,  U₁₂₇ = −u
    UᵀY = a/(r−z) + b/(r−gz).

Here η is zero away from the two product indices. With mask face M,
send d = UᵀM before sampling t outside {0,1}. Interpolate the claim and
two faces by the same t. Six quadratic rounds cost twelve further
extension values. A final left value determines the last right value
under the enforced nonzero weight. The resulting claim uses seven
column challenges, t and 15 row coordinates r^(2ⁱ)/(1+r^(2ⁱ)).
The normalizer is the product of those denominators. The audit compares
the result with explicit evaluation of all 8,388,608 coefficients and
[an isolated symbolic circuit](symbolic.rs). Only counts and timings
are logged. These checks execute in the prover and supply no authentication
to the recipient. The 14 extension values and digest are excluded from
the actual payment.

A replacement must prove this final evaluation against the same private
arrays committed before β and γ, before α and before z, plus the
additional columns committed before r. Its verifier must check both
parents from their proofs, independently of the prior prover's secrets.
A digest of auxiliary columns without a verified opening cannot do this.

## Privacy and soundness limits

The [ideal-mask calculation](Adaptive.lean) fixes r, U and the prefix
before the mask dot product. For a change Δ in Y with UᵀΔ = 0, let
t be any function of d. On valid challenges the map
M ↦ M + (t−1)Δ/t preserves d, hence t, the blended vector and all
subsequent deterministic messages. Its inverse subtracts the same
correction. On abort it is the identity. This gives equal event counts
when mask evaluations are uniform within each d fibre. [Endpoint.lean](Endpoint.lean)
gives a two-coefficient lift for non-base r. This does not account for
the distribution conditional on the earlier digest, actual RNG seeds,
the full adaptive hash transcript, correlated use of ancestors or a
future opening proof.

A conservative interactive check illustrates the gap to qualification.
Let Q = (2⁶⁴ − 2³² + 1)². For fixed inputs with at least one incorrect
required public claim and independent uniform nonzero mixing coefficients,
one linear batch vanishes by chance with probability at most 1/(Q−1).
In each of 22 sumcheck rounds, two distinct quadratics agree on at most
two points. Under independent uniform round coins this contributes at
most 44/Q in total. The sum is above 2⁻¹²⁸. For the separate two-point
reduction a nonzero cleared identity has degree at most 32,769, even
allowing an arbitrary degree-below-32,768 H. These elementary bounds
are conditional on prior binding. They do not certify 128-bit security
or give quantum Fiat–Shamir, extraction or recursive composition proofs.
No query or blinding setting was lowered to obtain the measurements.

## Bytes and replay

The frame is canonical Norito with schema SetupPairOpeningV1, version
one and 13,356 canonical eight-byte words. Transport uses KP/SETUP01.
The role and axis order are fixed by the profile. No public table or
prior proof database is supplied by a peer.

| Opening component | Bytes |
| --- | ---: |
| Ordered pair seal | 216 |
| Setup point and value | 368 |
| Source and fold roots | 192 |
| 63 extension claims including residues | 1,008 |
| Private rows and salts | 7,392 |
| Source and fold paths | 80,256 |
| Fold values | 16,896 |
| Final polynomial and nonce | 520 |
| Norito overhead | 53 |
| **Total** | **106,901** |

Relative to the affine control this removes 22 × (12 × 8 + 23 × 32)
bytes of fixed rows and paths and 47 × 16 fixed claims. The new setup
claim costs 368 bytes. Net saving is 18,688 bytes. The limit in the
three-transfer fixture is 4,649 bytes including the wrapper. If a future
scheme uses the same framing, seal, setup, 59 initial claims, four
32-byte commitments and 14 extension messages, it has only
4,592 − 216 − 368 − 944 − 128 − 224 = **2,712 bytes** for all further
authentication. This is a conditional budget. Larger histories and
production authorization may tighten it.

From the experiment root use a new private directory and disposable keys.

~~~sh
set -eu
umask 077
ulimit -c 0
out=$(mktemp -d)
export RUSTUP_TOOLCHAIN=1.99.1 RUST_MIN_STACK=33554432 RAYON_NUM_THREADS=7
export CARGO_TARGET_DIR="$out/target"
python3.12 -B -m unittest discover
python3.12 -B mobile.py --setup-study "$out/work"
cd "$out/work/wallet"
cargo fmt --package kagemusha-pq-recursive --check
cargo build --release --locked --offline --bins
cargo test --release --locked --offline --lib --bins -- --test-threads=1
pin=758ace3b145be0c823fb20fd7b15d389f35aa6dd10fa7b38567568155ff0264c
"$out/target/release/control-wallet" pin | grep -F "pin=$pin "
"$out/target/release/kagemusha-pq-recursive" run "$pin" 1 "$out/records"
"$out/target/release/control-wallet" verify "$pin" "$out/records"
~~~

The test roster applies only to the disposable grant. From this setup
directory check the field identities with Lean 4.30.0 and Std.

~~~sh
set -eu
export LEAN_PATH=$(mktemp -d)
for m in Cube Tensor Pair Terminal Project Compress Four Endpoint Adaptive; do
  lean -j2 -DwarningAsError=true -o "$LEAN_PATH/$m.olean" "$m.lean"
  leanchecker -v "$m"
done
~~~
