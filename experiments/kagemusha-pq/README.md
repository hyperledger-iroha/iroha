# KAGEMUSHA · experimental recursive wallet

This standalone Rust workspace runs offline with freshly generated software
keys and a local allocation. It has no node entry point, wallet import,
production proof selector, deployment path or network client. The existing
KAGEMUSHA protocol and its accounts keep their existing behavior.

The [disclosed-history examples](disclosed.md) replace private openings
with signed public event replay. The [per-event version](approved.md)
carries original approvals for each transfer and exit and limits the
size of the history. Both expose earlier transfers. The private wallet
accepts neither their allocations nor their proofs.

## What is verified

* Each wallet proposes its public enrollment with `Identity::enrollment`.
  Each owner reviews the same ordered four-party roster, then calls
  `Identity::entry` once. The ML-DSA-65 signature delegates an independent
  event-key tree to the exact issuer set, scope, circuit and allocation.
  Retain that signed entry for issuer retries. Changing another owner's
  key or allowance invalidates the delegation.
* Three out of four pinned ML-DSA-65 issuer keys sign the canonical Norito
  [grant](src/grant.rs). Issuance and verification check all four device
  delegations. The verifier supplies the expected scope, circuit and total
  reserve. The 36 KiB grant limit includes provisioning signatures. A grant
  represents a local test allocation. Independently secured ledger state
  would have to establish that the funds were actually reserved.
* The circuit exposes the common grant root, slot, sequence, operation, state
  head, operation tag, event digest, bounded history and cyclic verifier data.
  Each step reopens the enrollment leaf using a private owner secret. It binds
  the previous balance to the previous head, using four range-checked 32-bit
  limbs with explicit carry and borrow constraints.
* Bootstrap forces zero. Load consumes the exact approved allowance only
  immediately after Bootstrap. Send debits amount plus fee. Receive verifies
  the recipient's predecessor and the actual sender proof in the same circuit.
  It recomputes the sender's transfer tag from the grant, parties, recipient's
  exact predecessor, nonce, amount and fee. Only the amount is credited.
  Redeem closes the wallet for the entire balance at its enrolled destination.
  The final event is reserved for redemption.
* Both recursive verifier gadgets always run. An absent child selects a
  separately domain-separated, fixed, empty circuit. Every active child uses
  the current verifier and carries the same verifier data. The outer verifier
  checks those data against the locally compiled or independently pinned
  key. It never selects a circuit from payment bytes.
* Every step requires a private [Lamport signature](src/authorization.rs)
  from its enrolled event tree. This includes Bootstrap, Load, Send,
  Receive and Redeem. The [relation](src/relation.rs) verifies the exact
  transition including every inherited head. The two recursive checks
  enforce the same authorization on every active parent.
* Current Request, Payment, Credit and Redemption frames require ML-DSA-65
  authorization. Each Payment, Credit and Redemption includes one active
  approval even after combining other owners' histories. An independently
  received descendant proves the delegated event approvals of its ancestors.
  It cannot establish that each ancestor produced a particular ML-DSA wire
  signature. The distinction matters for hardware custody and policy review.
* The settlement book checks signed, proved exits, rejects a second payout per
  slot and rejects conflicting histories before mutation. The optional
  [journal](src/journal.rs) restores the book by rechecking the exact signed
  exits. Separate books cannot enforce global uniqueness. In-process wallet
  retries can retrieve either side's reserved quote, the pending payment,
  a receipt or a redemption note.

## Proof and transport boundaries

The backend is [qp-plonky2 1.6.0](https://docs.rs/qp-plonky2/1.6.0/).
The circuit uses Goldilocks with a quadratic extension, a Poseidon2
permutation, polynomial commitments using Merkle trees, FRI and witness
blinding. Native and recursive hash modes agree on overwrite absorption,
length-tagged leaves and constrained sibling order. See [suite.rs](src/suite.rs).
The 32,768-row circuit uses 53 wires, 40 routed wires, 22 queries, rate
1/64, one grinding bit, three arity-16 reductions and cap height zero.
The backend commits to three private trees and three FRI trees, each with
one root. The wire representation recovers all six roots from
the signed openings. The first five trees need a top sibling only if every query
lies on the same side. With at least eight distinct final leaves, the last tree is reconstructed in full.
This circuit requires its own independently approved setup and cache.
The backend requests 128 bits under its conjectured FRI estimate. The
product of the query count and rate bits is 132. This arithmetic alone
establishes neither a concrete soundness bound nor equivalence between
different choices of parameters. See the discussion of
[FRI soundness assumptions](https://eprint.iacr.org/2024/1161).
A reviewed quantum security level,
zero-knowledge analysis of this composition, hash parameter review, recursive
index decomposition assumptions and side-channel assessment are outstanding.
The [ML-DSA standard](https://csrc.nist.gov/pubs/fips/204/final) covers the
signature primitive. It does not certify this wallet or proof system.

The [three-row Poseidon2 gate](src/suite/thirds.rs) constrains the swap bit
and four lane differences in the first row. It applies the preamble and
three external rounds. The second row completes the fourth external round,
all 22 internal rounds and seven S-boxes of the next external round. The
third row applies the remaining five S-boxes, mixes the lanes and completes
the last three rounds. Copy constraints link all twelve lanes at both
boundaries. Each row has degree seven. The backend's
`formal-export` feature supplies its exact pinned round constants and
mixing functions. The [setup codec](src/suite/serializer.rs) tags the gate
family and the row role explicitly. The circuit domain commits the selected
width, split and encoding. Gate tests compare both directions against the
native permutation, perturb each wire, check degree and prove agreement
between the base-field, extension and recursive constraint evaluators.

The local [Norito codec](src/wire.rs) fixes one V1 compact schema per role.
Payment and Credit use TransferFrameV1. The remaining roles use EnvelopeV1
with twelve bounded slots. Frames have a 2 MiB cap. Each field is bounded
by 1 MiB and by the stage's specific shape. All active proofs are signed in the canonical Norito
[CompactProofV1](src/recursive/compact.rs) representation. Transfer frames
carry a projection of that representation. Redemptions carry it in full.
The verifier accepts exactly one representation per role.
The compact transcript begins with 58 bytes. Pack the 22 ordered Merkle
positions, including duplicates, at 21 bits each, least significant bit
first. Bit 462 records whether **all** queried product and quotient salts
are derivable from their wire salts. Bit 463 must be zero. Private-column
openings and the grinding witness follow. When fewer than eight
distinct final leaves are queried, insert the eight final coefficients
between the openings and the grinding witness. No commitment roots
appear in the transcript.
The 65-byte statement suffix contains
the grant root, a byte with slot in bits 7–6, sequence in bits 5–3 and
operation in bits 2–0, and the operation tag. The public input count comes
from the pinned geometry. A 32-bit mask selects nonzero history heads
in slot and sequence order. Every slot must be a contiguous prefix and
the active slot must end at the indicated sequence. The verifier restores
the current head from that position and hashes its predecessor (zero at
Bootstrap), operation and tag to recover the event digest before deriving
any challenges. The encoder checks the reconstructed words against the
original public inputs. This removes 95 bytes of redundant fields.
The first commitment covers only
deterministic, unsalted public constants and copy constraints. The verifier
[reconstructs it](src/recursive/fixed.rs) locally or installs separately
approved public columns.

After signature verification, the decoder counts unique rows and missing
siblings across the three trees. It rejects a truncated initial section
or a partial field word before accessing the public column cache.
The decoder then uses the positions to fetch the
fixed rows and [rebuild three roots](src/multiproof/roots.rs) from the
private rows and sparse siblings. Each parent consumes either a known
subtree or exactly one sibling from the first query through that parent.
Missing and unused siblings fail. The verifier restores its own key,
derives ζ from the statement and the three PLONK roots, then evaluates
the public polynomials at ζ. It discards the later challenges of this
pass. Each omitted public evaluation saves 16 bytes.

The decoder also [restores the first quotient evaluation](src/recursive/compact/quotient.rs)
in each of two groups of eight. For t = ζ^N and the corresponding
vanishing value V, the missing term equals
Q₀ = V / (t − 1) − t · (Q₁ + t Q₂ + … + t⁶ Q₇).
The no-lookup profile uses the pinned backend's order for the initial Z,
permutation and filtered gate terms. Both restored values enter the
original transcript before batching. This saves another 32 bytes without
changing the underlying proof. An explicit copy of either term is invalid.

With the PLONK openings restored, the decoder derives the batching
challenge and [combines the initial rows](src/multiproof/initial.rs).
For each [commitment](src/multiproof/replay.rs) in order, it restores
the first queried slot of every leaf, checks all other inferred slots,
rebuilds the root and only then derives that fold's challenge. No
placeholder is an input to a challenge used by the decoder. After the
final coefficients are known, the decoder checks the grinding witness
and every supplied index in order **before** backend decompression.
The original cyclic verifier checks the full proof. Replacing six
32-byte roots with 58 hint bytes saves 134 bytes.

The [mobile prover](mobile/README.md) samples a fresh wire salt for each
leaf and derives the product and quotient salts using the same index and
distinct ChaCha20 streams. All three rows always open together. For each
distinct position this transmits 57, 10 and 16 field words and restores
57, 14 and 20 before hashing. With 22 distinct positions the reduction is
1,408 bytes, or 1,542 including root reconstruction. The independent-salt
stock prover transmits all three salts. The signed predicate is mandatory
and recomputed from the restored rows. There is one canonical encoding
per backend proof. This changes the joint distribution of the salts.
**Hiding for the new prover needs independent review.** Neither the
opening predicate nor the recursive verifier certifies how an earlier
prover sampled unseen leaves. The projection adds no history or witness evaluations. The [multiproof](src/multiproof.rs) uses
the backend's FRI compression with one inferred evaluation per distinct
coset. Transcript order selects that evaluation before the maps are
visited in ascending index order. Normally a transmitted row is followed
by its remaining sibling hashes. Both counts and branch positions come
from the verifier.

For a [late FRI fold](src/multiproof/tail.rs) with degree bound `d <= 256`,
domain size at most 8,192 and more than `d` explicit evaluations, the verifier
reconstructs the codeword and its paths. Distinct outputs of the preceding
fold supply known points in bit-reversed index order. Earlier projections
fill the remaining points from ordinary openings in ascending leaf and
slot order. No additional witness evaluations are disclosed.

The last commitment has degree bound 128 on 8,192 shifted points.
Eight distinct leaves of 16 points each suffice, counting inferred
values. Take the known points first and then visit the other slots
in ascending leaf and slot order until there are 128 distinct samples.
Interpolate on the actual shifted domain, reconstruct the tree, absorb
its root and fold each block of 16 coefficients at the resulting challenge.
This gives the eight final coefficients before the grinding check.
With fewer than eight leaves, use ordinary sparse openings and read
the final coefficients directly. The hints determine the layout.

With 22 distinct preceding outputs the final commitment takes 106
extension words (1,696 bytes). The projected transcript is 1,330 bytes
before the 65-byte statement suffix, or 1,458 bytes for a sparse final
tree. Reconstructed evaluations must agree with all known points.
Full consumption, canonical words, bytewise re-encoding and cyclic
verification are mandatory. This isolated encoding requires matching
peers and a matching setup.

A separate [opening experiment](mobile/README.md#authenticated-opening-experiment)
checks a sumcheck reduction with public commitments and a second FRI proof.
It has no role in the wallet verifier or payment format.

The [batched opening experiment](mobile/README.md#batched-opening-on-the-monetary-circuit)
combines 79 local and two shifted private claims with the pinned
public columns using a single low quotient and a short high correction.
The terminal opening uses no FRI. A recipient test reconstructs a parent
from signed records, including the PLONK prefix and public oracle. A
second test proves an authorized Receive over two private batched parents.
Both tests use independent outer FRI proofs. The original wallet circuit
still verifies FRI ancestry. The Receive proof has a different key and
cannot become another wallet parent. A separate multilinear evaluation
check has no authenticated terminal opening. None of these tests can
authorize a wallet operation.

A separately pinned [tensor study](mobile/tensor/README.md) authenticates
ten multilinear projections at the two PLONK row points. It runs the full
two-parent relation on 32,768 rows. It changes the FRI opening basis,
keeps the full query rows and paths, and still exceeds both byte limits.
The fixed table changes with the new gate. Its setup and records belong
only to this study. Adaptive hiding and recursive quantum soundness remain open.

The [hiding WHIR measurement](mobile/hiding/README.md) opens the same
ten targets on four fresh commitments to a real Send's coefficient tables.
The extra records are independently verifiable. Their roots lie outside the
signed recursive transcript. The masked terminal vectors alone exceed the
entire monetary proof budget for this representation.

Two additional isolated profiles reduce the ten projections to a single
22-variable evaluation. The [joint WHIR profile](mobile/joint/README.md)
binds a fresh commitment before zeta and the complete evaluation statement
in both parents. Each recipient checks an additional signed WHIR opening
natively. The [rotated FRI profile](mobile/fold/README.md) checks the
terminal in both parent circuits through the original commitments and two
linear expressions. Even its most favorable query layout exceeds 5,120
bytes. The [wire mask study](mobile/mask/README.md) checks an independent
linear model at the challenges of verified rotated FRI proofs. Adaptive
zero knowledge remains open. Neither profile is qualified for deployment.

The [four-lane study](mobile/packed/README.md) checks two packed Send
openings inside a separate return Receive. A single opening occupies
126,253 bytes. The Receive cannot serve as the next wallet parent.

The [cyclic study](mobile/cycle/README.md) restores a common 155-word
interface, checks both parents and spends the return credit. The
[padded study](mobile/padded/README.md) checks an additional masked
evaluation in both parents. The [functional opening](mobile/functional/README.md)
measures a direct two-point residue proof alongside the first Send.
The [joint parent commitment](mobile/sealed/README.md) binds both ordered
sets of ten checked evaluations in a 216-byte child commitment. It adds
83 gates before finalization and still authenticates the source tables
with the padded opening. All four studies exceed the byte budget.
None authorizes deployment.

## Authorization inside recursion

The four issuers' ordered public keys determine the authority digest.
All devices sign a SHA-384 commitment to the complete proposed allocation
and their own slot using a dedicated delegation role. That commitment binds
the authority digest, scope, circuit and every slot's ML-DSA public key,
owner commitment, allowance and event-tree root. The canonical grant includes
all four delegations. Each circuit enrollment leaf explicitly includes the
event-tree root along with the other monetary commitments.

The wallet independently computes the statement it intends to authorize.
The circuit reconstructs the same fixed-length input in public-input order
through the end of the history. Domain 109 covers grant root, slot, sequence,
operation, resulting head, tag, event digest and all 32 history cells. The
event digest binds the previous head. The Send tag binds both parties, the
recipient's predecessor, nonce, amount and fee. The Receive tag binds the
sender's head and transfer tag. The wallet requires a nonzero opening and
nonce in a Request and requires a funded wallet to load before requesting.

Each wallet samples eight independent Lamport keys. Each contains 256
pairs of four uniformly sampled Goldilocks words. Domain 201 commits to
the sequence, bit position, side and secret. Domain 202 commits to an
ordered key with a full header block. The depth-three tree uses domain 203
and a level index. The proof checks all 256 message bits in little-endian
order, rejecting a second integer encoding of a field element. Each private
opening reveals one preimage and the opposite public hash to the prover.
The constrained sequence selects the path. The public verifier learns no
signature openings from the frame layout.

Keep the enrolled identity in a named `Option<Identity>` and pass a mutable
reference to `Wallet::bootstrap`. Only a successfully proved and checked
installation takes it. A failed attempt retains the key and its reservation
for a retry with the approved grant and slot.

The signer reserves a sequence before exposing its witness. It erases the
consumed secret array and keeps only the most recent openings for exact
retries. A different digest at that sequence fails. A failed outgoing
attempt also blocks fresh receive quotes until the reserved intent finishes.
Use `reserved_send_request` to retrieve the original signed quote after a
failed debit proof. Retry `send` with those exact bytes and the same reviewed
terms. The wallet checks even the prefix and signature bytes, beyond the
event digest. After commitment it keeps the signed payment for retransmission.

A recipient signs a quote only if its current balance plus the amount and
fee fit the grant reserve. This necessary bound cannot establish the payer's
available funds. A signed request reserves the recipient until the matching
payment arrives. TODO: design authenticated abandonment and recovery that
cannot strand a debit in flight. Clearing the reservation locally is unsafe.
The proof backend may retain temporary witness copies. There is no guarantee
that it erases them.

This custom hash signature and proof composition requires independent
review. No standard hash signature profile is claimed. The
[state-management discussion in RFC 8554](https://www.rfc-editor.org/rfc/rfc8554.html#section-9.2)
illustrates the consequences of one-time key reuse. A restored signer can
authorize a second event and expose more secret halves. No durable anti-rollback
or hardware custody is implemented. The issuer must also prevent tree reuse
across grants and resets. A correctly signed active frame cannot supply a
missing recursive authorization.

## Active frames

The [active approval](src/approvals.rs) binds a 48-byte SHA-384 commitment
to the grant root, slot, prefix length and every ordered local head.
ML-DSA-65 signs this commitment together with the role-specific digest of
the ordered signing fields. The signing input for a transfer comprises the
SHA-384 digest of the exact parent frame, the full compact proof and the
prefix commitment. Payment binds the actual Request and Credit binds the
actual projected Payment. Only the 3,309-byte signature needs to travel
as separate authorization. Redemption also carries the 48-byte prefix.

The [transfer frame](src/recursive/compact.rs) encodes version 1, stage 3
(Payment) or 4 (Credit), the four-byte little-endian occupancy mask, the proof
transcript without its 65-byte statement suffix, new heads in mask order,
the FRI openings and the fixed-size signature. The mask
covers **every** occupied head. The active row length determines the sequence.
For Payment the authenticated quote supplies the sender and the inputs to
the transfer tag. Every occupied head is sent. For Credit the verified
Payment supplies the debit history and the inputs to the credit tag.
The signed quote supplies the recipient and its predecessor. An overlapping
predecessor must match and is included exactly once during reconstruction.
The new recipient head is always present on the wire.

The decoder reconstructs the statement from that context and the pinned
grant, checks the bounded full proof size and requires byte-identical
reprojection. It derives the prefix and authenticates the rebuilt signing
fields **before** expensive FRI work. The verified proof must independently
match the role, owner, prefix and party context. A Credit must preserve the
entire sender history and extend the exact recipient prefix. Conflicts,
holes, stale openings, duplicate heads and alternate encodings fail.
Both peers must implement this layout. The signature domain and circuit
pin alone do not distinguish transport layouts.

The [operating wallet wire specification](../../specs/kagemusha_wallet_wire_v1.md)
caps the envelope at 10,034 bytes, Ω at 5,120 bytes and σ at 3,520 bytes.
This experiment targets at most **10,033 bytes per signed Payment** and
**5,120 bytes for the complete monetary proof**. Count the canonical
`CompactProofV1` with its reconstructed statement and history separately
from the projected fields inside the signed transfer. Both exceed the
proof target. The 2 MiB input ceiling is only an allocation bound.
Include provisioning costs and signed grant bytes
when evaluating a first-contact exchange that requires them.

### Offline handoff size

[The comparison tool](compare.py) reports the largest observed sum of
Request, Payment and Credit from a single exchange. Acknowledgement
verifies the returned Credit locally. The experimental records already
include their signatures.

The separate `projected_ipm1` lines show the space available under a
10,033-byte budget per uncompressed [IPM1 message](../../specs/kagemusha_wallet_wire_v1.md#6-carriers).
They reserve the maximum companion sizes. A negative margin indicates
how many bytes must be removed.

| Message | IPM1 header | Payload prefix | Maximum companion | Signed record budget |
|---|---:|---:|---:|---:|
| Request | 84 | 16 | 4,096 | 5,837 |
| Payment | 84 | 16 | 2,048 | 7,885 |
| Credit | 84 | 0 | 0 | 9,949 |

For a known payer companion of C bytes the Payment budget is 9,933 − C.
These projections assume a record of the measured length fits the
operating envelope format. They do not establish interoperability or
change the existing envelope checks. QR redundancy, encrypted channel
framing and radio overhead are additional transport costs.

## Run locally

Use an isolated Cargo target directory with the repository's normal Rust
toolchain. These commands start in `experiments/kagemusha-pq`. The native
program takes no wallet data or keys.

```sh
export RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216
cargo test --release --locked -- --test-threads=1
cargo run --release --locked
cargo run --release --locked -- pin
```

The [four-wallet test](tests/relays.rs) checks the exact size of every active approval over six transfers and four exits. Two recipients
learn different prefixes from the first payer. They merge histories, pass
the funds on, then redeem in reverse slot order. It verifies every transfer
against the settled histories and checks payout replay and retained fees.

The [full-width reserve test](tests/reserve.rs) funds two owners with a
combined `u128::MAX`. It checks fee and balance overflow before a request
can reserve the wallet, then proves an exact debit with carries through
three limbs. The recipient's sole payout must cover both histories, leaving
exactly one fee unit. The payer cannot redeem a zero balance.

The no-argument run creates a new allocation of 100, sends 10 to a second
wallet, spends 4 back with a fee of 1, then verifies payouts of 94 and 5.
It checks both replays. `run PIN ROUNDS NEW_DIR` additionally checks the
64-character lowercase circuit pin and saves the first round's public test
records. `verify PIN DIR` compiles the full circuit and rechecks both payouts.
It requires both exchanges to appear in the authenticated histories. Its
roster comes from the exported test session. A real counterparty must supply
its own trusted `AuthoritySet`, scope and allocation to `Grant::verify`.
The export includes clear payment terms and public keys. No owner secret,
signing seed or witness is exported.

## Reusing verifier data

In a trusted host build, use `prepare PIN NEW_FILE` to export a canonical
Norito envelope capped at 512 KiB. It contains the verifier data, inactive key
and a blinded empty proof. The command reloads and verifies it before creating
the file. Record the printed SHA-384 separately. It identifies this particular
export and can change when the empty proof is regenerated. Both expected
pins must be provided by an independently authenticated source. Deriving
the expected hash from an incoming file would defeat this check.

* `verify PIN DIR SETUP SHA384` authenticates the exact bytes before decoding
  and checks the geometry, encoding, circuit pin, both role-specific cap
  digests and inactive proof. The first active proof rebuilds the public
  columns from the local circuit. It compares the full key and common data
  before caching the public coefficients and digests, discarding unrelated
  prover data. This costs cold verification time and transient memory. A
  long-lived verifier can call `Verifier::prepare_public_columns` before
  accepting traffic.
* `columns PIN SETUP SHA384 NEW_FILE` rebuilds and exports the public
  coefficients and upper tree digests from an approved setup. Four leaves
  share a stored root. The verifier evaluates those rows together and
  restores the bottom two path levels on demand. Retain the printed
  SHA-384 independently. The [cache](src/recursive/fixed/cache.rs) occupies
  45,613,140 bytes for this profile and has a 64 MiB input limit. It never
  travels with a transfer.
* `verify PIN DIR SETUP SHA384 COLUMNS COLUMNS_SHA384` installs the cache
  in a fresh verifier. Provision both expected hashes locally. The verifier
  checks the file hash, exact setup binding, circuit, geometry, canonical
  field words and cap. A failed installation stops the command. Cached
  verification runs the same proof and signature checks.
* `run PIN ROUNDS NEW_DIR SETUP SHA384` rebuilds the step prover once and
  compares the **entire** verifier key and common parameters before spending.
  It skips circuit sizing and local generation of the inactive proof. Its
  verifier shares the existing constant tree without a second allocation.
  The [staged mobile prover](mobile/README.md) can also consume the same
  authenticated public cache. The loader checks the cache against the
  coefficients generated locally before reusing the public tree.

The envelope installs no issuer trust and contains no proving secrets.
The verifier still relies on the authenticated implementation of each gate.
The circuit digest alone does not attest the source of the constraints.

The [path sharing study](mobile/README.md#path-sharing-experiment) has a
separate prover build. It changes the distribution of queries by choosing
among valid nonces. The normal wallet excludes that experiment.

## Android measurements

The [mobile build instructions](mobile/README.md) produce an isolated
low-memory prover. A normal build uses the original dependency. Use the same
setup and pins for both. With an approved handset connected over USB, run
the following from this directory.

```sh
python3 -B -m unittest discover -p 'test_*.py'
python3 -B pixel.py "$ARM64_EXE" "$NEW_OUTPUT_DIR" --pin "$PIN" --rounds 3 \
  --setup "$SETUP" --setup-sha384 "$SETUP_SHA384" --peak-limit-mib 512
```

The runner requires a single USB handset and defaults to the Pixel 6.
For an authorized physical 4 GB target, use `--model "$EXACT_MODEL"
--max-mem-kib 4194304` and check the hardware SKU separately. The bound checks
kernel-reported MemTotal before transfer. It cannot emulate another device.
The optional 512 MiB threshold above is a post-run per-process budget and does
not limit allocations. It excludes the OS, the Android application and any
other processes.

The runner uses a temporary directory, checks the transferred executable
and setup, runs four workers, verifies ten public files by SHA-256 and
removes its temporary handset files. It installs no APK. With the setup,
a fresh verifier process audits round one before file retrieval. Without
both setup arguments, the phone compiles from scratch and skips this extra
process. Each new state is proved and checked before local mutation.

Stage times use a monotonic clock. Both wallets share one prover. `leg_1`
includes request, send, receive and acknowledgement after bootstrap and
load. `round` includes both legs and exits. Android VmHWM is cumulative
within each process. The first fresh verifier's `verify_public` includes
a column rebuild, both settlement stages and both transfers. With
`--columns FILE --columns-sha384 HEX`, a second fresh verifier audits
the same records after a timed `install_columns`. Include `open_setup` and
any installation time in cold audit totals. Both totals exclude process
startup and USB overhead.

## Durable local reconciliation

The [settlement example](examples/settlement.rs) accepts arbitrary signed
redemptions for one independently approved four-wallet grant. Each invocation
opens a fresh verifier and takes an exclusive lock. Provision the circuit,
setup, ordered public issuer keys, grant digest, 32-byte scope and reserve
independently. The three SHA-384 arguments authenticate the exact files.
Use lowercase hexadecimal digests and canonical positive decimal amounts.
The test session's exported pins alone establish no real issuer authority.

```sh
cargo build --release --locked --example settlement
reconcile_local_grant() {
  "$CARGO_TARGET_DIR/release/examples/settlement" \
    "$PIN" "$SETUP" "$SETUP_SHA384" "$ISSUERS" "$ISSUERS_SHA384" \
    "$SCOPE" "$RESERVE" "$GRANT" "$GRANT_SHA384" "$BOOK" "$@"
}
reconcile_local_grant init
reconcile_local_grant record "$CHECKPOINT" "$NOTE"
reconcile_local_grant check "$UPDATED_CHECKPOINT"
reconcile_local_grant receipt "$NOTE"
reconcile_local_grant cover "$UPDATED_CHECKPOINT" "$REQUEST" "$PAYMENT" "$CREDIT"
```

Create a fresh private directory once under a trusted parent. Retain the
returned checkpoint outside the book after each successful change. Recording
requires the exact previous checkpoint and returns only after the snapshot
and directory have been synced. An uncertain write or failed snapshot recheck requires reopening.
`receipt` examines the local snapshot after a lost response. Reconcile its
observed checkpoint with the independent authority before trusting it. A
restored snapshot and a restored checkpoint together cannot detect rollback.
`cover` verifies a complete transfer and requires every credit-history head
to appear in the reconciled book. It checks the checkpoint before the
operation and rechecks the snapshot before reporting the parties, amount
and fee. It cannot create a credit or change the book's balance.

The journal records acceptance only. It never instructs an external payout.

## Outstanding work

TODO: replace the fixed four-slot, eight-event public history with a reviewed
bounded-memory design satisfying KAGEMUSHA privacy and longevity requirements.
Current heads are linkable. A copied software wallet can create two valid
branches before their histories meet. Detection at settlement cannot guarantee
an offline recipient will be paid.

TODO: implement a separately reviewed hardware-backed authorization and
anti-rollback boundary with durable one-time key reservations, crash-safe
wallet state, issuer uniqueness records for the unsigned allocation and each
event tree across grants and resets, authoritative ledger
reconciliation, authenticated funding, revocation and recovery. An interrupted
wallet session loses its in-memory state.
The experiment has no production account, chain finality, protected display,
confidential transport or activation authority. Keep all tests local.
