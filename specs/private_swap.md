# Private priced settlement (swap relation) — design record

`crates/iroha_private_swap_math` implements `LadderV1`. The standalone APX1 prover and
verifier live in `iroha_core_privacy::privacy_engines::private_swap`. Priced settlement ships as
governed successor types with new wire identifiers, the `iroha.private_swap.v1` addition
(`specs/live_runtime_upgrades.md`, `crates/iroha_core/src/runtime/catalog/additions.rs`).
Running roots need a governed change set. A new global root may select the closed
baseline-plus-swap foundation in its original signed genesis. Ordinary genesis omits
this selection. The ordinary `AtomicPrivateSettlementV1` protocol is unchanged.

## 1. Purpose

Payment versus payment between two currencies at a price, where neither currency leaves its
issuer's private data space. The payer pays `x` of currency X inside data space A; the payee
receives `y` of currency Y inside data space B; a liquidity provider (LP) holds notes in both and
quotes from a discretized liquidity book. Observers and both committees learn that a swap against
a named pool happened and which bins it crossed. The public statement omits `x`, `y` and the reserves.

The two currencies keep their own governed note pools. Global World state records the
opaque note transitions and the book head in one overlay. This protocol does not commit
changes to two independently signed data space roots. The book's scales are quote
parameters selected by its owner. The public asset bindings alone do not authenticate
them against a restricted currency definition.

Both legs use the private-note relation. One additional proof, the **swap relation**, ties the
two hidden amounts to the pool's committed state. Priced registration carries no public payout
plan and pins no account funding locks. Each committee therefore rejects `account_funding` on
either shared statement, and the public barrier rejects any delta with `account_batch_digest`.

## 2. Roles and flow

| Role | Does | Learns |
| --- | --- | --- |
| Payer (data space A) | Builds leg A: slot 0 pays `x` to the LP's X authority; commits the order | its own amounts, the order |
| LP | Builds leg B: slot 0 pays `y` to the payee; builds the swap proof | `x`, `y`, both slot-0 openings, its reserves |
| Payee (data space B) | Receives the slot-0 note of leg B | `y` |
| Committees A and B | Verify both proofs for their leg, retain the objects and check approvals before Prepare | Both statements, the price proof and local payment proof, encrypted capsule, policy and approvals |
| Local auditor | Opens one capsule, checks the payment and applies local policy | Local payment in clear and the public price terms |
| Sponsor | Registers the bundle | public statement only |

1. The payer fixes the order `(pool, direction, amount_in = x, min_out, payee authority, expiry)`
   and publishes only its commitment `order_cm` in the settlement intent.
2. The payer builds leg A and gives the LP the opening of leg A's slot-0 note and of the order.
3. The LP evaluates `LadderV1` on its current pool state, builds leg B paying `y`, and proves the
   swap relation.
4. Each committee certifies availability of its payment and the shared evidence (§5). The
   manifest commits to the two certificates. Each auditor opens its local capsule.
5. After checking local approvals and custody, both committees certify Prepare over the same
   swap statement digest. Registration locks the swap book head and reserves each
   leg's nullifiers, outputs, recipients and space in the note tree.
6. Completion applies both legs and the pool transition in one overlay, or nothing (§8).

## 3. Pool

A pool is single-LP in this version: the reserves are the LP's own quoted inventory. The relation
proves pricing against the committed book. It does not prove solvency or depth for later takers;
delivery of each finalized trade is guaranteed by leg B, not by the book.

**Configuration** (public, immutable per configuration revision; `config_digest` binds all of it):

- `pool_id`; base and quote asset bindings (route, note pool id and governed asset commitment of
  each side); `base_scale`, `quote_scale` in `0..=28`;
- `fee_pips` in `0..1_000_000`; `bin_step` in `1..=100_000`; `first_bin_id`;
- `depth` d with `bin_count = 2^d <= 64`; `max_visits` K in `1..=4` for the first profile;
- rule identifier `LadderV1`.

Bin of rank `r` has id `first_bin_id + r`, `|id| <= 200_000`. Its price in quote per base, as an
integer at 28 decimals, is computed with the same geometric rule as the transparent pool.
Let `D = 10^28`, `n = |id|`, `acc = (10^6 + step) * 10^22` and `power = D`. While `n > 0`,
multiply `power = floor(power * acc / D)` when `n` is odd, then halve `n` rounding down.
When the halved `n > 0`, square `acc = floor(acc * acc / D)`. Reject the bin if either
multiplication produces a result above `20000 * D`. Use `P = power` for nonnegative ids
and `P = floor(D² / power)` for negative ids. Both endpoints of a configured array must be valid.
Every subsequent division uses this public integer price.

**State** (the pool head): `(epoch, active_rank, root)`.

- Leaf of rank r: `SHA-256("iroha:private-swap:bin-leaf:v1" ‖ reserve_base ‖ reserve_quote ‖ blind)`
  with both reserves as `u128` big-endian atoms and a fresh secret 32-byte `blind` (94 bytes, two
  compression blocks). A rewritten leaf takes a new blind.
- Node: `SHA-256("iroha:private-swap:bin-node:v1" ‖ level ‖ left ‖ right)` (95 bytes, two blocks).
- `root` is the top node. `active_rank` and `epoch` are public ledger fields.

The LP may replace `(active_rank, root)` by a signed pool update with `epoch + 1` (deposits,
withdrawals, re-centring). It needs no proof because the book is the LP's own; it takes the same
head lock as a swap, so it cannot race a registered bundle.

## 4. Rule `LadderV1`

Both books move a base seller to lower prices and a quote seller to higher prices.
LadderV1 compounds all input fees into the single LP’s inventory.

Let `D = 10^28`, `M = 10^6`, `h = M - fee_pips`, `t_in = 10^(28 - s_in)`, `t_out = 10^(28 - s_out)`
for the input and output asset scales. Amounts and reserves are atoms (`u128`).

- Start at `active_rank`, always. Base input consumes the quote reserve and steps to `rank - 1`;
  quote input consumes the base reserve and steps to `rank + 1`. Every rank exists, so there is no
  search for an eligible bin; a bin with nothing to give is a visit that changes nothing.
- Visit with remaining input `r` and reserves `R_in`, `R_out`:
  - `N(g) = floor(g * t_in * h / M)`;
  - `F(g) = floor(N(g) * P / (D * t_out))` for base input, `floor(N(g) * D / (P * t_out))` for
    quote input;
  - if `R_out > 0` and `F(r) > R_out`: `V = ceil(R_out * t_out * D / P)` for base input
    (`ceil(R_out * t_out * P / D)` for quote input), `W = ceil(V * M / h)`,
    `U = min(r, ceil(W / t_in))`; otherwise `U = r`;
  - `Y = min(F(U), R_out)`;
  - if `U > 0` and `Y > 0`: `R_in += U`, `R_out -= Y`, `r -= U`, output `+= Y`; otherwise nothing
    changes. When `F(r) = R_out` exactly the inverse path is skipped, preserving the LadderV1 visit schedule. The transparent pool also uses the inverse on equality to find the least payable gross input.
- Success: `r = 0` within K visits and inside the array, output `= y > 0`, `y >= min_out`,
  `x > 0`. The new active rank is the rank of the last visit.

Because `active_rank`, the direction and the configuration are public, the price of every visited
bin and every divisor above is a public constant. The relation therefore multiplies and divides
private values only by public constants: there is no product of two private values.

### Public constants and witness widths

For both signs, `price_numerator = P` and `price_scale = 28`. Price construction is public.
The negative-id visit retains one `BinPrice` step. Its dividend is the publicly recomputed
`floor(10^57 / power)` and its divisor is 10. This witnesses the final rounding to 28 places.
Public constant generation checks the geometric power and the full reciprocal calculation.
The final-digit witness alone does not prove either calculation.

Writing `A` for available output atoms, the `OutputFromNet` pair is
`(N * P, D * t_out)` for base input and `(N * 10^s_out, P)` for quote input.
The inverse `NetForAvailable` pair is `(A * D * t_out, P)` for base input and
`(A * P, 10^s_out)` for quote input. These cancel public powers of ten before emitting
the witness. The numerator and divisor encodings therefore change along with the bin
constants. Division kinds, rounding modes, step order, multiplicity, and published bit
bounds remain the same. A verifier must derive these public operands from the configuration.

## 5. Swap statement and relation

**Public statement** (its digest is the proof's public input and is certified by both committees):
protocol and profile identifiers, chain id, `pool_id`, `config_digest`, direction, the old head
`(epoch, active_rank, root)`, the new `(active_rank', root')`, the slot-0 `(commitment, memo)`
pair of the paying leg and of the delivering leg, `order_cm`, the settlement intent digest, and
the expiry height. The number of visits `v = |active_rank' - active_rank| + 1 <= K` is public.

The standalone APX1 profile represents the chain by its 32-byte genesis network identity.
The public config supplied to verification must validate and reproduce `config_digest`.
To compute it, hash the raw concatenation of ASCII `iroha:private-swap:config:v1`, the 32-byte
pool id, the base binding, the quote binding, the two u8 scales, u32 fee, u32 step, i32 first bin
id, u32 depth, u32 visit bound and ASCII `LadderV1`. Each binding consists of the u64 data
space id, u32 lane id, 32-byte lane incarnation, 32-byte note pool id and 32-byte asset binding.
All multi-byte integers in these frames are big-endian. The order hashes ASCII
`iroha:private-swap:order:v1` followed by the seven fields in constraint 2, with a 32-byte pool
id, one direction byte (1 for base input, 0 for quote input), two u128 amounts, a 32-byte
authority, a u64 expiry height and a 32-byte blind. Interior node levels use one byte, zero at the
parent of a leaf. Digests retain all 256 SHA-256 bits.

**Witness** (LP): both slot-0 note openings `(value, authority, rho, blinding)`; the order
opening; for each of the `v` visits the old and new leaf openings and the authentication path;
the quotients and remainders of every division.

**Constraints:**

1. The paying leg's slot-0 commitment opens to value `x` with the public memo; the delivering
   leg's opens to `y` with its public memo. The frame is the note commitment's
   (`ivm-private-note:commitment:v1`, 276 bytes).
2. `order_cm` opens to `(pool_id, direction, amount_in, min_out, payee authority, expiry, blind)`
   with `amount_in = x`, `y >= min_out`, the delivering note's authority equal to the payee
   authority, and the eight big-endian expiry bytes of the opening equal to the public
   `expiry_height`. These are the bytes the order commitment hashes.
3. For visit `k < v` at rank `active_rank -/+ k`: the old leaf is in the current root; the visit
   arithmetic of §4 holds, each division as `a = q*c + rem`, `0 <= rem < c`, with every digit
   range-checked and tied to the note and leaf bytes; the new leaf, with the same path, gives the
   next root. The first root is `root`, the last is `root'`.
4. The remaining input is positive after every visit but the last and zero after the last; the
   outputs sum to `y`; `x > 0`, `y > 0`.

Binding argument: the swap proof and a leg proof open the same certified commitment, so different
values would be two openings of one SHA-256 commitment. This needs knowledge soundness of the
proofs (or the honest party's known opening), not bare existence.

**What the proof does not establish:** that the LP funds leg B from a particular vault, the LP's
solvency, or anything about the legs' other outputs. The payer's total debit (change and
reimbursement) is governed by leg A, which the payer builds.

**Expiry.** The order's expiry is public: the statement carries `expiry_height` and the proof
constrains the committed expiry bytes to equal it, in the native relation and in the AIR. An order
committed with expiry `e` proves only under public expiry `e`, and a proof verifies under no other
value. The ledger derives `expiry_height` from the bundle (it equals the intent's expiry) and
refuses settlement after it; the relation itself compares no heights.

**Public-input digest.** APX1's public input is the 48-byte digest
`S = privacy_outer_digest_frame_v1(context, "private-swap-stark-public-input-v1",
"statement-binding", 0, 0, 0, [descriptor, transcript])`, a SHA3-384 frame. The transcript is the
fixed-width concatenation `u8 protocol ‖ profile[4] ‖ network_id[32] ‖ pool_id[32] ‖
config_digest[32] ‖ u8 direction ‖ u64 old_epoch ‖ u32 active_rank ‖ old_root[32] ‖
u32 new_active_rank ‖ new_root[32] ‖ paying (commitment[32] ‖ memo[32]) ‖ delivering
(commitment[32] ‖ memo[32]) ‖ order_cm[32] ‖ intent_digest[32] ‖ u64 expiry_height`, integers
big-endian (382 bytes). The direction byte is 1 for base input and 0 for quote input; the
intent digest is the stored 32 bytes of the leg proof-binding digest `I`. The descriptor names
the profile (§9); a changed descriptor changes every `S`.

**Ledger-facing API** (`iroha_core_privacy::privacy_engines::private_swap`, primitive inputs only):

- `resolve_private_swap_statement_v1(&PrivateSwapLedgerStatementInputV1,
  &PrivateSwapPoolConfigInputV1) -> ResolvedPrivateSwapStatementV1`: the inputs mirror
  `LedgerSwapStatementV1` and `SwapPoolConfigV1` field for field (network id as its 32 bytes,
  direction as the byte above, every digest as raw bytes). Resolution checks protocol 1 and
  profile `APX1`, equal pool ids, depth 6, `max_visits <= 4`, the ladder configuration with both
  endpoint prices, the recomputed configuration digest, both ranks, and
  `visits = |active_rank' - active_rank| + 1 <= max_visits` in the direction's sense.
- `private_swap_statement_digest_v1(&Resolved) -> [u8; 48]`: `S`, computed by the same function
  the prover's and verifier's transcripts absorb.
- `private_swap_proof_wire_bound_v1(&Resolved) -> usize`: the exact accepted proof length. Every
  APX1 proof is zero-padded to the profile's fixed maximum and the decoder refuses any other
  length, so the bound is one constant for all statements (2,529,520 bytes).
- `verify_private_swap_stark_v1(&Resolved, &[u8])` and
  `prove_private_swap_stark_v1_with_rng(&Resolved, &witness, rng)`; the prover verifies its own
  proof before releasing it.

APX1 and APZ1 use the same fixed-column and Merkle size calculations. Verification
interpolates the compiled public columns at the authenticated query positions and
the transcript's extension-field point. Adding a constant to every sample adds
that same constant to the interpolant because the Lagrange weights sum to one.
Matching columns still require exact comparison. Constraint weights follow the
transcript order, with shared copy constraints before the profile equations.
Both buffers are wiped after use.

For a perfect binary tree with `n > 1` leaves (a power of two) and at most `q`
distinct openings (`1 <= q <= n`), let `k = min(q, n/2)` and let `w` be the smallest
power of two at least `k`. The exact maximum number of frontier hashes is
`w - k + k log2(n/w)`. A one-leaf tree needs no sibling. This bound sets the
fixed wire budget. Decoding still checks the minimal frontier for the actual
opening set and the canonical padding.

The node links these functions behind `PrivateSwapProofSystemV1` as
`Apx1PrivateSwapProofSystemV1` (`crates/iroha_core/src/private_swap/protocol.rs`), which converts
the ledger statement and the pool configuration field for field (`apx1_statement_input_v1`,
`apx1_config_input_v1`). A priced registration recomputes `S` of its statement under the pool's
authenticated configuration and refuses a barrier whose certified digest differs; the ledger never
sees the proof. `verify_private_swap_proof_v1` is the committee check (exact wire length, at most
8 MiB, then verification). Every member independently verifies APX1
on the shared statement and APZ1 on its own leg before signing availability. The
public `verify_priced_prepare_leg_v1` always runs both checks after the registration
gates, both leg statements, the slot-zero pair of each economic role (output
commitment 0 and the bytes of `audit_plaintext_commitment`) and `P` match.

The native phase signer may reuse its own successful pair at Prepare. Its store
remembers a domain-separated digest only after the second committed view agrees,
both objects persist and the member signs availability. The fixed-width inputs
are a hash of the validator identity, network, committed height, hashes of the
full priced intent and authenticated pool configuration, and the two addresses
recomputed from the actual local and shared objects. These cover both proof
wires, statements and the local delta. The entries share the ordinary store's
bounded FIFO for verification verdicts. No entry survives restart. An eviction,
different input, unavailable memory or missing verdict requires fresh verification
of both proofs. A verifier resource stop or local fault retains its class and
produces no stage or vote. A certificate or retained file cannot create an entry.

Prepare always checks the exact APX1 wire bound, statement digests, live policy,
membership, heads, locks, local audit approvals and durable custody. The signer
stages the verified result and rereads it before signing. Commit and ledger
execution do not consult the verification memory.
The native `Apz1PricedLegProofSystemV1` receives the canonical genesis hash from the ledger.
It invokes `verify_priced_private_settlement_intent_v1` on the typed priced intent. Both the
internal action and the APZ1 transcript bind the priced intent digest. The ordinary verifier
continues to derive its own identifier and digest from the ordinary intent.
On a committed view at height `h`, Prepare checks both routes at anchor `h`, the anchor
that registration in block `h + 1` will consume. Registration repeats its own checks.

To produce the proofs, fix the payee authority and order commitment before deriving the
priced bundle identifier. For each leg, derive the input nullifiers, authorize the payer
and output view keys, then commit to the audit plaintext. This commitment omits the derived
output memos and commitments. It supplies memo zero, so both APZ1 outputs are available
before the LP produces the APX1 proof. The committee compares each slot to its signed role.

### Constructing a private fill

The provider restores `PrivateSwapBookV1` from 64 private openings in ascending rank order
and checks the root against authenticated State. The planner rejects a repeated or zero
blinding, a stale predecessor, overflow, insufficient liquidity and a failed minimum.
It derives each sibling path against the intermediate root after the preceding visit.
Only changed leaves receive fresh blinding. `plan` leaves the current book untouched.

`private_swap::coordinator::priced_swap_statement_v1` takes the two APZ1 statements in
route order and assigns the slot-zero commitments and audit digests by economic role.
`bind_payments` checks the two private openings against this statement and returns a
witness and a pending inventory. APX1 and both APZ1 proofs can run concurrently once
the commitments are fixed. No proof recursively verifies the other two. The provider
must preserve both inventories privately until authenticated finality determines
which head is current. Neither an availability certificate nor Prepare commits a fill.

### Availability, local audit and custody

Before the final manifest exists, `priced_availability_share` takes the priced intent,
the committee catalog, the shared evidence and one payment with its capsule and policy.
It checks that the sponsor can meet its threshold within the carrier signature limit.
It checks both routes, slot-zero roles, the local pool and unspent inputs, the book head
and the governed proof, capsule, padding and auditor limits. It reserves storage before
checking APX1 and the local APZ1. It reads committed State again at the same height,
rechecks admission and persists both objects before signing.

The signed `PricedAvailabilityBodyV1` contains the network, bundle, leg, route, authority
digest and context height, the payment material digest and length, and the shared evidence
digest and length. Payment material consists of the statement, proof, delta and encrypted
capsule. Each length counts canonical material bytes without its storage wrapper.
One inclusive deadline covers both objects. It equals the expiry height plus the governed
`sidecar_retention_blocks`, with overflow rejected. Neither address depends on a certificate.

The signature preimage is the ASCII domain
`iroha:nexus:priced-private-settlement:availability-signature:v1` followed by a zero byte,
the canonical body length as a little-endian u64 and the canonical Norito body. Exactly
three distinct members of the four-validator roster sign that body. Verification checks
the roster, bitmap and quorum signature in the committee's suite: a same-message
BLS-normal aggregate checked against the roster's proofs of possession, or three
deterministic ML-DSA-65 signatures in ascending committee order
([committee signature suites](private_settlement.md#committee-signature-suites)).
Prepare and Commit certificates use the same suites. The manifest leg commits to the
certificate using the same framing with domain
`iroha:nexus:priced-private-settlement:availability-certificate:v1` and the certificate
as the encoded value.

The local auditor calls `approve_priced_leg_v1` with the committed governance projection
and committee. It authenticates the routed capsule, opens it, validates the payment
openings against the priced intent, reconstructs the governed asset binding and applies
the local evaluator. Approval binds the auditor, policy, committee, statement, proof,
delta, roots, capsule, context and expiry. Prepare requires a strictly ordered list of
authorized approvals meeting the governed threshold. The sponsor sends the final
manifest, both routes' authority catalog, leg ordinal, approvals and availability
certificate. The member reads the payment, capsule and policy from the inventory-pinned
local record and resolves the shared evidence at the address in that record. It
recomputes both addresses, lengths and the deadline, checks the certificate and
approvals, and performs the proof checks and durable staging described above. Missing
or changed custody prevents a vote even when the member remembers verifying the proofs.

The restricted store holds one `.apl1` per local payment, one `.apw1` per shared address
and one `.apq1` per staged result. Admission charges the sponsor for both full records on
each leg. Global capacity counts each stored file once and reserves a slot and 64 KiB
for each outstanding stage. A failed verification releases the pending reservation.
An exact retry checks the original files without another charge. Recovery checks each
stage against its local and shared records, including the original custody commitment.
When the Commit signer verifies the matching registered barrier it records the certified
Prepare body digest and releases the sponsor charge. Physical storage stays charged.
Pruning at an authoritative height strictly beyond the signed deadline removes the stage
before the payment and releases any remaining sponsor charge. The store reclaims a shared object
only after the last reference and any pending admissions are gone.

Each payment and each staged result occupies a separate slot in the
[sidecar inventory](private_settlement.md). Before signing availability,
the writer pins the canonical payment file by its digest. A Prepare or
registration write first records the old and new stage digests, then
atomically publishes the stage and acknowledges its exact bytes.
On restart, only those two outcomes can resolve a pending write. A missing
payment, missing acknowledged stage, changed registration marker or untracked
payment stops the store from opening. The shared object is checked by its
content address in every retained payment.

After the inclusive deadline the writer journals each removal separately,
starting with the stage. Restart validates the inventory and resolves an
interrupted removal from the presence or absence of the pinned file. The
next prune removes expired records and collects unreferenced shared objects.

The in-memory test uses the same four validator keys on both routes. To exercise the
signer and the ledger together, run

```sh
RAYON_NUM_THREADS=4 cargo test --profile local-release --locked -p iroha_core --lib state::private_swap_execution::tests::priced_relayer_atomic_end_to_end -- --exact
```

### Authenticated validator operations

`Client::private_swap_request_v1` signs one canonical Norito POST under
`/v1/nexus/private-swaps/`. The shared route table bounds availability uploads at
24 MiB, Prepare frames at 4.5 MiB and selectors at 256 bytes. Torii resolves
the selected runtime and the committed
height locally. The sponsor requests `availability-shares`, `prepare-votes` and
`commit-votes` from the corresponding participant validators. The signed `pool`
read returns a public book head and configuration. The `bundle` read is restricted
to the sponsor. These reads report local committed observations. Independently
verify the certified block history, transaction inclusion and receipt certificates.

`Client::private_swap_committee_v1` validates four distinct endpoints before
dispatch, encodes the request once and signs each POST with its own nonce.
Supply only the authenticated roster for the local leg. The call joins all
workers and returns replies in roster order. The caller verifies signer
identities and certificates. A failed call can leave votes at some members.

`Client::private_swap_committee_quorum_v1` sends the same four POSTs and
returns the first three responses its caller accepts over one body, in roster
order. A certificate carries exactly three signatures, so the fourth answer
cannot change it. One slow, stopped or faulty member therefore neither delays
nor fails a phase. The call fails once the members still to answer cannot
complete three responses over one body, for example when two members are
unavailable. The request to the remaining member is not cancelled, and its
upload or vote stands.

A faulty member can answer with its own genuine signature over another
settlement of the same committee. The caller's `accept` therefore checks the
member's roster identity, its signature and every body field that the caller
can derive from its own request, and returns the certified body:

- Prepare: the whole body, from the request's manifest and catalog
  (`priced_phase_body_v1`).
- Commit: the whole body, from the registered barrier
  (`PricedPrepareBarrierV1::expected_phase_body`).
- Availability: every field except `retention_until_height`
  (`PricedAvailabilityRequestV1::share_terms`). Each member adds the governed
  retention period in its committed state to the signed expiry, and the request
  does not carry that period. The terms only require a height past the expiry.

`PrivateSwapTallyV1` groups accepted responses by that body, so a member that
signs a retention height of its own forms a group of one and does not spoil the
other three members' quorum.

The quorum call takes a `PrivateSwapQuorumPatienceV1`. Within its window it
asks one member again after HTTP 429, and after HTTP 503 when the caller sets
`await_committed_state`. A member answers 429 before it runs the operation,
and it answers 503 to a Commit request whose registration its own committed
state does not hold yet. A sponsor learns of its registration from one peer,
so this happens whenever that peer is a block ahead of a committee member.
Neither answer comes from an executed operation. Only the refusing member is
asked again, with a new nonce and signature, after pauses that double from 10
to 160 ms. `PrivateSwapQuorumPatienceV1::ONCE` asks every member exactly once.
The result reports how many requests were repeated.

No API replays an executed POST, and `private_swap_committee_v1` and
`private_swap_request_v1` replay none at all. An HTTP refusal carries a redacted
`PrivateSwapHttpError`. HTTP 429 indicates pressure and cannot count as a
protocol refusal. Priced callers recognize a rejected vote only from a bounded
HTTP 400 error envelope carrying `private_settlement_phase_rejected`. The
declared content type selects canonical Norito or JSON. Missing or ambiguous
media types, conflicting rejection headers or a bare status are insufficient.

The coordinator reconstructs the manifest from the signed availability addresses,
expected delta digests and shared proof. Each committee receives only its own
restricted leg. Each local auditor checks its exact payload before approval. A
bounded reconciliation pass observes registered Prepare bodies even when another
member supplies Commit. It releases sponsor quota and preserves physical retention.

Deletion of a retained price file fails closed. With the target store offline,
`PrivateSettlementFileSidecarStoreV1::repair_priced_custody_from_v1` requires the
original durable inventory and a trusted same-leg donor. It obtains the exclusive
target writer lease, verifies every missing object's exact pinned bytes and never
replaces an existing file. The donor must have an identical staged record to restore
a missing stage. No operator action creates a vote or reconstructs lost inventory.

### Local checks with real proofs

The `priced_three_starks` test checks the three proofs separately and rejects
two cross-leg proof substitutions, a changed payment slot, a changed successor
root and a corrupt APX1 proof. Only a verifier rejection counts for each control.
The network tests use a fresh signed global genesis, four global validators
and two disjoint four-member participant committees. Both committees verify
their own payment and the same price statement. In the staged tests a phase
waits for every member and retains exactly three signatures per certificate. In
the direct tests a phase continues at the first three members.

```sh
cargo build --release --locked -p irohad --bin iroha3d --features test-network-private-settlement-route-control
TEST_NETWORK_BIN_IROHAD_PRIVATE_SETTLEMENT_ROUTES="$PWD/target/release/iroha3d" \
  IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SKIP_BUILD=1 IROHA_TEST_BUILD_PROFILE=release \
  IROHA_TEST_NETWORK_START_ATTEMPTS=1 RAYON_NUM_THREADS=12 RUST_MIN_STACK=67108864 \
  cargo test --release --locked -p integration_tests --test nexus_and_streaming \
    --features atomic-private-settlement-smoke,iroha_core_privacy/simd -- \
    atomic_private_settlement_localnet::priced:: --include-ignored --test-threads=1 --nocapture
```

`BCK26_DLMM_NETWORK_V1` reports cumulative microseconds from sealing the payments.
Funding, planning and pool creation precede the clock. At registration and the first
Commit, all 12 peers must retain the original payment ledger, 16 replicated resource
locks and the old book head. The second Commit must retire those locks, append two
roots, four nullifiers and six encrypted outputs, and install the proved successor.
The clock ends after checking all peers' signed histories, the receipt, the four
transactions (including pool creation) and the three in-scope carrier fees.
`priced_dlmm_quote_in_restart` includes a participant restart before Commit.
It also restarts a global validator after the clock and checks the restored ledger,
receipt and signed finality anchor before reporting a result.

For the concurrent test alone, replace the filter and `--include-ignored` above
with `atomic_private_settlement_localnet::priced::batch::priced_dlmm_concurrent_eight --ignored`.
This test uses one global Rayon worker per validator. Eight traders share a sponsor
and both committees. Four orders pay base and four pay quote. Each visits four
bins on a different book with two independent note pools. The test requires
overlapping proving intervals and 24 distinct proof wires. Each APX1 statement
binds the two APZ1 payment outputs. It does not recursively verify APZ1 proofs.

`BCK26_DLMM_BATCH_V1` measures the entire batch from before the first seal
until all 12 signed histories and the final receipts have been checked. The SDK
submits eight independently signed transactions together per phase. Every
transaction must be acknowledged and applied at its certified height. The first
Commit leaves all 128 replicated note-resource locks in place. For each
of 16 legs the count covers two nullifiers, three outputs and three
recipients. The eight book heads are checked separately. A payment proof
binds a retained anchor. The second Commit appends to the current note pools,
advances the books, releases the locks and adds 16 roots, 32 nullifiers and
48 encrypted outputs.
The checks cover 24 timed fees and 32 signed transactions including the eight
book registrations from setup. Each `BCK26_DLMM_MEMBER_V1` time uses the same
start. Orders finalized at one height share the check of that height. No
shared-book contention or atomicity across orders is implied.

`priced_dlmm_pipelined_eight` dispatches the same eight orders but permits two
concurrent proof sets. A worker releases its slot before custody requests.

The staged tests move all eight orders through each phase together and check
all twelve peers between phases, so their chain is idle while committees work.
`priced_dlmm_direct_eight`, `priced_dlmm_direct_pipelined` and
`priced_dlmm_direct_stream` (eight, two and one proof set at a time) give each
order its own timeline on the same network, funding and limits. An order
registers as soon as its own Prepare certificates exist and takes a quorum of
each committee. It asks for Commit as soon as it has submitted the
registration, since each member votes on its own committed view. It submits
both Commit records in one transport batch, so they normally share a block. Blocks of other orders land during its committee
phases. `BCK26_XDS_SWAP_V1` reports each order's cumulative microseconds at its
own peer: proof, custody and audit, Prepare certificates, applied registration,
Commit certificates and the applied final record. Its `asked_again` counts the
requests repeated to a member that was overloaded or behind the registration. `BCK26_XDS_BATCH_V1` reports
when the last order settled, when all twelve peers held all eight receipts with
no lock, and when the signed histories were checked. The staged tests print
`BCK26_XDS_WAVE_V1` with the applied clock of each phase beside the checked one.
`BCK26_BLOCK_CADENCE_MS` selects the committed block cadence of the fresh
network and `BCK26_POLL_MS` the client's status poll. They default to the
protocol cadence of one second and the shared 250 ms poll.
`BCK26_TX_GOSSIP_MS` selects the node-local transaction gossip period of all
twelve processes, with the generated localnet's 100 ms resend and reshuffle
horizon. Without it the processes keep the node default of one second. The
period paces the ticks that send resends. A peer forwards a newly admitted
transaction after at most 5 ms ([P2P](p2p.md)), so a carrier submitted to a
peer that is not proposing waits for a tick only when it has to be sent again.
The rows print the period in effect as `gossip_ms`.
`BCK26_OFFER=every` makes the sponsor of a direct run offer each signed carrier
once to every global validator, where the default `one` offers it to the first
validator only. Every validator must acknowledge the same transaction
identities, and the batch row prints the choice as `offer`.
Queueing counts in both measurements. The driver checks that all eight orders
were dispatched before the first set finished and that the requested peak of
eight or two overlapping proof intervals actually occurred.
`BCK26_DLMM_WORK_V1` gives slot entry and completion of both audit approvals
on the batch clock. The work and contention records include the Iroha
hashes of the three proof wires per order. A public replay can check for
repeated wires without access to the private openings. It cannot verify a
proof from its hash. On macOS, `BCK26_DLMM_DRIVER_V1` gives cumulative driver CPU
time and peak resident bytes at dispatch, Prepare and completion. Peak memory
includes setup. Both resources exclude the validator processes.

For the paired comparison, keep the release binaries and worker settings fixed.
Start a fresh signed network per batch and run the slot counts in the order
`8, 2, 2, 8, 2, 8, 8, 2`. Each schedule runs first in two pairs. Measure the
30-second target against `verified_us < 30_000_000` for the whole batch.
Keep failures in the denominator and report times only for completed batches.
Record diagnostic status polls separately from settlement requests.

`priced::contention::priced_dlmm_shared_predecessor` instead sends two funded
orders sharing a book predecessor and spending the same notes at the same anchors.
In each committee, three members receive A first and the fourth receives B
first. The test checks individual signatures, conflicting and stale Prepare
refusals, Commit eligibility and the single winner's receipt and ledger effects.
The test requires HTTP 400 and the public code
`private_settlement_phase_rejected`. This uniform refusal cannot
identify which shared resource caused rejection. The test measures ordered
conflict handling.

The live finality check allows up to five seconds per peer for an incomplete
stdout prefix to acquire the application line. This time stays inside the
measurement. The same process, run, file identity and every byte already read
must match. Conflicting or duplicate applications fail immediately. The offline
verifier still rejects an incomplete prefix.

TODO: qualify retention, recovery and pressure on a multi-host deployment before
claiming operational readiness.

## 6. Binding to the settlement

- The settlement intent (the part of the manifest fixed before proving, which every leg proof
  binds) gains a swap term: pool id, configuration digest, direction, the paying and delivering
  leg ordinals, `order_cm`, and the pool's predecessor head. A leg proof made for a priced
  settlement therefore cannot be reused in a bundle with the pricing requirement removed, and the
  payer's leg is the payer's authorization of the order.
- Post-proof artifacts (swap statement digest, swap proof digest) enter the certified manifest and
  the receipt, not the bundle id.
- Each committee verifies its own leg and the swap proof, and derives the slot-0 pairs in the swap
  statement from the two leg statements. Both Prepare certificates bind the same swap statement.
- Registration checks that the predecessor is the pool's current head and locks
  `(pool_id, epoch, root)`. At most one successor per swap head. It locks no note-pool head: each
  leg's anchor must be a retained root of its note pool inside the anchor window, and the note
  pool must have capacity for the leg, as for an ordinary leg
  ([anchored spends](private_settlement.md#anchored-spends-and-deferred-append)). The sixteen
  resource rows are each leg's two nullifiers, three outputs and three recipients.
- Completion publishes both legs' deltas, appending each leg's outputs to its note pool's current
  head, the swap pool head `(epoch + 1, active_rank', root')` and one receipt in one overlay.
  After expiry any account may release the exact locks of an incomplete registration (§8).

## 7. Leakage

| Observer | Learns beyond the existing settlement |
| --- | --- |
| Public | pool, configuration, direction, that the two slot-0 outputs are the two sides of one swap, old and new active rank (so the price interval and the number of bins crossed), that the head changed |
| Committees A, B | the same, plus the swap proof and the other leg's full statement, including its encrypted outputs, audit commitments, policy digest and audit key epoch |
| Auditor of one leg | its leg in clear as today; with the public price interval it can bound the other amount |
| LP | `x`, `y`, the order |

The payer and payee know their own transfers. Each local auditor can read its leg. The LP
knows both openings and the book. Observers can combine the public path with prior information
about liquidity. Each nonterminal bin was exhausted or empty. Hiding the remaining private
values is conditional on the proof system's zero-knowledge argument (§9).

## 8. Completion without a sponsor option

For `PrivateSettlementPhaseSignerV1::priced_commit_vote`, the caller names a bundle and
leg. The signer reads the complete barrier from the committed registration, verifies both
Prepare certificates, checks membership in the pinned committee and checks the exact
resource and book locks. It rereads the staged result, local payment and shared evidence
from disk and checks the original retention commitment.
The staged body, note keys and shared address must agree with the certified leg. A wrong
view height, missing local custody, recorded leg, terminal bundle or expired window
prevents signing. Missing priced records require exact offline repair from a trusted donor.

After registration no single party may hold a free option on a locked quote:

- A Commit certificate for a registered bundle may be recorded on the global ledger by any
  account, which pays its own carrier fee and can change nothing else.
- When the last required Commit certificate is recorded at or before the expiry height, the same
  transaction applies the settlement. There is no separate discretionary finalization.
- No abort is accepted against a registered bundle before expiry. After expiry any account may
  trigger the release of the exact locks.

## 9. Proof profile

- Substrate: `ProofManagedNoteStarkAdapterV1` (2^14 rows, blowup 8, 136 queries), a new adapter
  with its own magic (`APX1`), transcript domains and relation descriptor. Quotient masking is
  selected by the profile, not by the `APZ1` magic test in `aggregate_stark.rs`.
- The standalone verifier derives the copy schedule and coefficients from the public configuration
  and ranks. The whole price construction of §4 (geometric power, reciprocal, final-digit
  `BinPrice` witness and the reduced operand pairs) is computed natively by the verifier and
  occupies no trace rows; the trace holds only divisions whose dividend depends on a private
  amount, each with the oracle's own reduced multiplier and divisor. Sibling order is public at each level. Both forward evaluations and all inverse
  divisions have fixed rows per visited rank, including visits that never enter the inverse path.
  A nontrading visit preserves both reserves and the blind. A trading visit requires a different
  blind. Uniform fresh blinding is a property of the prover's sampling.
- APX1 uses the shared SHA-256 frame gadget (68 rows per block) and its range-checked byte copy
  cells. Its integer equations implement public-constant multiplication with carries, Euclidean
  division, comparison, and minimum of two private amounts. Public rank bits fix the ordering of
  node inputs at each level.
- Relation descriptor: `iroha:private-swap:APX1:v1:LadderV1:depth6:K4:public-visit-schedule`,
  then the note and order frames (`order-expiry=public-u64be`), the pool and node frames, the
  price rule (`geometric-floor28-public-P-over-10^28:reciprocal-for-negative-id`), the integer
  gadgets, the trace widths and quotient layout, and the public input
  (`sha3-384-fixed-width-statement-v1:expiry-height-u64be-after-intent`). The descriptor is the
  first input of `S` (§5).
- Built trace rows, for the test fixture (scales 2 and 2, fee 1,234 pips, step 319, active rank
  32 = id 0, so base input walks ids 0 to −3 and quote input ids 0 to 3; the second visit of a
  three- or four-visit swap is an empty bin): base input **4,015 / 6,977 / 9,939 / 12,901** rows
  and quote input **3,861 / 6,663 / 9,465 / 12,273** rows for one to four visits, of 16,384. The
  four-visit base-input trace has 680 rows for the notes, 204 for the order, 1,088 for the old
  and new leaves, 6,528 for the two Merkle paths per visit, 3,990 for pricing and reserve updates,
  and 411 for the remaining bindings (the public expiry among them), comparisons and conservation
  equations. The independent row-budget test bounds every admitted four-visit configuration by
  13,123 rows. The APX1 trace has 557 base, 119 auxiliary and 177 fixed columns, with 1,528
  constraints of maximum degree four.
- Proof wire: **2,529,520 bytes** for every statement. The encoder zero-pads to the profile's
  fixed maximum and the decoder refuses any other length; across 24 measured proofs the padding
  was 147,456 to 178,272 bytes.
- Measured cost (release `cargo test --release` library test binary, 4-thread rayon pool, three
  proofs per direction and visit count, 2026-12-10 01:40–01:43 UTC, 16-core host under a
  one-minute load average of 185 to 219): prove, including the prover's mandatory verification
  of its own proof, 4.60 to 10.90 s wall and 6.96 to 8.00 s process CPU (median 7.25 s); verify
  0.28 to 0.71 s wall and 0.26 to 0.32 s CPU. The trace domain stays fixed as the visit count
  varies. These timings characterize the measured binary and load only.
- A separate local-release run on the account bridge (four Rayon threads, same 24 cases,
  2026-12-11 23:39–23:49 UTC, one-minute load samples 562 to 934) measured median process
  CPU of 7.208 s including self-verification and 0.248 s for independent verification.
  Proving took 16.418 to 46.957 s wall time. This interval excludes the two APZ1 legs, audit,
  availability and certification.
- Repeating the same 24 trials with the linked payment prover in the library (2026-12-12
  00:26–00:29 UTC, load 415 to 474) gave the same row counts, sizes and trailing zero counts.
  Median process CPU was 7.659 s to prove and 0.295 s to verify. Median proving wall time
  was 7.326 s against 20.747 s for the bridge run. Both load and binary changed, so the
  comparison does not establish a speedup.
- Zero knowledge: the masking argument of `specs/private_settlement.md` covers ideal evaluation
  answers. The shared driver commits unsalted Merkle leaves. The leg profile has a proposed
  single-proof programmable-oracle argument. Its independent validation, extension to APX1
  and composition across the exchange remain open.

## 10. Not in this version

Third-party liquidity (shares, fee growth, enforced custody); a hidden active bin or direction;
minimum reserves, per-bin caps and impact caps; partial fills; more than one swap per bundle;
swaps of more than K bins (rejected; the order is split by the payer).
