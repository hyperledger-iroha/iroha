# Four-lane Send commitments and a two-parent Receive

This isolated experiment uses two genuine Send witnesses from the
[rotated wallet](../fold/README.md). The first Send is the receiver's
previous state on the return leg. The second is the incoming payment.
The replacement Receive checks both openings and the original private
monetary transition, including its Lamport intent.

**The profile exceeds both byte limits.** The Receive is terminal. Its
verifier key and public inputs differ from those of the Send circuit.
The signed control exchange supplies the ancestors, redemptions and
settlement. A wallet cannot spend the terminal credit again.

## Opening equations

[table.rs](table.rs) represents four degree-below-32,768 polynomials
by interleaving their coefficients. For an indeterminate X set T = X⁴.
The commitment authenticates one value per group at a queried X.

```
A(X) = P₀(T) + X P₁(T) + X² P₂(T) + X³ P₃(T)
R(X,z) = P₀(z) + X P₁(z) + X² P₂(z) + X³ P₃(z)
A(X) − R(X,z) = (T − z) Q(X,z)
```

Reading the four coefficient classes separately gives four ordinary
divisions by T − z. Each quotient has at most 32,767 coefficients, so
Q has degree below 131,068. Group 30 also opens the same two permutation
polynomials at gz, with g the row root of unity. Independent weights
combine the 42 local quotients and the shifted quotient. Multiplication
by T + ρ gives a polynomial of degree below 131,072.

[mod.rs](mod.rs) commits the blinded wires, products and quotient in order
before drawing their respective challenges. It checks the PLONK identities
and derives all ten projections and the seven column rounds from the raw
evaluations. The proof still sends the individual evaluation claims. It
does not authenticate just one reduced scalar. [fri.rs](fri.rs) checks
22 positions and three arity-16 folds on a domain of size 2²³.

[circuit.rs](circuit.rs) pins both key suffixes, recomputes the transcript,
checks the unique Goldilocks representation before selecting the low
23 bits and requires distinct fourth powers. The public output binds the
147 monetary words of the return, both ordered parent statement hashes
and all six private-oracle roots. The independent verifier rebuilds the
Receive key from the installed wallet parameters and public columns.

[top.rs](top.rs) shares the top three levels within each of the seven
trees. The high bits survive all low-bit FRI folds. The circuit derives
the visited quarters from these bits, checks the lower path against the
selected frontier node, checks every supplied upper sibling, and hashes
each traversed branch up to the root. An unvisited sibling contributes
its authenticated digest without requiring its descendants.

On the two-leg fixture, the relation uses 1,905 rows and the two parent
checks use 11,648 and 11,647 additional rows. The combined 25,200 rows
fit the 32,768-row domain after setup, blinding and padding. This is a
size result for the separate Receive circuit. The 179-word public output
is incompatible with the cyclic wallet's 155-word interface.

## Byte accounting

Each Send opening has the following fixed layout before adding the
wallet's public statement, history, transfer framing and signature.

| Component | Bytes |
|---|---:|
| Three roots and 165 quadratic evaluations | 2,736 |
| Public source rows | 2,112 |
| Private source rows and salts | 7,392 |
| Four source authentication paths per position | 64,768 |
| FRI evaluations | 16,896 |
| FRI paths | 31,680 |
| FRI roots, final coefficients and nonce | 616 |
| Norito framing | 53 |
| **One opening** | **126,253** |

The private source rows alone exceed 5,120 bytes. Sharing upper hashes
in the circuit leaves the encoded path lengths unchanged. The calculation
is specific to this profile.

The independent host reader reproduced the complete fixture lengths.
Standalone sizes include the restored statement and canonical framing.
A transfer projects the statement against its parent and carries one
3,309-byte ML-DSA-65 signature.

| Record | Standalone proof | Signed transfer |
|---|---:|---:|
| Outbound Send | 126,510 | 129,758 |
| Return Send | 126,607 | 129,855 |
| Return Receive | 132,185 | 135,240 |

## Privacy boundary

Each private group has a random mask lane. Two extra four-lane mask
groups provide independent extension-field coordinates. For **fixed**
samples and challenges, with matching payload evaluations and nonzero
basis determinant, a change of mask coefficients can cancel the sampled
row differences and every coefficient of the combined quotient.
[mask_test.rs](mask_test.rs) checks the translation at full degree.
The test assumes the raw claims agree. Adaptive hiding of those claims,
the commitments, transcript and recursive ancestry, as well as knowledge
soundness and quantum security, remain unproved. Duplicate fourth powers
are rejected. The experimental driver has no production retry policy.

The Lean statements [packing_iff](proof/Packing.lean),
[geometric_iff](proof/Geometric.lean) and [fixed_view](proof/Construction.lean)
cover the coefficient identities, shared shifted polynomial and conditional
mask construction. With Lean 4.30.0 on PATH, run
`bash mobile/packed/proof/check.sh` from the experiment directory to check
all 15 modules and the 96 theorem axiom reports. These lemmas assume the
specified field operations and do not prove Rust correspondence.

## Host replay

From the experiment directory stage a new private directory outside all
checkouts with `python3.12 -B mobile.py --packed-study NEW_DIR`. In
`NEW_DIR/wallet`, run the following with the approved rotated wallet
pin, setup, column cache and their SHA-384 digests. Use an absolute path
to a new output directory. The harness creates volatile test identities.

```sh
cargo test --release --locked --offline --lib recursive::packed
cargo build --release --locked --offline
bin=target/release/kagemusha-pq-recursive
"$bin" run "$pin" 1 "$out" "$setup" "$sha" "$columns" "$cache"
"$bin" verify-packed "$pin" "$out" "$setup" "$sha" "$columns" "$cache"
"$bin" verify "$pin" "$out" "$setup" "$sha" "$columns" "$cache"
```

The comparison frames use the same authorized state changes as the
controls. Each ML-DSA signature commits to its exact proof and parent.
The packed credit binds the second packed payment. The dedicated profile
marker is inside the signed input. `verify-packed` reads only the seven
files `pins.bin`, `grant.bin`, `request1.bin`, `request2.bin`,
`packed-payment1.bin`, `packed-payment2.bin` and `packed-credit2.bin`.
The roster in this fixture is for test consistency only. The two raw
`packed*.norito` files serve the independent size reader.

Full `verify` additionally checks both control legs, redemptions,
settlement, replay rejection and equality of the three statements.
Neither command authorizes spending. The comparison covers this exact
two-leg workload only.
