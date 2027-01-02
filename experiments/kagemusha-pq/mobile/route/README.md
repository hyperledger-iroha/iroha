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

The routing tests run in the test executable. They borrow a monetary
assignment only after the original wallet verifies it. The [routing
history](route.rs) keeps pairs of original FRI proof bytes and canonical
diagnostic frames. The former select one frame unambiguously. For each
active parent the [reader](routing_wire.rs) checks all 155 expected words,
evaluates the two public wiring queries and rebuilds the transcript
before requiring an exact re-encoding. Reconstruction uses zero private
words from the sender. No diagnostic is part of an authorized payment.
The wallet verifier and signature format are unchanged.

## Rebuilding the same relation

[The circuit](layout.rs) starts with no assumed parent gate families.
Only a stable layout can be built into the test prover. It compares
successive ordered gate families, all row sources and constants, fixed
values, public aliases, public targets and private targets. The previous
pass supplies the occupied class count to both slots. The seed is used
only to discover the layout. At convergence the count must equal the
number of classes in the resulting plan. Both slots use that count and
the reader obtains it from its independently rebuilt plan. The monetary
transition selects the active slots. Each inactive slot has a neutral
assignment, zero carry and no fresh contribution. Both inherited
terms reduce to the public identity D(0) = 0. Each active slot
reconstructs all 15 masked rounds, the 53 wire claims, both terminal
weights, 18 mask minors, the terminal point and all three queries.
The host also checks the 78 output directions of the point reduction
and compares intermediate values. These host checks supply no proof
constraints.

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

The [sender](shift.rs) requires that X vanish throughout the 64-word
block starting at B = n − 128. This follows from the public scatter
and leaves the independent mask block at n − 64 untouched. The sealed
table Y equals X except for the following replacement at B.

| Relative positions | Content |
|---|---|
| 0–28 | Private offsets A |
| 29–31 | Zero |
| 32–35 | Coefficients of L |
| 36–39 | Coefficients of R |
| 40–63 | Zero |

The input to the hiding construction below is SHA-384 of
`KP/ROUTE/PANEL/1`, the fresh 32-byte salt, n as a little-endian u64
and Y in canonical little-endian u64 words. The sender hashes by
concatenating slices and verifies the result by absolute index.
Neither method modifies X. The multilinear point and split product
continue to use X with this entire block zero.

The frame carries the 48-byte source seal. Absorb `KP/ROUTE/SHIFT/1`
one byte per field element, all 183 restored public words and the
eight seal limbs. Read eight public pad words ℓ and r′ followed by
29 public offsets D. These deterministic shifts supply no entropy.
The [circuit](source.rs) derives the same words, gating inactive
outputs to zero. The SHA-384 wrapper over `KP/RM/1`, the seal limbs,
ℓ, r′ and D uses exactly three blocks. Each slot spends 5,741 gates
on this wrapper with input and output checks. The shifts let the
recipient reproduce its input without opening the private preimage.

The late seal hides the SHA-384 digest of `KP/ROUTE/MASKED-UV/1`, a
fresh 32-byte salt, n as a little-endian u64, then U followed by V in
canonical extension coordinates. The challenge transcript under
`KP/ROUTE/BOUND-CROSS/1` absorbs all 183 public words, the early
wrapper, r, y, the late seal and the 28-word public seed in that order.
For each point the circuit derives 20 repeated squares starting with t,
two multipliers, eight pad weights, the public target and the adjusted
target. The route study uses bounded sampling of canonical field words
from fresh OS randomness for masks and routing salts. The public seed
reuses two visible masked rows. It contributes no new challenge entropy.

## Hiding the three digests

[The implementation](hiding.rs) applies a compressed variant of the
[Halevi–Micali construction](https://people.csail.mit.edu/shaih/pubs/hm96.pdf)
to each digest. Each digest M is eight base words containing 48 bits
apiece. Draw independent uniform Goldilocks words A[8], B[13] and
s[20] separately for each role. Use a one-byte role, 1 for the source,
2 for the product and 3 for the [weighted sum](#one-evaluation-point-for-the-entire-weighted-sum). Write field words as canonical little-endian u64
and the intermediate hash Y as its 48 raw bytes.

```text
Y    = SHA384("KP/HM/R/1" || role || A || B)
C[i] = M[i] + A[i] + Σ_{0≤j<13} s[i+j] B[j]
seal = SHA384("KP/HM/C/1" || role || Y || s || C)
```

The three 48-byte seals occupy separate fields in the diagnostic.
The prover reconstructs each commitment preimage independently,
multiplying by columns. The 41 words per commitment never travel to the reader.

Within the hiding construction A, B and Y denote local random words
and a hash. These are distinct from the private offsets, block address
and combined table above. Fixing the commitment preimage, including
the same A and B, fixes M given s and C. Ordinary binding requires
collision resistance of the domain-separated hashes of the complete
inputs and the commitment preimages.
The [finite counting argument](formal/README.md#hiding-the-digests)
treats Y as an arbitrary 384-bit function of A and B. It bounds the
statistical effect of each digest on its seal for fresh independent
coins. It gives no proof of knowledge of any vector. The parent still
checks only the source wrapper and uses the other seals for challenges.
The test drops the coins after private correspondence checks. A real
opening must verify these additional relations as well.

## One common remainder per vector

Let F be Goldilocks, E = F[ω] with ω² = 7 and K = E[Z] with Z² = ω.
After deriving u and v in E, continue the challenger with
`KP/ROUTE/QUARTIC/1` and both endpoints. Draw λ in the native basis
1, Z, Z², Z³. Require λ outside E. At τ = u + λ(v − u) require G(τ)
nonzero and a nonsingular mask matrix as described below. Invalid
draws abort. Both original tests remain in force.

Write τ = a + bZ with a,b in E. [The prover](orbit.rs) reduces X, U
and V separately, from highest coefficient to lowest, modulo

```text
M(T) = (T − u)(T − v)((T − a)² − ω b²).
```

Each remainder is a cubic over E. The [slot](inverse.rs) reconstructs
the translated triple below from the packet and public shifts. It
checks the same equation at u, v and τ, with ℓ and r′ taking the roles
of the private pads. The quartic equation uses two quadratic coordinates.
An inactive slot forces all twelve translated coefficients to zero.
The host checks correspondence to the original cubics during construction
and clears their owning arrays on drop. This does not guarantee erasure
of temporary copies.

The public query fingerprint under `KP/ROUTE/PUBLIC-CROSS/1` checks
the computation in the separate reader. The projection mixes include
a block of 300 base words per active slot. The eight late seal limbs
and the original 128 words are followed by λ, twenty powers, τ^(n+1),
τG(τ) and τ^n y, in four base coordinates each. The first scalar ρ, corrected
target and public weight evaluation take twelve more base words.
The second scalar σ is internal to the calculation. The six quartic words for the
single-point test use 24 base words. The 24 packet words and the
eight limbs of the new seal come last. Inactive outputs are zero. The adjusted targets are
public functions of the frame and statement.

[An independent contraction](verify.rs) checks the same equation on
the conceptual table [L − U, R − V, X, 0] with 22 monomial axes.
The low twenty are τ, τ², …, τ^(n/2). The last two are τ^(n+1) and
τG(τ). Two tables of 1,024 quartic weights use 65,536 payload bytes.
The calculation reads the original vectors without materializing a
fourth block. It compares each of the three quartic evaluations to
the corresponding remainder.

[The reference calculation](rails.rs) uses the witness to recompute the
diagonal, evaluate both equations by Horner's rule, sum the two triangles
of the product independently and recover all eight cubic coefficients.
It compares each remainder with its full vector at both endpoints.
Together the host checks all nine individual evaluations.

## Masked packet for twelve coefficients

[The packet](image.rs) uses arithmetic in E[T]/M for a fixed query.
Use the same letters X, U, V for the three private remainders. Put
a = T G(T) and c = T^(n+1) in this algebra. Use W = A + D for the
sum of private and public offsets. Here A names the 29 offset words
independently of the randomness used inside each seal.
Reconstruct s from the first two rounds of the public tape. For
0 ≤ i < 28 use round ⌊i/14⌋, coefficient ⌊i/2⌋ mod 7, limb i mod 2.
This skips the two forced zeros. Both slots connect directly to those
transcript targets. Reabsorb s after the product seal and before u, v
and λ. The [count](formal/README.md#masked-packet) requires a separate
argument about the joint distribution of the two seals and this prefix.

```text
d[i] = W[i] + Σ_{j=0}^{12} W[16+j] s[i+j]   (0 ≤ i < 16)
Zx = X + dx
Zv = V − R + dv
Zu = U − L + a dx − c dv
```

Pack d into dx then dv, each four extension coefficients, low limb
first. Send Zx, Zu and Zv in that order. The 192 coefficient bytes
contain only translated remainders. The third translation
does not use y. Substitution gives the exact identity

```text
a Zx − Zu − c Zv − Tⁿ y = a X − (U − L) − c (V − R) − Tⁿ y.
```

The reader checks the left side at u, v and τ. Write dx(A), dv(A)
for translations with W = A alone. The receiver inverts only the
public shift. It obtains

```text
X′ = X + dx(A)
V′ = V − R + dv(A) + r′
U′ = U − L + a dx(A) − c dv(A) + ℓ.
```

The residual a X′ − (U′ − ℓ) − c(V′ − r′) − Tⁿ y equals the original
residual for any cubics. Both slots check the translated equation and
the forward packet equation at all three points. The two free
translations use 208 multiply-adds. The conjugate of τ supplies the
fourth root, so the third translation is unique. The inactive slot
uses zero public shifts and a zero packet.

For reconstruction form dx(D), dv(D) by columns and evaluate
a dx(D) − c dv(D) at the three sites using the query multipliers.
Let h be the line through the two endpoint values and put
g(T) = (T − u)(T − v). Subtract h(τ) from the tower value and divide
by g(τ) using its conjugate. Write the result as k₀ + k₁τ by dividing
its high limb by b and correcting the constant. The translation is
h + g(k₀ + k₁T). This uses checked inverses for v − u, the norm of
g(τ) and b. Remove the public translations and restore ℓ and r′.
Separate forward checks compute the offsets by rows. The original
private X, U, V, L, R and A are absent from parent restoration.

This verifies a relation between cubics. The public equations alone
do not certify the translations or correspondence to X, U and V under
the two seals. Even the parent circuit has no proof of the inner
hashes, source encoding, product supports or reduction of the long
vectors. The private capture is available only to the host test.
The [conditional hiding bounds](formal/README.md#masked-packet) apply
to a specified public view. No packet can authorize a transfer.

## Computing all three remainders from the early source

The [source view](support.rs) takes the number of private classes from
the fixed layout. It checks the omitted suffix for zero. Its 494,111
base words comprise 493,655 private classes, 346 outer masks, 92 labels
and 18 free words. Occupancy never depends on the values in a witness.
The two ordinary anchor words land at physical positions 983,778 and
983,779. Each label with anchor k contributes its own weight minus the
weight at physical anchor k. This subtraction applies to every occurrence
of that anchor. The test reconstructs the full source, checks its digest
and checks y using the transposed weights on the compact coordinates.

The [direct calculation](middle.rs) computes the three cubics from those
coordinates and the eight pads. All polynomial operations below can be
performed modulo the same monic quartic M. Write a subproblem of length
m as T A Gₘ = Dₐ + Tᵐ yₐ + T^(m+1) Hₐ, and similarly for B. D and H
here exclude the pad cubics. A leaf has X = y equal to its input and
both sides zero. At the next level put w = Tᵐ, r equal to the next
point coordinate and q = 1 − r. The update is

```text
X = A + w B                    G₂ₘ = Gₘ (r + q w)
D = r T Gₘ A + w (q Dₐ + r Dᵦ)
y = q yₐ + r yᵦ
H = q Gₘ B + q Hₐ + r Hᵦ
```

The cross term w(q T A Gₘ + r T B Gₘ) supplies the middle coefficient.
The other terms have degrees strictly below 2m or strictly above 2m.
No coordinate is inverted. Add L to D and R to H at the root. The
host compares every coefficient with independent long division of X,
U and V. The direct and tiled calculations avoid materializing the
late vectors. The full prover still constructs and hashes both vectors
before deriving the evaluation points.

The public multiplication tables hold 15,680 bytes. Each live input
chunk holds 1,024 base words. Only chunks that consist entirely of
fixed padding are skipped. These are local array sizes, excluding
recursion, worker stacks, the dense reference checks and the wallet.

## A query on the source and offsets together

[The tiled calculation](tiled.rs) uses the physical 1,024 × 1,024
matrix of X. Index weights wₖ in ordinary multilinear order, so
G has the reversed weights. Work in E[T]/M. Define h₀ = 0 and
hₖ₊₁ = T hₖ + wₖ. Then hₙ = G. The strict high quotient H of
T X G has remainder Σₖ Xₖ hₖ. For d = 1,024 and w[id+j] = p[i] q[j],

```text
h[id+j]     = T^j h[id] + p[i] h_low[j]
h[(i+1)d]   = T^d h[id] + p[i] h_low[d]
V           = R + H
U           = L + T G X − T^n y − T^(n+1) H
```

Here h_low uses the q weights. The two tables store powers, prefix
weights and a middle weight in 294,912 bytes of array payload. Each
worker contracts a 1,024-word chunk. The layout alone decides which
chunks can be skipped. The final sum uses exact field addition.

[The scalar calculation](scalar.rs) independently builds four pairs of
vectors over K for one combination of the seven terms in order

```text
y, Zx(u), Zv(u), Zx(v), Zv(v), Zx(τ), Zv(τ).
```

Weight them by successive powers of ρ starting at one. For each site
z let α and β denote its two powers. The three right vectors are zʲ,
with left vectors α z^(id) + β h[id](z). The fourth left vector is pᵢ.
Its right vector is qⱼ + Σ_z β h_low[j](z). This rank bound applies
to one combination over K on the physical matrix. The source map
transposes these weights onto 494,111 compact coordinates, including
each subtraction at an anchor.

For coefficient k of dx and dv the low-limb weights are Σ_z α zᵏ
and Σ_z β zᵏ respectively. Multiply each by ω for its high limb.
These give the first 16 weights cᵢ on A. Append the 13 weights
Σᵢ cᵢ s[i+j] on its tail. Subtract the dot product of these 29
weights with D from the target derived from the packet. The result
uses the private A alone. This gives one public linear functional over
494,140 base words for each ρ. The graph checks the source
width by itself. The scalar test checks the combined width against
2¹⁹ after adding the offset coordinates. The two four-column tables
and 29 offset weights take 263,072 bytes per scalar, excluding scratch.
The private check runs for ρ = Z + i with i from 0 to 6. Each
polynomial has degree at most six, so agreement for the same source
at all seven scalars determines every term. The public equations then
fix Zu. No security is assigned to the deterministic scalars.

## One weighted claim on both sealed inputs

[The functional](functional.rs) reads eight additional base words from
the challenger after the quartic draw. A fresh challenger observes
`KP/ROUTE/CROSS/1` one byte per field word, the occupied class count,
those eight words, the 29 public shifts D and all 24 packet words.
Each slot squeezes four quartic scalars ρ, σ, t and η in that order,
followed by 22 quartic coordinates b, low bit first.
The coordinates test the evaluation of public weights. They cannot
serve as challenges for later messages that have yet to be absorbed.

Use the previous α and β at each z in (u, v, τ). Let a = z G(z)
and c = z^(n+1). The early query uses X and the high quotient H
computed from X. The late query additionally checks U and V from
the second seal. For each z add the following to the early residual,
where dx and dv include both A and D.

```text
σ α [(U−L)(z) + a dx(z) − c dv(z) − Zu(z)]
+ σ β [(V−R)(z) + dv(z) − Zv(z)].
```

The coefficients on dx and dv become α + σ α a and
β + σ(β − α c). Use these in the same 16 head weights and 13 tail
weights to obtain a new vector d. The circuit constrains two
independent evaluations of the adjusted right hand side.

```text
T = y + Σ_z [α Zx(z) + σ α Zu(z) + (1+σ) β Zv(z)] − ⟨d,D⟩
  = y + Σ_z [α X′(z) + σ α (U′−ℓ)(z) + (1+σ) β (V′−r′)(z)].
```

The first expression uses the packet and the transposed offset map.
The second evaluates the reconstructed cubics by Horner's rule,
subtracting both public pads. The same private A, L and R must be
used throughout. Define Jⱼ = σ Σ_z α zʲ. Replace the original physical
weights w on X at B through B + 63 as follows to get W.

| Relative positions | Weight |
|---|---|
| 0–28 | d |
| 29–31 | Zero |
| 32–35 | −J₀ through −J₃ |
| 36–39 | −ρ J₀ through −ρ J₃ |
| 40–63 | Zero |

Before checking the layout the private equation is

```text
⟨[W, 0, J, ρJ], [Y, 0, U, V]⟩ = T.
```

### Required zeros and degree endpoints

[The layout check](span.rs) uses the actual scatter, including the two
anchor corrections. Its allowed indices form the prefix [0, c + 72)
for c occupied classes and the following seven fixed half-open intervals.

| Bounds | Contents |
|---|---|
| [524288, 524290) and [786432, 786434) | Four labels |
| [983434, 983780) | 346 outer masks including both anchors |
| [1048448, 1048477) | 29 private offsets |
| [1048480, 1048488) | Eight private pad coefficients |
| [1048512, 1048530) | 18 fresh coefficients |
| [1048560, 1048576) | 16 labels |

Let S be the complement in [0, n), n = 2²⁰. At c = 493,655 this gives
494,148 allowed and 554,428 forbidden positions. The scattered class
and mask coordinates already include the two anchors. The label shear
is invertible by adding those labels back. Since the product starts
with the indeterminate and has degree at most 2n−1, U₀ equals the constant
coefficient of the first pad and Vₙ₋₁ vanishes. The four coefficients
of the second pad cannot affect
the last entry. Use the same sealed vectors in the combined equation

```text
Z(t) = Σ_{j ∈ S} Yⱼ tʲ + Vₙ₋₁ tⁿ + (U₀ − Y[B+32]) tⁿ⁺¹
⟨[W, 0, J, ρJ], [Y, 0, U, V]⟩ + η Z(t) = T.
```

The sender streams all 3n data positions. A zero block supplies padding
to 2²² positions. The sender also checks both endpoints directly.
The original compact and physical early checks, all seven deterministic
scalars and independent full product checks remain in place. All private
checks are local to the sender.

## Computing the 22-coordinate public weight

For j < 20 write tⱼ = bⱼ. These coordinates are distinct from the scalar t. With p = (1−t₆) ∏_{i=7}^{19} tᵢ and t*
obtained by fixing that prefix, the panel contributes one correction.
Here C is the 64-entry weight block in the table above.

```text
Yweight = MLE(w,t) + p (MLE(C,t₀…t₅) − MLE(w,t*))
Uweight = σ Σ_z α ∏_{i=0}^{19} (1 + tᵢ (z^(2^i) − 1))
weight  = (1−b₂₁)(1−b₂₀) Yweight + b₂₁ (1+(ρ−1)b₂₀) Uweight
```

The native reader contracts the early rank-four tables and a rank-three
table for both late vectors. The latter takes 98,304 bytes in addition
to the early arrays. The sender also checks the dense defining sum.
Each parent uses a high-bit-first scan with state g and three lanes.
For each site z, initialize its lane to α and let g start at one.
Precompute Jᵢ(z) = z^(2^i) − 1 and
Cᵢ(z) = β (1−rᵢ) ∏_{j<i} (rⱼ + (1−rⱼ) z^(2^j)).
Use the incoming g for all three lanes at bit i.

```text
lane ← (1 + tᵢ Jᵢ(z)) lane + tᵢ g Cᵢ(z)
g    ← ((1−tᵢ)(1−rᵢ) + tᵢ rᵢ) g
```

After bit 6, subtract p times the fixed prefix state from the actual
prefix state. The last six steps are linear in that state, so they run
once. Add g and the lanes, then add the selected panel. The three late
products use the same powers without the prefix subtraction. No inverse
or nonzero condition on ρ, σ or b is needed.

For the layout contribution write δ(j) for the multilinear basis at
the low 20 coordinates of b. To sum δ(j)tʲ over j < m, start the
partial sum A at zero, the full sum P at one and scan from low bit
to high bit. Use the incoming P on the right hand side.

```text
l = 1 − bᵢ       d = bᵢ t^(2^i)
A ← l A                 if bit i of m is zero
A ← d A + l P           if bit i of m is one
P ← (l+d) P
```

Use P for m = n. Subtract the occupied prefix and the seven interval
sums from P to obtain H for S. The moving cutoff uses bits wired to
constants. The native reader descends from the high bit, adding each
complete lower subtree when the cutoff takes the upper branch.
The extra weight at selectors x = b₂₀ and z = b₂₁ is

```text
η [(1−z)(1−x)(H − tⁿ⁺¹ δ(B+32))
   + z ((1−x)tⁿ⁺¹ δ(0) + x tⁿ δ(n−1))].
```

This calculation uses no divisions. Both routing batches absorb ρ, T
and the combined public weight.
Inactive slots absorb zeros. These values add no transmitted bytes.
The [reader](routing_wire.rs) rebuilds the calculation from the public
statement, fixed table and diagnostic bytes. A recipient still needs
a hiding proof of the private equation under the two actual seals,
including field, layout and degree restrictions. The scalar test is
conditional on those bindings. The [formal notes](formal/README.md#from-a-sealed-table-to-a-weighted-claim)
explain its scope.

## One evaluation point for the entire weighted sum

[The prover](single.rs) embeds the live blocks A = (Y,U,V) in K.
Let W₀,W₂,W₃ include the support and endpoint corrections above. For
each vector A write A(X) = Σᵢ Aᵢ Xⁱ and Rev(W)(X) = Σᵢ Wᵢ Xⁿ⁻¹⁻ⁱ.
The coefficient of Xⁿ in the polynomial below is the required dot
product because the two indices coincide exactly on that diagonal.

```text
C(X) = X [Y(X) Rev(W₀)(X) + U(X) Rev(W₂)(X) + V(X) Rev(W₃)(X)]
     = P(X) + T Xⁿ + Xⁿ⁺¹ Q(X)
```

P and Q have n coefficients each, with P₀ and Qₙ₋₁ zero. The prover
accumulates three convolutions in the same frequency buffer and
performs one inverse transform. Its six forward transforms use
decimation in frequency, the inverse uses decimation in time. The
transform length 2n avoids wraparound. The buffer holds C/X, so entry
n−1 must equal T and the spare last entry must vanish. Prepend zero to
the lower slice. The transform arrays use 200 MiB including twiddles,
excluding the rest of the prover. The two private arrays are cleared
on drop. This gives no guarantee for scratch copies or process memory.

Hash `KP/ROUTE/CROSS-PQ/1`, a fresh 32-byte salt, n as a little-endian
u64, P, then Q. Each K element uses four little-endian canonical u64
limbs. Commit to this digest with role 3 and independent coins. Absorb
`KP/ROUTE/AT-Z/1`, the eight binding words, ρ, σ, t, η, T, the public
weight at b and the eight new seal limbs. Draw z in K. The sender
checks the following by five separate Horner evaluations.

```text
z Rev(W₀)(z) Y(z) + z Rev(W₂)(z) U(z) + z Rev(W₃)(z) V(z)
− P(z) − zⁿ⁺¹ Q(z) = zⁿ T
```

The reader contracts the rank tables at z and z¹⁰²⁴, corrects the
reserved block with a factor z⁶⁴ and computes geometric prefixes by
doubling. The circuit uses factors (z^(2^i),1) on the two branches of
bit i. It accumulates the prefixes from low bits, and the three weight
lanes from high bits. Both algorithms work at z = 0, −1 and t.
The source pad term has power z⁹⁵, the first U term zⁿ⁻¹ and the last
V term power zero, before the outer multiplication by z.

**TODO** Prove this last equation against all three precommitted
inputs in zero knowledge. Enforce the coefficient domains and lengths,
the original layout and both endpoint conditions. Both parents derive
z, the three weights, the coefficient of Q and the right side. The
coefficient of P is fixed at −1. Neither parent receives the five
values or a proof of their linear combination. Changing a limb of the
new seal changes z in the replay test. This tests challenge dependence
only. It gives no authentication of the claim.

## One linear equation per parent

[The packed check](linear_form.rs) uses the direct product E × E × K
with z = (u, v, t) for the two quadratic points and the quartic point.
Each equation stays in its own coordinates. With a = z G(z) and
c = z^(n+1), the weights on X, U, V, L and R at index j are respectively

```text
a zʲ,  −zʲ,  −c zʲ,  zʲ,  c zʲ.
```

The target is zⁿ y. The first three vectors have n entries each and
the last two have four each. A native pass over 3n + 8 coefficients uses
two 1,024-entry power tables. In each active parent the circuit evaluates
the same expression on the translated cubics by Horner's rule, sharing
ℓ − U′ and r′ − V′ across points. It checks four quadratic coordinates separately
and keeps the parents separate. No batching randomness or new field
assumption is needed for the identity. No opening is serialized.

Direct replay of all three hashes in each slot with the [current
compression circuit](source.rs) would require 65,537 source blocks,
262,145 product blocks and 524,289 blocks for P and Q. Each block has
64 expansion sums, 160 round sums and eight feed-forward sums. A regular
sum uses six sigma gates and two limb gates. A feed-forward sum takes
two limb gates. At 1,808 gates per block, compression alone would take
3,080,727,136 gates across both slots. Including three five-block seal
computations per slot raises this to 3,080,781,376, excluding input
packing and the existing public wrappers. This count applies only to
direct expansion using these gates.

## Joint masking at fixed points

For each t in (u, v, τ), form the eight weights

```text
(1, t, t², t³, t^(n+1), t^(n+2), t^(n+3), t^(n+4)).
```

Expanding in the native bases gives two rows for each endpoint and
four for τ. [The public calculation](joint.rs) constructs this matrix
from the exponents, eliminates it and checks both inverse products.
The circuit instead expands the determinant by minors using the
query weights. The active-slot guard requires a nonzero determinant.
The prover recovers the eight source pads from the three differences
U(t) + t^(n+1)V(t) − tG(t)X(t) + t^n y and checks every word.

For fixed accepted points and fixed unmasked data, the eight independent
uniform pad words make the three **combined** masked sides jointly
uniform in E² × K. The same conclusion applies separately to the
adjusted targets. It excludes their simultaneous release, individual
vectors, seals and adaptive query selection. Neither raw side is published.

## Masking the individual evaluations

[The encoder](sizing.patch) samples 18 more base words p at positions
s through s+17 with s = 2²⁰ − 64. The entire aligned 32-word block has
zero public weights. The first five point rounds have zero contribution
from it. At fixed draws its subsequent influence on point messages is
through the single quadratic word δ = Σⱼ χⱼ pⱼ, with χ the low five-bit
basis. The previous 92 encoding masks and all 346 outer mask words remain.

For a change to these 18 words, put

```text
P(t)   = Σⱼ pⱼ t^j
H(t)   = Σⱼ pⱼ Σ_{k<j} χₖ t^(j−1−k)
top    = (1−r₅) ∏_{i=6..19} rᵢ
prefix = Σ_{k<s} χᵣ(k) t^(s−1−k)
ΔX(t)  = t^s P(t)
ΔV(t)  = prefix P(t) + top H(t)
Δy     = top δ
```

[The native check and both slots](block_mask.rs) require nonzero top
and 18 nonzero pivots without row swaps. The rows are the coordinates
of P at u, v, τ, followed by H in the same order and the two coordinates
of δ. The circuit builds H one column at a time by h₀ = 0 and
hⱼ₊₁ = t hⱼ + χⱼ. It uses unit denominators for these guards in
inactive slots. The host separately constructs the 26-column map to
(y, X, U, V) using all 18 block and eight cubic directions. It sums the
low triangle directly, then solves for the high part. A full-length
test compares a dense linear combination with the actual convolution.

At fixed accepted challenges and δ, the 18-word block leaves 16 free
base coordinates for X and V at the three points. With fixed cubics
these determine U. With all eight cubic words independently uniform
and the earlier eight-column guard, all 24 coordinates are jointly
uniform for fixed challenges. The private source preimage includes the
cubics. After replacing its seal, the outer wrapper and shifts are
deterministic public functions. The [conditional model](formal/README.md#individual-evaluations)
keeps the cubics fixed. No individual response is sent. These
statements exclude any future opening proof.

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
values from each parent. The two batches share a sponge state after
`KP/ROUTE/PAIR-CROSS/1`, the 155 child words and two 1,024-word slot
transcripts. The 2,224 words fill exactly 278 rate-eight blocks.
Each branch then absorbs its own index and eight fresh salt words.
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

At each step a child process of the same test executable receives
only the canonical diagnostic on stdin and a SHA-384 fingerprint of the
expected 155 words through a test-only variable. It rebuilds the plan,
the public table and all query weights. The caller checks the returned
fingerprint of that public computation. This checks reproducibility
against a caller-supplied statement. It grants no authority over the
key or individual reads.

| Inlined contribution | Bytes |
|---|---:|
| Early source seal | 48 |
| Eight degree-seven and seven degree-eight rounds | 1,792 |
| Masked wires | 848 |
| Terminal point reduction | 624 |
| Masked U and V seal | 48 |
| Two sets of six coordinates | 192 |
| Subtotal before the masked packet | 3,552 |
| Three masked cubics | 192 |
| Joint seal of P and Q | 48 |
| **Total inlined** | **3,792** |

The diagnostic adds the 1,240-byte statement and 52 bytes of framing.
It occupies 5,084 bytes. Its layout is `SinglePointRequestV1` with
the compact Norito flags and an exact 5,032-byte body. The 29-head
standalone model uses 4,622 bytes before the packet, 4,814 after
the packet and 4,862 with the additional seal. That spends 48 of the
306 available bytes, leaving 258 for authentication. This model omits
the missing opening. The signed records still use FRI.

[The formal results](formal/README.md) cover the conditional interactive
routing calculation, selector alignment, the direct product identity,
the common reduction, block masks, conditional hiding counts, local
SHA-384 arithmetic and the single-point reduction.
They assume correct terminal reads of one fixed public table. They do
not prove end-to-end hiding, Fiat–Shamir security, soundness of the other monetary
rounds, quantum knowledge extraction or recursive composition. The
auxiliary key has no monetary authority. A complete replacement would
need to establish all of these properties and close the layout again
with both private opening verifiers present.

## Reproduction checks

Only the test relation routes 49 of the 53 wires. Each sigma gate
checks 47 Boolean inputs, two ternary selectors and two partial sums.
A limb gate combines six partials covering three phases of 11, 11 and
10 positions, with the two halves exchanged in the second copy.
It checks 32 output bits and the three carry bits, both packed values,
the subtraction flag and the full sum. Two such gates cover a word.
The auxiliary builder uses a separate domain and four arity-eight
folds. Its 22 queries expose 1,606 terms for the blinding calculation,
which reserves 4,828 rows. It retains the same expansion rate,
grinding and zero-knowledge policy. The wallet suite stays unchanged.

The three-leg test uses 24,511 pre-finalization gates and 25,600 aligned
rows in the reduction. Alignment repeats constraints only in the public
plan. The builder adds no-op rows, blinding and padding separately and
checks an exact final degree of 32,768. The stable plan has ten gate
families, 493,655 private classes before zero padding and 1,258,672
nonzero routing entries. The 183 public words include both complete
carries. The auxiliary FRI proof takes 139,064 bytes and stays local.
Neither the unused rows nor the auxiliary proof count as an opening.

The test checks the 5,084-byte canonical request on all 11 steps,
including three Receives. It checks 21 changes per batch per Receive.
The routing timer includes these negative checks. Each Receive
uses two distinct active parents. The log field `private_tensor_reads`
counts the four original reads. The `quartic_circuit` line counts all
six translated and six packet equations and 24 translated coefficients
across both slots. At each step the reader tests changes to 24 packet
words and 28 prefix words, including a noncanonical encoding of each.
Eight changes to the source seal are checked against a full replay.
The prover changes each of 29 offset words independently.
The `panel_query` line compares a full private contraction, a compact
contraction and the dense public evaluation to the reader's calculation.
The `joint_query` line checks the combined private sum and full public
interpolation before the layout correction. The `support_read` line
checks the combined result and its public projection. These timers
overlap. The `support_slot` lines count the 309 additional gates in each
slot, already included in the `panel_slot` total.
Each `single_slot` adds another 604 gates at convergence.
The `single_private` line times the convolution and the whole private
check. The `single_frame` line covers all eight new seal limbs.
The `middle_fold`, `tiled_input` and `compact_scalar` lines check
the private input by three methods. The `joint_form` line reports
the eight base coordinates for the full linear check. These are private
prover checks. The separate role of the ordinary verifier is unchanged.

The [conditional count](formal/README.md#joint-distribution-of-the-masked-words)
covers the 3,264 bytes of masked messages. The
[joint count](formal/README.md#joint-count-with-both-masked-evaluations)
includes those messages and the three evaluations each of X and V.
It fixes the cubics and uses independent reference seals. In that
model the first five challenges can depend on the visible messages.
Preserving the low fold preserves the entire target tape. This
excludes routing coordinates, any additional opening messages and
the effect of conditioning on acceptance in the real wallet.
