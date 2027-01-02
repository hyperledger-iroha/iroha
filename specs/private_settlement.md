# Atomic Private Cross-Dataspace Settlement V1

## Status

`AtomicPrivateSettlementV1` is a first-release, governed, fail-closed protocol
path. It is separate from transparent Native AMX DvP/PvP. Admission requires the
available native `IrohaIvmPrivateNoteStarkV1` implementation, adequate fixed-slot
limits, V1 policy permission, and the independent pool-policy governance notice
period. No node enable flag, service activation height or service notice period
is required. Pool authorization and cryptographic verification remain mandatory.

Privacy proof admission selects the available native implementation and applies
its compiled default limits unless an optional committed resource policy supplies
validated limits. It does not require protocol registration, activation,
lifecycle history or an all-protocol qualification record. Unfinished native
implementations remain unavailable. Governance may schedule increases or
decreases within canonical hard bounds at an exact height strictly after the
admission block; relation-closing changes also respect the captured private-payment
drain described below. Changes take effect at the start of
that block after the scheduling transaction commits. Persisted histories are
validated against the current retention cap and their authenticated attained
count. New appends use the minimum of the current and pending caps; due pruning
uses the successor cap. Increasing a cap preserves the existing history and
grows it only through committed appends. Pool-policy notice remains an
independent constraint.

The implementation is not production-qualified until every release gate in
this document and `specs/private_settlement_threat_model.md` is satisfied.
Independent cryptographic review and DOI publication are external gates and
cannot be satisfied by repository tests alone.

## Guarantees and intentional disclosure

One bundle contains 2 through 255 ordered legs, with at most one leg for each
dataspace. Every route is `(dataspace_id, lane_id, lane_incarnation)` and legs
are canonically sorted by that tuple with ordinals `0..N-1`. Every dataspace
authority has exactly four validators and every availability, Prepare, and
Commit certificate contains exactly three distinct valid signatures from that
authority. Observers cannot pad a quorum.

The authority is not a caller-selected set of four keys. At the manifest's
`authority_context_height`, every validator resolves the exact canonical
ordered roster and proofs of possession pinned by the committed
`SumeragiLaneRecord`. The record must bind the exact dataspace and incarnation,
admit that global anchor (`active_from <= height < closing`, when closing),
and contain exactly the V1 `f = 1` four-validator committee. A BLS-normal
roster carries one proof of possession per validator; each is verified and must
equal its pinned native record. An ML-DSA-65 roster carries none (see
[Committee signature suites](#committee-signature-suites)).
Physical lane catalogs and manifest registries grant no participant authority.
Pool bootstrap, governance rotation and Prepare registration start new work, so
they also require the same native incarnation to admit the committed global
anchor preceding their execution block, matching native transaction routing.
Receipt application (Finalize) continues a registered bundle: it requires each
leg's exact incarnation to exist, not to admit new anchors, so a lane that
starts closing after Register still finalizes the bundles registered on it. The
lane step holds the retirement of an incarnation that a registered bundle names
(`specs/sumeragi_lanes.md` §6.3) until Finalize, Abort or expiry releases the
bundle. Register bounded that expiry by the committed `max_expiry_blocks`, and a
closing incarnation admits no new bundle, so every hold ends.
Private-settlement and all participant-lane authorities require a live
`Committee` key for every member. A Committee-only peer is registered in WSV
and trusted P2P state but is never
added to lane `0`'s signed topology, NPoS candidate set, or global quorum.
Restricted upload, Prepare voting, and global receipt admission all use this
same state-anchored authority boundary.

Ordinary validators receive the proof and opaque fixed-shape delta, not audit
plaintext. Authorized local auditors decrypt and approve the exact plaintext;
the governed default is one approval from N authorized auditors. The global
carrier applies every leg in one state transaction or applies none.

The public record deliberately reveals:

- network and bundle identifiers;
- ordered participant routes and count;
- authority, expiry, lifecycle, and finality heights;
- opaque pool identifiers, epochs, roots, nullifiers, commitments, and fixed
  ciphertext slots;
- availability, statement, proof, capsule, policy, authority, and QC digests;
- each pool's governed audit-policy revisions, current and superseded:
  governed audit-policy digest, key epoch and activation and retirement heights,
  plus the class on roots selecting the public padding addition;
- committee authorities and exact 3-of-4 QCs through a deduplicated catalog;
- sponsor, public fee intent, reimbursement commitment, and terminal status.

A note-funded carrier keeps literal account identifiers, literal asset identifiers,
amounts, memos and business results inside encrypted audit material. V1 does
not hide timing, participant count, dataspace identity, stable-pool activity,
or possible asset inference when one dataspace hosts only one CBDC.

Each leg's governed audit-policy revision fixes one of four plaintext padding
classes. The wallet zero-pads the capsule frame to that class, and openers
reject nonzero padding. The public governance record names the policy digest. A
participant that sees the capsule also sees its padding class. For admitted
legs under a fixed revision, private inputs do not change that class. Inputs too
large for it can still cause an observable refusal. A root selecting
`iroha.private_settlement.padding.v1` also publishes the class on chain
for every revision. Which policy a route uses, a
rotation, the auditor roster size, traffic and timing can still convey
information, and whole messages are not promised to be of equal size.

## Ordinary-account principal

The account-bridge candidate accepts payer-signed native locks for the complete
principal. Each lock debits a normal global asset balance into escrow and retains
a return path to its depositor. The signed evidence binds the network and the
complete payout plan. Funding and payout tickets are independently blinded and
both lists are ordered by ticket.

This is atomic multi-asset settlement with a confidential pool-to-asset mapping,
not a private payment. The payment itself is public:

- each funding lock shows the payer, asset definition, exact quantity, lock
  expiry and lock id; every lock of a cohort carries the same evidence hash, so
  the cohort's payers are linked from the funding block onward;
- Register and Finalize both carry the whole batch: every debit (payer, asset,
  quantity, scale, ticket) and every credit (recipient, asset, quantity, scale,
  ticket), plus the leg routes, pool ids and proof statements. Register publishes
  it before Commit, so a bundle that later aborts or expires still discloses its
  intended recipients and amounts from its Register block onward;
- a batch has exactly one debit and one credit per leg, the assets of a cohort
  are pairwise distinct and each asset balances. Every asset therefore has
  exactly one debit and one credit, so payer, recipient, asset, amount and
  timing of every payment are public and always matchable.

Only the assignment of assets to routes, pools and data spaces, and the in-pool
fee, reimbursement and change values, stay confidential. That holds only while
every pool's governance `asset_binding_salt`, the reimbursement terms salt and
the ticket blindings stay secret. Public facts can still reveal the mapping: a
data space known to use one currency, account aliases under a data-space domain,
or the owning domain of an asset definition. Participants, operators and each
data space's auditors see their own leg's asset. With n legs the mapping is one
of n! orderings before any of these side channels.

A bridge cohort uses distinct globally scoped assets. Every pool ID commits to
the entire sorted set of eligible assets and the entire ordered set of routes.
Anyone can recompute a pool ID and confirm the cohort's composition, but the
derivation pairs no asset with a route. Reusing the same pool in a smaller or
differently composed group fails. The governed private mapping has a separate
random salt for each pool.

The reimbursement terms salt must be 32 secret, uniformly random bytes and must
never be derived from public values. The public reimbursement commitment covers
the reimbursement leg's route, asset, amount, sponsor, fee digest and expiry. With
a salt that an observer can recompute, trying each asset of the cohort against
the commitment reveals one pool-to-asset pair.

For each leg the wallet extends the certified frontier by its first funded
commitment for proof verification. The restricted statement supplies the
position and 32 sibling hashes for the first empty leaf at the retained
anchor. At upload and Prepare, the committee verifies that the position
equals the current tree size less three outputs per intervening epoch. The
path must have empty subtrees to the right and occupied ones to the left.
Folding the empty leaf along this path must give the anchor root. Folding
the funded leaf along the same path must give the temporary membership
root. An intervening append therefore leaves this witness usable within
the anchor window. Only the three certified outputs enter the canonical
tree at finalization. The STARK fixes the funded input hash and
reuses its sixteen amount bytes in the first output hash and both conservation
sums. That output hashes a verifier-derived retirement authority. Spending it
would require a preimage under the note spending-key domain. The ordinary
recipient gets the principal once. Other privately funded roles use their
existing membership, authorization and balance rules.

The coordinator waits for the audit threshold on every leg before requesting
Prepare votes, under the binding and observation-window rules of the prepared
Rust SDK operation below. A committee that lost custody can receive the original
certified material again. Prepare still requires its own verified QC.
A member signs Commit only after its own applied State holds the registered
Prepare locks, which can lag the client's finality proof for Register. Such a
member answers the uniform phase rejection, and the prepared operation repeats
its Commit collection within the bounds of step 6 of the lifecycle. A
substituted signer or a refused Prepare vote still ends the call.

Register checks each funding lock as Finalize will and pins it. The bundle's
staged row stores the lock ids in debit order, and one staged row per lock
reserves it, so no other bundle can pin the same lock. Until the bundle
finalizes, aborts or passes its manifest expiry height, no escrow path can draw
down, cancel, expire or rewrite a pinned lock, and the lock's own expiry is
suspended. Finalize checks the cohort, all certified plan digests, the native
denomination and each pinned lock before paying from custody to normal
recipient balances, and removes the pins with the bundle's other staged rows.
Both the private receipt and the public credits use the same State transaction.
Abort and the block-start expiry sweep release the pins as well; the payers can
then cancel their locks, and anyone can expire a lock whose own expiry has
passed. Refunded or expired custody cannot support a credit.

Pinning closes the free option for payers and third parties that are not the
sponsor. The sponsor may Abort at any time before Finalize, including after
Commit, and Abort releases every pin. A payer who is the sponsor, or colludes
with it, can therefore still walk away until Finalize. A counterparty must not
accept a sponsor who is, or may collude with, another payer. The same holds for
note-funded bundles.

The sixteen-process integration test uses disposable ordinary accounts and
pre-existing private liquidity for the sponsor fee. The three principals each
come from a signed ordinary debit. The test queries all six account balances
at one global validator before funding, after funding and after redemption.
Exact global balance queries issued to participant-only Torii endpoints can be
proxied. For each of the sixteen validators the test instead authenticates the
monetary block and execution result and brackets that validator's own State
publication on one host monotonic clock.
The requested interval runs from the first applied funding debit to the last
validator publishing the recipient credit. Independent payer funding transactions
can proceed in parallel. Balance observers run alongside the wallet after funding
confirmation. The test also scans the certified public block bytes for the
restricted pool salts and ticket openings, and recomputes the public
reimbursement and asset-binding commitments for every route and asset from
public values to check that none matches.

The figures below were measured on the Round 1 source of the account bridge and
have not been re-measured on this source. Three runs of this test on one Apple
M3 Max host (16 cores) completed with
verified balances and all sixteen validators' evidence accepted. The sixteen
processes are four global validators and three data-space committees of four.
The global chain's committee is four. The validator binary was a `local-release`
build with the evidence-only `test-network-private-settlement-route-control`
feature. The host's one-minute load was 125-237 from unrelated builds. All
three debits landed in one block and the credits share the Finalize block, so
the funding and redemption sub-intervals are zero by construction. The first
debit to last credit took 73.8, 82.0 and 79.6 s across all validators. Almost
all of that is proving, audit, Prepare, Register and Commit, and the test
starts proving only after funding is confirmed. This is not a performance
qualification. Still open: ten fresh N=3 runs, the 5 s target and fault cases.

## Canonical Norito objects

The implementation lives in
`crates/iroha_data_model/src/nexus/private_settlement.rs`. All objects advertise
V1 explicitly and are encoded with canonical Norito.

- `AtomicPrivateSettlementV1` binds the network, derived bundle id, authority
  context and expiry, sponsor, exact public fee intent and digest, private
  reimbursement commitment, reimbursement leg ordinal, and canonical leg
  commitments. It carries `sponsor_policy` after `sponsor`: the multisig
  sponsor's policy, absent for a single-key sponsor. The bundle id and the
  carrier transaction cover it, and `validate_sponsor` binds it to the sponsor
  (`SponsorWitness`) before checking the carrier signing bound (`SponsorQuorum`)
  (`specs/account_id_commitment.md` section 6.2).
- The audit plaintext's `PrivateSettlementAuditPayerAuthorizationV1` and each
  output's `PrivateSettlementAuditViewKeyAuthorizationV1` carry
  `account_policy` after `signatures`, outside the signed body. The relation
  binds it to the authorized account before reading any signature; a
  single-key account has exactly one entry whose key binds the account, and
  multisig entries are sorted, unique and all members before signatures and
  weight are checked (`InvalidAuditMaterial`).
- `PrivateSettlementLegPayloadV1` contains the restricted proof statement,
  proof bytes, opaque public delta, encrypted audit capsule, and certified
  restricted-availability metadata.
- `PrivateSettlementDeltaV1` contains one route and opaque pool, the anchor
  root and epoch, exactly two nullifiers, exactly three output commitments
  with aligned ciphertexts, the optional account batch digest, and
  statement/proof/capsule/policy bindings.
- `PrivateSettlementAuditPolicyV1` carries distinct auditor signing and hybrid
  encryption keys, key epoch and height validity, `min_approvals`, and the
  mandatory capsule padding class `capsule_padding` of every capsule sealed
  under that revision. Its self-digest covers the whole body, class included.
- `PrivateSettlementAuditApprovalV1` is a purpose-separated signature over the
  exact network, bundle, leg, full route (data space, lane and lane
  incarnation), auditor, policy digest and key epoch, statement/proof/capsule/
  delta digests, anchor root, authority digest and
  `authority_context_height`, and expiry.
- `PrivateSettlementReceiptV1` carries the exact manifest plus a compact,
  deduplicated authority catalog and per-leg delta, Prepare-QC, and Commit-QC
  references. `PrivateSettlementAbortReceiptV1` carries only opaque identifiers
  and a public reason class.
- `RegisterAtomicPrivateSettlementPrepareV1` is the sponsor-authorized direct
  instruction carrying the exact complete all-Prepare barrier into the
  replicated control-lock map. It is distinct from the later
  `FinalizeAtomicPrivateSettlementV1` financial carrier.

The Prepare barrier, commit bundle, and receipt share the same two-level
`PrivateSettlementAuthorityCatalogV1`. Its `rosters` contain route-free
validator identities and, for a BLS-normal roster, aligned proofs of possession, deduplicated in
canonical first-use order. `leg_roster_indices[i]` selects the roster for
manifest leg `i`. A phase certificate's `authority_catalog_index` remains the
logical manifest-leg ordinal, not the roster index. Before authority-digest or
QC verification, validators combine that manifest leg's exact route and active
lane incarnation with the selected roster to reconstruct the route-bound
`PrivateSettlementCommitteeAuthorityV1`.

### Committee signature suites

A committee signs in the suite of its validators' consensus keys, and every
roster is uniform: four BLS-normal keys or four ML-DSA-65 keys. A mixed roster,
or any other algorithm, is refused. `PrivateSettlementMemberSignatureV1` and
`PrivateSettlementQuorumSignatureV1` carry the suite as a tag, and a signature in
a suite other than its roster's fails verification.

| Suite | Member signature | Quorum signature | Roster proofs of possession |
| --- | --- | --- | --- |
| `bls_normal` | 96-byte G2 point | same-message aggregate of the three, 96 bytes | one per validator, verified |
| `ml_dsa65` | 3,309-byte FIPS 204 ML-DSA-65 signature | the three signatures in ascending committee order, 9,927 bytes | none |

ML-DSA-65 members sign `ML-DSA.Sign` deterministically (no hedging randomness)
with the context string `iroha/private-settlement`, so a restarted member
reproduces a recorded vote byte for byte
(`iroha_crypto::mldsa_settlement`). The signed message is the same framed
preimage as for BLS, `domain || le64(len) || canonical(body)`, where the domain
ends in one zero byte. Signing and verification refuse a message unless its
domain is one of the six purposes a committee member signs (ordinary and priced
availability shares, ordinary and priced phase votes, and the two responder
attestations) and `len` is exactly the length of a non-empty rest. An ML-DSA-65
quorum verifies each of its three signatures against the member the signer
bitmap selects; ML-DSA has no aggregation and no rogue-key attack, so the roster
carries no proof of possession. Both suites refuse a roster that repeats a key.
Lane committees are uniform by construction
(`validate_autoscale_lane_committee_shape`), so a lane on ML-DSA validators
settles with ML-DSA certificates and needs no separate key.

The byte ceilings, not the 255-leg maximum, bound an ML-DSA-65 bundle. A 255-leg
receipt of BLS committees is at most 1,725,407 bytes. An ML-DSA-65 receipt
reaches the 4 MiB receipt ceiling after 101 legs when each leg has its own
committee and after 163 when all legs share one; the Register reservation for
sixteen signatures lowers both slightly. The SDK's 1 MiB round transcript holds
102 ML-DSA-65 certificates, so a larger bundle fails in the availability round,
before anything is registered on chain.

Signature bytes, and the ML-KEM-768 half of a hybrid view key, are Norito byte
vectors written raw (one wire byte per key or signature byte) of one exact
width. The binary decoder and the JSON decoder (base64) refuse every other
width, and so does every in-process constructor: the Rust fields are private, so
no value of another width exists to be signed, hashed or sent. A fixed Norito
array would frame each byte separately and roughly double these sizes.

Reserved all-zero values, duplicate routes or state keys, noncanonical order,
wrong ordinals, wrong participant bounds, expiry before/at authority context,
oversized carriers, and mismatched derived digests are rejected before state
mutation. A receipt is self-contained enough for every global validator to
verify it without fetching confidential material.

## Private-note proof profile

The settlement profile is implemented under
`crates/iroha_core_privacy/src/privacy_engines/atomic_private_settlement/` and reuses the
pinned IVM private-note STARK machinery. Its relation has exactly two input and
three output slots. A positive input proves membership directly under the
anchor for a note-only leg. In an account leg both the funded principal
and any positive fee input prove membership under the temporary root derived
from that anchor. A zero input is a virtual dummy and does not require a
pre-existing leaf. Both slots retain the same
hash/path topology and nonzero secret material. The AIR multiplies each of the input's 16 range-constrained value bytes
by each computed-to-public root-byte difference and requires every product
to be zero. A virtual dummy cannot
contribute value, and its memo binds the current bundle, leg, slot, and private
dummy domain. A subsequent payment can spend one positive output with a
fresh virtual dummy. The file wallet derives both inputs from encrypted local
custody and the new intent. The application supplies new controller signatures
and output authorizations. Output roles remain recipient, optional payer change
and sponsor reimbursement. Inactive output slots carry zero value.

The wallet tracks each network, route and pool separately. Starting with the
strictly sorted activation commitments at epoch 1, it authenticates each
complete receipt against the selected certified Global World's
`world.private_settlement_receipts` table and checks its historical governance
revision. It replays finalized legs in append order. A proof can spend against
an earlier retained anchor, so the wallet appends outputs to the reconstructed
head and increments its epoch once per leg.
Each of the three appended commitments updates the paths of earlier live
notes. The reconstructed epoch, root, tree size, last leaf and ordered ommers
must all equal the certified pool row. The wallet checks remaining nullifiers
for absence at that cut. Missing transitions, including other pool writers
without a supported receipt, leave the prior checkpoint intact.

One-time viewing and spending credentials identify and authenticate local
outputs. A decrypted zero cover advances the tree without contributing a
spendable opening. The wallet encrypts positive openings, credentials and
paths under the same bounded atomic publication as the cursor. Independently
verified Finalize execution consumes the original inputs and binds the
encrypted change keys to the exact receipt. A scan cannot skip this cleanup.
The next scan authenticates that receipt, places its outputs at the actual
append positions and atomically replaces the watched keys with any positive
notes. Neither a scan nor elapsed height releases any reservation.

A restored wallet needs a current certified tip selected independently of
the backup. The cut must match its network, height and decision. The wallet
must catch up before staging a received output. Software storage alone cannot
detect simultaneous rollback of the wallet and its external finality source
or reconstruct a local reservation never backed up or observed on chain.

The [N=3 disjoint recovery test](../integration_tests/README.md) exercises two
wallets whose original proofs name the same three pool anchors. The spending
wallet that registers first finalizes second. Its receipt therefore appends
after the other wallet's change payment, even though both proofs name the
earlier frontier. Each wallet replays receipts in finalization order. The
test requires the first registration to survive the intervening append
unchanged and checks the same sequence after restoring an older wallet.

`prepare_atomic_private_settlement_funding_note_v1` derives a positive funding
commitment before a bundle exists. The release harness funds each pool with
that input and an unspent reserve note, waits for state-resolved Applied
pool activation, and only then chooses an observed committed authority height and
generates the proof. The virtual dummy remains bound to the resulting bundle;
its fixed-shape path does not spend the reserve note. Smoke, fault, leakage and
performance preparation share this ordering. They do not predict how many
admission blocks precede activation or require a later capability query to
equal the activation transaction's block height. Exact historical committee
authorization, governance validity, root membership for positive inputs and
selection of the available native implementation with validated resource limits
remain mandatory. Current runtime
qualification of this harness correction is pending.

The required public `audit_input_commitment` binds the exact two ordered input
openings with SHA-256 inside the AIR. The statement stores the exact raw 32-byte
digest; no hash-wrapper marker bit or normalization may alter it. Its private
preimage contains each input's
128-bit big-endian value, spending-authority digest, rho, blinding, and memo.
The auditor recomputes the same commitment from the capsule and verifies that
each `active` flag is equivalent to a positive value. Including honestly random
rho and blinding prevents a public observer from testing pairs of public note
commitments against this binding. A self-consistent capsule and a cooperating payer's signature
cannot substitute different funding notes for those proved by the AIR.

The sole APZ1 V1 proof wire has one exact public-profile length, derived by
`maximum_encoded_proof_with_deep_bytes_v1` from the admitted parameters and
statement-derived layout, including the DEEP openings. Query-dependent Merkle
frontiers remain minimal and canonical; after those frontiers the encoder
fills the remaining fixed wire with zeros. The decoder requires that exact
length before proof-vector allocation, derives frontier sizes from valid unique
query indices, and rejects nonzero padding, short/unpadded encodings, truncation
and extra suffixes. The eight-MiB protocol ceiling remains an admission bound;
it is not the padding target. Proof digests, restricted uploads and retained
sidecars bind the complete padded bytes. The shared profile descriptor commits
this mandatory wire rule. Fixed proof length does not by itself qualify packet
boundaries, other capture surfaces or the secret-only differential release gate.

The relation enforces a balanced confidential note transition. The account
bridge also binds the temporary funding root and retires the full principal.
It binds the network, manifest proof-binding digest, bundle and leg ordinal,
exact route, salted opaque asset/pool binding, anchor root and epoch, fixed
nullifiers and output ciphertexts, capsule and policy digests, key epoch,
sponsor, public fee intent, and reimbursement terms.
When honestly generated, one-time recipient/view keys reduce on-ledger account
linkability. A proof is accepted only after native verification of the exact
public statement.

Settlement outputs are encrypted with the hybrid `IPH1` codec
(`ivm_private_note::hybrid_wallet`). A one-time view key is an X25519 public
key and an ML-KEM-768 encapsulation key (1,216 bytes); the recipient keeps a
64-byte view secret, the X25519 secret followed by the seed of the ML-KEM key
pair. The sender encapsulates to both halves through the `iroha_crypto::hybrid`
combiner (HKDF-SHA3-256 over both shared secrets and the transcript), derives
the note key from the combined secret, and seals the fixed-width note with
XChaCha20-Poly1305. The ciphertext is `IPH1 || ML-KEM-768 ciphertext (1,088) ||
nonce (24) || sealed note (196)`, 1,312 bytes; the envelope's ephemeral key is
the X25519 half. Reading a note therefore requires breaking both X25519 and
ML-KEM-768. The audit capsule keeps the ephemeral X25519 secret and the 32-byte
ML-KEM encapsulation seed, so an auditor recomputes the exact encapsulation and
authenticates the published bytes. Ordinary private-IVM notes (`IPS1`) keep the
224-byte X25519 `IPNE` codec. The proved relation and the validators check only
the public shape of a settlement ciphertext; authentication is recipient- and
auditor-local.

Every fixed encrypted output's public `recipient` identifier is derived from
its authorized one-time hybrid view key. The statement and delta require all
three identifiers in one leg to be distinct. The complete Prepare barrier and
receipt reject an identifier reused by any other leg. Before voting Prepare,
each committee validator also rejects an identifier already present in
finalized WSV. Global finalization checks a deterministic recipient index over
all finalized bundle history. That derived index is excluded from snapshot
payloads and rebuilt from canonical encrypted outputs during restore, so a
duplicate in persisted canonical output state fails closed. These checks
enforce one-time identifier use at protocol admission; they do not prevent a
malicious sender or network observer from correlating traffic before
publication.

The Rust wallet owns witness material in an owner-only APWB V1 envelope, exposes
only public inspection, and consumes the envelope on every terminal proof
attempt. Its secret input type is deliberately not cloneable, debuggable, or
serializable. After proof self-verification, the native completion boundary
derives the exact fixed-shape delta from the proved statement alone. The
statement binds the retained anchor root and epoch and any authenticated
funding append. No successor root is part of a leg (see
[anchored spends](#anchored-spends-and-deferred-append)). A second native boundary binds each completed leg
to its governed audit policy, exact four-validator authority, and retention
height, then derives every payload/delta content address and one identical
all-leg provisional manifest. The availability-share route requires reserved zero
certificate digests on every leg. Upload, Prepare, Commit and Prepare registration
require certificate digests on every leg. Callers cannot supply those post-proof digests as
trusted values. The Python native worker retains the envelope in a native vault
addressed by an opaque one-shot handle; Python supplies only public
material and receives the statement, proof, derived delta, and encrypted
capsule. No witness enters Python.

Privacy STARK outer commitments, transcript derivation, query sampling and
nonce grinding use SHA3-384 through `privacy_engines/privacy_outer_hash.rs`.
Every digest is an opaque 48-byte string; canonical Goldilocks decoding applies
to actual field openings only. The frame binds the exact catalog, protocol,
compiled profile, role, phase, level, index, counter and ordered length-prefixed
fields with checked big-endian widths. The compiled proof-system and engine
labels are `stark-fri-sha3-384-goldilocks-v1` and
`native-goldilocks-sha3-384-stark-fri-v1`. The note relation's SHA-256 constraints
and ZK-ACE's inner identity/replay Poseidon constraints retain their own owners.

The scalar challenge accepts a nonzero canonical first big-endian 64-bit word.
The Fp4 challenge accepts the first four words only when every coefficient is
canonical; zero is allowed unless the caller states a deterministic public
predicate. Both reject at most sixteen candidates without changing transcript
state, then absorb the complete accepted digest and advance a checked counter.
Queries use sparse Fisher--Yates sampling with rejection from the full `2^64`
source space and at most 256 attempts per draw. Ordered nonce intervals choose
the smallest satisfying nonce independently of Rayon scheduling. The prover
prepares the fixed SHA3-384 framing and padding once per seed, then inserts
two trial nonces into independent sponge states for each paired permutation.
Merkle parents at one level also reuse the sponge prefix through the level
number, then absorb each parent's index and two child digests. Levels of more
than two nodes hash adjacent parents two at a time with the paired
Keccak-f[1600] permutation, whose backend is chosen at run time as for the
SHA3 dependency; the FRI and ZK-ACE verifiers rebuild their terminal trees
this way.

Private row preparation retains at most 4,096 frames and 32 MiB of complete
framed bytes per batch. The prover partitions the ordered leaf buffer into
at most 256 disjoint ranges. Each range reuses space for two rows, or one
at a frame limit of one. The range count respects both limits even if all
workers run simultaneously. Odd batches keep their scalar last row. Exact
length admission precedes allocation. The prover wipes payload buffers,
cloned hash cores and partial block buffers on drop. Ordered
CPU/Rayon hashing uses the existing Core `simd` feature for the SHA3 dependency's
runtime-detected ARM acceleration, with the deterministic software path on
other supported hardware. The prover has one outer suite and no digest-device
option. Local batch limits do not change the proof profile. The ignored N=3
smoke is selected with `atomic-private-settlement-smoke`.

The prover evaluates the constraint quotient, and the fixed-policy columns it
reads, only on the smallest subgroup of the evaluation domain that has more
points than the quotient's degree bound and at least the trace's rows: half of
that domain for the degree-four profile. It interpolates there, and a nonzero
coefficient beyond the committed composition chunks makes proving fail. The
chunks are still committed on the whole evaluation domain, so proof bytes do
not depend on this choice.

For native column extension, the forward FFT uses the public coefficient count.
Grouping degrees modulo the largest power of two within that count leaves at
most two terms per group. Evaluating these constant or linear polynomials
directly skips the first FFT stages over padding. The forward transform stores
each public twiddle `w` as `w * 2^64 mod p` in the same power table allocation.
Montgomery reduction yields the ordinary canonical product at every butterfly.
The trace, masks and committed values keep their canonical representation.
In the quartic extension field, multiplication sums the low and high limbs
for each output coefficient
before reducing, using `w^4 = 7` and `2^96 = -1 mod p` for the Goldilocks prime.

The SHA-256 constraints evaluate the same polynomials at arbitrary field
points. Each 32-bit word accumulates in at most 96 bits before reduction.
For schedule selection, the prover sums the two 64-bit product limbs
separately over at most 64 rounds. Combining them with `2^64 = 2^32 - 1 mod p`
gives a value below `2^102`, so a single 128-bit reduction suffices.

The prover retains the coefficients of the masked trace columns and quotient
chunks when it constructs their commitments. The base and auxiliary columns
share one pair of power tables for the DEEP openings at `z` and `zh`, where
`h` is the native trace root. Workers fill disjoint positions in the original
column order. The prover then mixes coefficient vectors with
the transcript weights and divides each mixture by its linear factor using
synthetic division. It checks both remainders against the openings. One coset
FFT of the summed quotients then gives the full DEEP codeword. A binary
FRI fold applies the common factor of one half after combining its even and odd
terms. For a canonical Goldilocks residue `a`, the half is exactly
`floor(a/2) + (a mod 2) * ((p+1)/2)`.

The verifier groups the authenticated indices by their residue modulo the
native stride. For index `i = r + ks`, the Lagrange weights are cyclic shifts:
`L_j(x_i) = L_{j-k mod N}(x_r)`. The eightfold extension therefore needs at
most eight weight tables for all 136 queries. When the sum of the canonical
column deltas fits in 64 bits, their weighted dot product fits in 128 bits and
can be reduced once. Larger sums use ordinary field arithmetic.

From here to the end of this section, N is the trace length, h is the number of
extension-field coefficients per boundary polynomial and s is the coefficient
stride between the quotient blocks; the preceding paragraphs use `h` and `s` for
the native trace root and its stride on the evaluation coset.
The sole settlement profile is `IvmPrivateNoteFixed2In3OutMaskedQuotient`.
Its public marked SHA-256 descriptor digest is
`904cb6442b06e364d1881c89222e1ebec8177baadd6e65df8672a59d3c3da07b`.
APZ1 retains four extension-field quotient openings per position and its
2,527,280-byte frame. The relation-specific transcript profile binds the
following decomposition before the first challenge.

For trace length N=16,384, the honest masked columns have degree at most
N+975=17,359. The degree-four quotient has degree at most 4·17,359−N=53,052.
Seven binary folds with inclusive terminal degree 143 give an exclusive
chunk coefficient cap D=(143+1)·128=18,432. The 136 distinct FRI positions
and one DEEP point use 137 openings. Each boundary reserves one additional
coefficient for an unopened position, giving h=138.
With stride s=D−h=18,294, four coefficient blocks cover 73,176 coefficients,
including all 53,053 possible quotient coefficients. Before committing the
blocks, the prover samples three private independent boundary polynomials
T₀,T₁,T₂ of degree <h from domain-separated prover randomness. It replaces
block Bᵢ by Bᵢ+XˢTᵢ−Tᵢ₋₁ with T₋₁=T₃=0. Every block has degree <D.
The boundary terms cancel identically in the sum with weights Xⁱˢ.
The existing composition root commits the randomized blocks before DEEP,
batching, folding and query challenges. Both sampled and DEEP identities
use s. The honest blocks have degree at most D−1=18,431. FRI bounds the
batched divided differences at degree 18,431, which permits an individual
block of degree D=18,432 under the batching soundness assumption. Thus the
recomposed degree bound is 3·18,294+18,432=73,314, and multiplying by Xᴺ−1
gives 89,698 (formerly 90,112). The verifier authenticates the recomposed
quotient against the AIR.
Fresh sampling of the masks is an honest-prover requirement. The wire contains
the four randomized block answers and their existing commitment.

The IVM private-note profile IPS1 (`ivm_private_note/stark.rs`) and the
PQ-MASP profile PQS1 (`pq_masp/stark.rs`) in
`crates/iroha_core_privacy/src/privacy_engines/` use the same decomposition and
parameters under their own mask domains, and the argument below applies to
each. Their fixed columns are public statement data, every auxiliary column,
including PQS1's reserved bridge, is trace-masked, and their input and output
counts are public. The PQA1 ML-DSA-65 key and signature and the note ciphertexts
lie outside the STARK transcript and outside this argument. The shared driver
refuses a note profile without boundary masks or whose descriptor does not name
the derived geometry.

In the ideal oracle calculation, fix the honest verifier’s coins independently
of the secret masks. For each successful honest trace, each base and
auxiliary column is masked by (Xᴺ−1)r with 976 independent base-field
coefficients. Direct disclosures use at most 2·136+2·4=280 scalar coordinates
per column, including translated trace openings at the quartic DEEP point.
Interpolation over the base field counts each extension point with its
Frobenius conjugates and counts overlaps once. All these points are outside
the trace subgroup, where the vanishing factor is invertible. Given the
fixed copy challenges, each auxiliary column has fresh masks
even though its native values depend on the base trace. Fixed columns are
public. At each of at most 137 quotient positions, the recomposed value is
determined by the opened current and translated trace values, the fixed columns
and the AIR weights. Interpolation of a degree-<138 polynomial at up to 137
distinct points over the extension field is onto. Independently for each
position the three boundary evaluations therefore make the four block answers
uniform over the affine space with that recomposed value. On overlapping
trace positions the simulator reuses the same value and respects Frobenius
conjugacy. This gives an exact
simulation for these evaluation answers with ideal uniform coefficients.
If S is the set of 137 openings, its monic vanishing polynomial spans the
remaining kernel of each boundary evaluation map. At any one further domain
point the three boundary shifts are uniform and independent. Their image
is the three-dimensional kernel of quotient recomposition. A linear batch
weight outside the line of recomposition weights maps this kernel onto Fp4.
These are fixed-extra-point results under ideal independent coins.

The independent FRI offset has 18,431 extension coefficients, is committed
before DEEP and the mixing challenges, and is directly opened at 136 positions.
The honest batched divided differences have degree at most 18,430. In the ideal
oracle calculation the masked batch can therefore be sampled as a uniform
polynomial in the entire offset space. At queried positions the offset answer
is the sampled batch minus the batch value computed from the simulated openings.
The successive folded mask-space dimensions are 18,431, 9,216, 4,608, 2,304,
1,152, 576, 288 and 144. Each nonterminal layer opens at most 272 ordinates.
All 1,024 terminal ordinates encode the final polynomial's 144 or fewer
independent coefficients. A simulator folds the same sampled polynomial
through all layers and discloses that entire terminal. Counting the layers
as independent masks would give an incorrect leakage argument.

The base, auxiliary, quotient, offset and FRI trees have unsalted leaves.
Consider one successful honest proof of a fixed valid public statement in a
classical programmable random oracle, with fresh private coins. A simulator
samples independent labels for the four private roots. It derives the
ordinary transcript challenges, samples the visible rows and quotient shares
as above, and builds all FRI trees from one uniformly sampled masked batch.
It reconstructs the four private authentication paths from the revealed
leaves and fresh frontier labels, programming their final compressions to
the chosen roots. The FRI roots, terminal, grinding and queries use their
ordinary algorithms.

Write M for the quartic field size and L=131,072 for the coset size. At a
concealed trace leaf, one additional base-field coordinate per independent
column is still uniform. At a concealed quotient leaf, three independent
quartic scalars remain after conditioning on all openings. For the offset
leaf at any extra point y, the three boundary directions also randomize the
batched divided difference unless the four quotient mixing weights lie on
the line spanned by (1, yˢ, y²ˢ, y³ˢ). For independent uniform weights the
probability of that event anywhere in the domain is at most L/M³. Outside
that event a concealed offset has guessing probability at most 1/M even with
the masked batch fixed. In the lazy-sampled oracle, a first query to a
concealed internal compression needs an unseen 384-bit child label. With q
classical observer queries and t total oracle evaluations and labels, these
terms give only a candidate bound. The proposed single-proof estimate is of
order L/M³ + 4qL/M + t²/2³⁸⁴, plus sampling and truncation terms. We have
not established joint real/simulated transcript indistinguishability,
including adaptive oracle queries, unopened Merkle frontiers and the
reconstructed FRI terminal. Fixed-opening agreement and verifier acceptance
do not establish end-to-end zero knowledge. Concrete SHA3 privacy, quantum
oracle access, adaptive repeated proofs, witness-dependent failure and host
side channels remain open.

Mask sampling assumes a secure private prover RNG. Each boundary candidate
combines fresh source bytes by XOR with a domain-separated SHAKE256 stream
from a separate secret 64-byte draw. Conditional on any stream, independent
uniform source draws stay uniform under XOR and canonical rejection.

The verifier evaluates the complete AIR at the transcript-derived out-of-domain
point from the DEEP openings and requires the opened composition chunks to equal
the combined residues divided by the trace vanishing polynomial. The quotient
check on each queried row remains, but it is not the source of AIR soundness.

The aggregate descriptor's 197-bit minimum is an interactive FRI algebraic
error bound. It does not account for Merkle binding, Fiat--Shamir composition
or quantum queries. SHA3-specific protocol soundness and independent review,
current compiled profile/SDK fixtures, native proofs and network qualification
remain required before activation.

Global timeout certificates are delivered to the immutable union of the global roster and usable current-height participant committees resolved from one preceding-State view. Only global-roster senders expand this delivery audience; ordinary votes keep their original global destinations. An unpopulated optional lane or an oversubscribed lane awaiting its first beacon pulse contributes no guessed committee. Other authority inconsistencies remain errors. Existing certificate authentication, exact-view admission and retained retransmission govern observer progress.

## Audit capsule and approval

`crates/iroha_core_privacy/src/privacy_engines/atomic_private_settlement/audit.rs` frames the canonical plaintext
as `APC1` magic, a little-endian `u32` length and the plaintext, zero-fills the
rest of the padding class that the leg's audit-policy revision fixes, and
encrypts the whole class under a random
256-bit DEK with XChaCha20-Poly1305. The ciphertext length is therefore the
class size plus the 16-byte tag, independent of the plaintext length. Opening
rejects a frame whose magic, length or plaintext commitment is wrong, and also
any nonzero byte after the declared plaintext, so each plaintext and class has
exactly one valid padded frame.

The four classes of `PrivateSettlementCapsulePaddingV1` are `KiB4`, `KiB16`,
`KiB64` and `KiB256`; after the 8-byte frame header they hold at most 4,088,
16,376, 65,528 and 262,136 canonical plaintext bytes. The class is the
mandatory `capsule_padding` field of `PrivateSettlementAuditPolicyBodyV1`: every
policy names one, there is no default, and the policy digest covers it, so one
authenticated policy revision fixes one class. Different policies, and so
different legs of one bundle, can have different classes. The sealer takes the
class from its supplied policy; no caller argument, request field, node
setting or default selects it. The single-key fixtures encode seven fixed-width
account commitments and four signature entries. With one Ed25519 auditor the
canonical capsules for `KiB16`, `KiB64` and `KiB256` occupy 18,004, 67,156
and 263,764 bytes respectively. Each of the three outputs carries its
1,216-byte hybrid view key twice, in the output and in its authorization body,
so the canonical Ed25519 leg is 11,450 bytes and fits `KiB16`. An ML-DSA-65
payer, recipient or sponsor needs `KiB64` (52,775 bytes when all three are
ML-DSA-65), and an all-ML-DSA-87 leg (68,442 bytes) needs `KiB256`; each still
seals to a larger class when its policy requires that class. Preflight sizes
each actual authorized plaintext. Shared capsule validation,
`PrivateSettlementAuditCapsuleV1::validate_against(policy)`, checks in this
order: the policy itself (its recomputed body digest), the version, the AAD
binding (`AuditCapsuleBindingMismatch`), the class, which must equal
`policy.body.capsule_padding`
(`PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch`), the
nonce and ciphertext length (`InvalidAuditCapsuleCiphertext`), and the
wrapped-DEK rows. Shared validation recomputes the supplied policy digest and
checks the capsule against that policy. Admission, selected-context
verification and authorized historical access bind the policy digest to the
corresponding governance revision. The low-level sealer checks its supplied
policy and AAD. Every site that accepts a new or retained capsule reaches the
class check through that function: the sealer,
which validates its own output, provisional share material, the certified
upload, committee leg validation before a Prepare vote, every sidecar record
read (restart recovery included), opening, the auditor view before it unwraps a
DEK, and the Rust client and SDK before upload. Share reads, certificate
handoff, Register, Finalize and block replay do not reopen a capsule; they
inherit its binding from verified evidence.

`KiB256` is the largest class. A leg whose canonical plaintext exceeds the
class of its policy, and in particular any leg above 262,136 bytes, cannot be
sealed, even where the governed complete-capsule byte limit is higher; the
wallet refuses it with a typed local error before any new reservation, proof
or publication (see
the prepared Rust SDK operation). A larger class needs its own resource and
governance decision. For operators choosing a policy's class,
`smallest_capsule_padding_v1(len)` returns the smallest class whose frame holds
`len` plaintext bytes. It returns none for zero or more than 262,136 bytes. The
sealer, the opener and this
helper share one frame-capacity calculation (the class size minus the 8-byte
`APC1` header). The helper reports only a mathematical fit, consults neither the
governed mask nor a byte ceiling, and settlement never selects a class with it.

The same DEK is independently wrapped to every auditor in
the exact policy order using the existing X25519/ML-KEM-768 hybrid KEM and an
independent authenticated nonce. Capsule and wrap AAD bind the network,
dataspace route and incarnation, bundle, leg, policy, key epoch, and canonical
plaintext commitment. They also bind the digest of the exact state-anchored
four-validator authority and its `authority_context_height`. The capsule AEAD
authenticates the canonical complete AAD; each DEK-wrap AEAD authenticates that
same AAD plus its exact auditor identity, recipient hybrid key, and KEM
ciphertext. A capsule or wrapped DEK therefore cannot be transplanted to a
different historical roster or authority height.

Residual risk: zero padding closes the inactive tail as a channel, but the
sealing client still chooses the DEK, the AEAD and wrap nonces and the hybrid
KEM encapsulation randomness. No verifier can tell those values from fresh
randomness, so a malicious or compromised sealing client can encode data in
them for anyone who later sees the capsule. The protocol does not detect this;
the sealing client is trusted to use a fresh cryptographic random source.

The capsule includes the exact parties, asset, amount, memo, policy references,
view data, note openings, and output-encryption openings required for audit. It
contains spending-authority digests but no spending secrets. Decryption returns
a zeroizing buffer. The auditor recomputes every public binding, including the
AIR input-opening commitment, validates policy and height, then
signs through `crates/iroha_core/src/private_settlement/auditor.rs`. A
deployment-owned credential-provider boundary keeps encryption and signing keys
outside Iroha; Iroha independently checks the provider's governed public keys and
returned approval signature.

The approval signature is made with the auditor's governed signing key over
`b"iroha:nexus:private-settlement:audit-approval-signature:v1\0"`, the
little-endian `u64` length of the canonical Norito approval body, and that body.
The body names the network, bundle, leg ordinal, full route (data space, lane
and lane incarnation), auditor, audit-policy digest and key epoch, statement,
proof, capsule and delta digests, the anchor root, the committee authority
digest and `authority_context_height`, and the expiry height. Every verifier
below checks the signature over that preimage, requires the approval's policy
digest and key epoch to name the governed policy, and requires
`0 < authority_context_height <= h <= expiry_height` at its own height `h`.

- `validate_private_settlement_audit_approval_v1` in `iroha_data_model`, called
  by Prepare and the sidecar store with the full leg payload after that payload
  has passed its own validation, requires each body field to equal the
  payload's statement and delta, the digests of the actual proof bytes and
  capsule, and the policy digest and key epoch named by the statement. It also
  compares the actual capsule AAD with the statement and the availability
  authority. `h` is the Prepare or collection height.
- `validate_private_settlement_committee_proof_response_v1` in
  `iroha_torii_shared` receives the statement, proof, delta, availability
  certificate, roster and capsule digest, but not the capsule or its AAD. It
  binds the approval to those inputs, so its capsule binding is the digest
  alone. `h` is the manifest's `authority_context_height`. It rejects a policy
  whose approval signing key is also a roster validator key, as sidecar
  admission does.
- `validate_private_settlement_audit_approval_response_v1` in
  `iroha_torii_shared`, used by the Rust client and the SDK native bridges,
  receives the signed approval request and the committee's signed
  acknowledgement. It has no statement to recompute; it checks the policy,
  route, roster digest, request signature and the signed digest of the complete
  approval, with `h` the acknowledgement's `authoritative_height`, and also
  rejects a policy signing key shared with a roster validator.
- `approve_private_settlement_leg_v1` in `iroha_core` checks the auditor view's
  manifest, statement, delta, capsule AAD and availability certificate against
  one another before it opens the capsule, and verifies the approval it signs.

The SDK wrappers (Swift, Kotlin, JavaScript and Python) refuse a native
verifier unless it exports the approval signature domain
(`connect_norito_private_settlement_audit_approval_signature_domain_v1` and its
JNI, N-API and Python counterparts) and reports exactly these bytes. A verifier
built before the domain existed has no such export. Native artifacts pinned
before this export are refused until they are rebuilt and pinned again.
`fixtures/norito_rpc/atomic_private_settlement_audit_approval_kat_v1.json` is a
known-answer vector generated by the Rust tests. The `iroha_torii_shared` tests
and the Rust tests of the C, N-API and Python native entry points require its
signed request to verify and an altered request and a retired bare-hash
signature to fail.

The domain differs from every other private-settlement signing domain, so an
availability, phase-vote or payer signature by the same key does not verify as
an approval, and an approval signature does not verify as one of those.

Capsule access is a read-only authenticated `POST`, not a bearer read keyed only
by the payload digest. Its strict `PrivateSettlementAuditorCapsuleRequestV1`
body contains the complete access policy, and the canonical Norito JSON body is
covered by the identity-bound request signature. The server treats that policy
as evidence rather than authority: one committed `StateView` supplies the
network, authoritative height, and exact route/pool governance projection. An
O(log n) content-addressed lookup reads one durable sidecar, then core binds the
sidecar policy to the governance revision effective at the manifest's
`authority_context_height` and the requested access policy to the revision
effective at the current height. Missing, expired, or unauthorized reads all
return the same unavailable result.

A same-revision read requires the exact historical policy. A successor-policy
read requires a later pool-governance revision in the same `policy_id` lineage,
strictly higher policy revision and key epoch, and an authenticated current
signing key that maps to an auditor identity present in both the historical
policy and the capsule's wrapped-DEK set. Consensus-key reuse is rejected.
This stable-identity rule lets an authorized auditor inspect a retained capsule
after rotation without letting a newly added auditor inherit old ciphertext.
The response attestation binds both the historical `audit_policy` and the
current `access_audit_policy`. Approval submission additionally requires those
policies to be identical, so a successor-policy auditor may read retained
evidence but cannot add an approval to an old-policy in-flight leg.
The retained capsule is validated against its original policy revision: its
class must equal the class of that historical policy body, whose digest the
governance revision committed. Access authorization is checked separately against
the current revision. Historical reads use the original capsule class and
current access authority. Fresh resubmission of old bytes still faces current
admission.

The Rust production transport accepts a separately governed
`PrivateSettlementCommitteeAuthorityV1` and contacts exactly four distinct
endpoints in that authority's canonical validator order. Every auditor response
carries a purpose-separated attestation, in the committee's suite, by the validator at its endpoint's
roster index. The signed body binds the network, payload digest, authority
digest (including route/incarnation and roster), complete restricted-view
digest, exact lifecycle, node-authoritative height, and responder peer ID.
The transport excludes an authority mismatch, an endpoint serving as another
roster member, or the same responder identity appearing through multiple URLs
from quorum counting. One Byzantine or unavailable endpoint therefore cannot
veto three aligned responders. It requires three canonically identical views
after normalizing only the retry-equivalent Collecting/Audited lifecycle and
height, then returns the actually signed middle-height response; it never
rewrites an authenticated height after verification. The authority-bootstrap
compatibility method is not a production trust anchor. Approval delivery is
then attempted at all four authority-ordered endpoints. On each validator,
the auditor view and active policy come from one committed snapshot. After
the sidecar reads, the validator checks the tip and policy again. Only a
height advance permits a fresh local authorization pass, at most twice,
before the single durable approval write. A rollback, rejection or continued
movement fails closed. This never repeats the POST, write or signature.
Each durable
acknowledgement carries a separate purpose-separated responder attestation in the committee's suite
binding the network, exact signed approval digest, payload, authority/roster,
complete acknowledgement view, lifecycle, node-authoritative height, and
responder peer ID. The production client accepts only three unique
roster-aligned responders. It normalizes `newly_recorded` and height solely for
retry-equivalent grouping, keeps `collected`, `required`, and lifecycle exact,
and returns an actually signed middle-height response without rewriting any
authenticated field. Misaligned or duplicate responses are excluded rather
than giving one Byzantine endpoint a veto. The authority-bootstrap approval
method remains compatibility-only.
Missing, stale, unauthorized, split-view, or insufficient approvals prevent
Prepare.

The shipping online-auditor CLI uses only the authority-pinned transport. It
requires the exact current governed policy through an explicit
`--audit-policy` owner-only file, the ordered committee authority as a separate
absolute, owner-only, non-symlink governance trust-anchor file without
unapproved xattrs or extended ACL entries, and an owner-only strict
business-policy file under the same descriptor-bound custody rules in addition
to an explicit local `approve` decision. Restricted files
are opened nonblocking so a checked-path replacement with a FIFO cannot stall
admission before the post-open inode and file-type checks. That
policy binds one exact network, route,
pool, audit-policy lineage and key epoch, canonical payer/recipient/sponsor and
asset allowlists, amount and reimbursement limits, memo bounds, policy
references, and a maximum remaining-height window. Empty identity or asset
allowlists are not wildcards, unknown fields fail closed, and an operator's
`approve` decision cannot bypass a policy mismatch. The business-policy,
decryption-key, and restricted pool-governance inputs have no production
environment-variable fallback.

Restricted files are xattr-free on Linux. On macOS only the exact
`com.apple.provenance` metadata attribute is permitted; the platform ACL
authority attribute `com.apple.system.Security`, every other xattr, and every
extended ACL entry fail closed. Descriptor-bound xattr and ACL checks run both
before and after the bounded read.
Operators must place these files on a qualified local filesystem whose
descriptor-bound xattr and ACL APIs expose every effective access grant. The
release qualification matrix includes native macOS APFS, Linux filesystems
with and without SELinux labels, and rejects unqualified NFS/SMB custody rather
than assuming mode `0600` fully represents remote ACL semantics.

Retired decryption keys must be retained, or retained capsules must be rewrapped,
for the applicable regulatory retention period. The software online-auditor
path accepts repeatable `--auditor-retired-decryption-key-file` inputs and
constructs a nonempty, duplicate-free current-plus-retired runtime keyring. It
selects the exact historical hybrid key named by the governed sidecar policy;
it never tries keys until authentication succeeds. Key files remain runtime
only. Retention or rewrapping is still an operator/governance obligation and a
release recovery test, not an implicit property of AEAD.

## Anchored spends and deferred append

A leg proves membership under a retained note-pool root or its temporary
extension by the funded account input. The statement and delta identify
the retained root by `anchor_root` and
`anchor_epoch`. Neither carries a successor. The approval body carries
`anchor_root`. The proof descriptor binds `anchor=retained-pool-root+epoch`
and `successor=validator-appended-at-finalization`. These first-release
definitions change in place for a fresh genesis. Taira can use them on
its fresh genesis only if the earlier definitions are absent from every
live selection.

- **Anchor checks.** Upload admission, committee Prepare and registration
  each require the exact anchor in the pool's `private_settlement_roots`.
  The epoch must satisfy `0 <= head_epoch - anchor_epoch <=
  PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1` (1024 epochs). At the head's
  epoch the anchor root must equal the head root. Finalization requires
  retention even after the anchor leaves the window for new registrations.
- **Locks.** Each committee member reserves two nullifiers and three
  outputs per leg. Registration also reserves three recipients per leg.
  An ordinary bundle of N legs holds `1 + 8N` replicated rows including
  its bundle row. An account bridge also pins one funding lock per
  debit, for `1 + 9N` rows. Debit order does not identify leg order.
  A priced bundle holds sixteen note resource rows
  (`PRICED_SETTLEMENT_RESOURCE_LOCKS_V1`) and retains the swap book's
  head lock. Neither family reserves a note-pool head.
- **Capacity at registration.** Each bundle has at most one leg per pool.
  The ledger counts outstanding legs of both families in each pool from
  their output rows, three per leg. Including the new leg, the count must
  stay at or below `PRIVATE_SETTLEMENT_MAX_REGISTERED_LEGS_PER_POOL_V1`
  (4096) and satisfy `tree_size + 3 * registered_legs <= 2^32`. Otherwise
  registration returns `Capacity`. A leg continues to count until its
  rows are released, preserving space for every registered append.
- **Finalization.** Validators append each leg's outputs to the current
  frontier in block transaction order. The new head gets the next epoch
  and a `Settlement` provenance record naming the finalization. Changing
  transaction order can change the roots. Every replica applying the same
  blocks derives the same bytes.
- **Rotation.** A pool policy cannot rotate while an output row of either
  family remains registered in that pool (`pool_output_lock_range_v1`).
- **Restore.** Each pool must retain exactly one root per epoch from the
  governed origin at epoch 1 through the current head. Each later root
  must correspond to exactly one finalized leg, in nondecreasing order
  of finalization height. Each finalized leg must have a retained anchor
  earlier than its own append. Each registered leg must have a retained
  anchor no later than the head, and the pool's outstanding output rows
  must fit the capacity rule. Authenticated State or certified replay
  establishes the historical root bytes and exact order within a block.
  V1 retains the full history beyond the admission window. Restore refuses
  a pruned history. Any future pruning rule must preserve anchors of
  outstanding registrations and committee reservations and define how to
  authenticate the remaining history on restore.

## Governed pool activation and policy rotation

`ActivatePrivateSettlementPoolV1` creates the public projection of one
restricted route/pool/asset binding and its canonical initial commitments.
A transaction activating pools in more than one private dataspace uses the
universal dataspace's configured coordinator lane and retains every private
participant leg. Catalog-only ingress and State-based admission apply the same
settlement-target normalization, including instruction vectors and executable
batches. Instruction order cannot select a different coordinator. One or more
activation instructions confined to one private dataspace retain its local
route. The precomputed routing-plan comparison remains exact; stale plans are
rejected rather than repaired during admission.

`RotatePrivateSettlementPoolPolicyV1` is the privacy-governance-authorized
replacement boundary for its auditor policy and key epoch. A rotation is
refused while any leg of either family is registered on the pool. A rotation must name
the exact current `governance_digest`, preserve the route, pool, asset-binding
commitment, frontier, roots, nullifiers, outputs, and receipts, advance the
governance revision by exactly one, use a strictly newer key epoch and different
policy/governance digests, and activate at the block that contains the rotation.
The predecessor must still be active at the preceding height. A rotation is
rejected if a receipt touching the same exact route/pool is finalized at that
activation height; policy activation and pool finalization cannot share that
height.

Each revision commits the audit-policy digest, key epoch and lifecycle.
The digest covers the class in the restricted body. The installed baseline
publishes only this digest for the policy and applies the mask at fresh
admission and pre-write recheck. Its instructions and storage stay frozen.

### Public capsule padding class

The independent release addition `iroha.private_settlement.padding.v1` introduces
`ActivatePaddedPrivateSettlementPoolV1`
(`iroha.private_settlement.activate_padded_pool.v1`) and
`RotatePaddedPrivateSettlementPoolPolicyV1`
(`iroha.private_settlement.rotate_padded_pool_policy.v1`). Each signed request
contains the original public fields and an explicit `capsule_padding`.
The new restricted record `PrivateSettlementPaddedPoolGovernanceV1` authenticates
the mapping and checks that class against the original policy before projection.
Consensus receives no policy body. A false declaration cannot authorize material
under a different class, but can make a pool unusable until a valid rotation.

A [governed change set](runtime_upgrades.md#release-additions) installs
`world.private_settlement_padding`, selects both new handlers and rebinds both
predecessor writers to refusal together. The activation guard requires empty
pool governance, padding and staged-lock tables, including at block start.
No historical class is inferred. A network with existing pools needs a separately
reviewed continuity transition before adoption. Operators also have to inventory
retained material, outstanding work, recovery keys and wallet obligations away
from consensus before requesting activation.

Both operations run the original authorization, routing, lock and planner
checks. An unchanged plan requires the exact stored class and returns without
applying today's mask. A write plan checks that every predecessor has its
original revision row and the incoming key is unused. Before the first insert,
it checks the incoming class against the committed mask at the executing
height. A change due at `E` therefore applies to writes in `E`. A prohibited
current class can rotate out. A rotation retry must name the immediate
predecessor of the stored revision and meet the original inclusion-height
condition. An activation has no predecessor and cannot replay as a rotation.

The table key is the route-scoped pool and governance revision.
`PrivateSettlementPaddingRevisionV1` contains the exact public revision
(governance digest, policy digest, epoch and lifecycle) and class. Rotation
appends a row in the same transaction as the frontier and governance writes,
leaving the superseded row intact. Snapshot restore checks both current and
undo cuts for complete lineage with no extra rows. The route and pool ID
must match their storage key at both cuts. Every row present in
the undo cut must survive unchanged, including its class, and a rotation
must preserve the pool's asset-binding commitment. The certified complete
World proof already commits the table key and value hashes. Both the pool
and multi-pool context publishers check the current and archived rows against
the certified cut before exposing any borrowed proof.
`VerifiedPrivateSettlementPoolCutV1::verify_padding_revision` checks an exact
typed preimage at the original height. An earlier digest-only cut cannot
supply this proof. The selected wallet checks the class from the opened policy,
and admission, Prepare and auditor access check the corresponding rows.
For priced swaps, each committee checks its local capsule against the
current row at availability admission, immediately before persistence and
at Prepare. A missing row or a mismatched class refuses the request even
when the network mask allows the class in the policy.
Historical reads use the original class for each revision, independently of
the current admission mask. Ordinary and retained auditor reads both require
the stored policy's row at the manifest's authority height and the access
policy's row at the committed read height. Either missing or mismatched row
makes the capsule unavailable. When spending a received note, the wallet
checks the opened class at the selected tip before invoking the controller
or reserving the input.

The selected schema must be pinned independently. The addition does not expand
the default set of qualified SDK schemas. The registered leakage comparison
defaults to `baseline-v1`, which requires the eight baseline settlement tables
and rejects a snapshot containing `private_settlement_padding` even if both
captures agree. A successor campaign declares `--settlement-schema padding-v1`
before its runs. That schema requires all nine tables in every generation, so
neither schema accepts the other's evidence. It keeps every baseline check and
decodes the class table's current and undo rows:

- The class and revision of each data space's pool must be literally equal on
  both sides, because the class is public and sets the size of every retained
  capsule. Digests, epochs and heights compare by structure.
- Each key must be one framed pool and revision, name a pool held in the same
  snapshot and agree with the revision in its row.
- Each cut must hold revisions 1 through n of every pool in that cut and no
  others. An undo value must equal the current row.

The row encoding is pinned from the node's own storage writer in
`fixtures/privacy/private_settlement_padding_snapshot_v1.json`. No successor
capture pair exists yet, so this schema establishes no leakage result.
The standalone mixed-class and rotation cases in
`integration_tests/tests/nexus/atomic_private_settlement_padding_class_cases.rs`
exercise the digest-bound baseline instructions. They cannot qualify the
successor's public rows or its activation guard.

The frozen rotated-pool fixture predates the [account commitment
cutover](account_id_commitment.md#92-owner-decision-and-taira). Its test
checks the stored governance bytes, lineage and World root independently
of runtime support. Startup must refuse the retired native definition.

No pool activation or rotation can run in the genesis block: block `h` resolves
the route at anchor `h - 1`, and anchor zero authorizes no route.

The globally replicated projection retains a gap-free public lineage of every
superseded policy digest, key epoch, lifecycle, and governance digest. Snapshot
and restart validation resolve the revision effective at both a finalized
receipt's `authority_context_height` and finalization height, so a receipt
finalized before rotation remains valid as historical evidence while its exact
replay is rejected without mutation. This history does not grandfather pending work: a bundle prepared
under the old policy that crosses the activation boundary fails closed before
any global mutation. Operational recovery still requires retaining old
decryption keys for retained capsules or governing and testing capsule
rewrapping before those keys are destroyed.

## Restricted confidential availability

`PrivateSettlementFileSidecarStoreV1` persists provisional and certified
encrypted records addressed by the committed payload digest. The store enforces
owner-only directories and files through the shared `iroha_fs::PrivateDirectory`
owner, with retained ancestors, non-followed single-link regular files, a
single-writer process lease and native exclusive lock. Unix uses owner modes and
directory fsync; Windows requires local NTFS, protected current-user DACLs,
reparse rejection, retained non-delete-sharing ancestors and write-through native
publication. A retained `.staging` child owns the exclusive `.writer.lock` and
at most one unpublished native temporary file. Canonical decode/re-encode precedes
same-volume native rename from that child into the committed record directory;
both original directory owners remain retained and both namespaces are synced.
Startup cleanup retains only the original lock and temporary file, independently
of the committed record count (default 256, hard maximum 4,096). It checks committed
record custody one original at a time and preserves the shared cleanup owner's
all-originals checks within the staging namespace. Unknown root or staging names,
unsafe committed records, missing staging custody, flat root locks/temporaries,
and the retired `.tmp` directory layout are refused without migration. A failed
publication with uncertain durability poisons the store until restart. These
source contracts require native platform testing and crash-durability evidence;
cross-compilation does not establish runtime qualification.

Before admitting either signer, startup validates the canonical records against
an independent inventory of certified nonterminal payload digests and
[priced leg custody](private_swap.md). The
owner-private `.inventory-size` frame fixes the number of numbered slots in
`.inventory`. A new store publishes size zero before creating that directory.
At peak occupancy there are at most 4,096 slots. Freed slots are reused.

To grow the inventory, the writer publishes one vacant slot and then the new
inventory size. To create a certified record, it publishes the slot's creation
intent, the record and finally the held digest. Each publication uses the same
staging, sync and rename sequence.

The writer signs or acknowledges a transition only after
`iroha_fs::durable_commit` makes the whole transition durable. On Apple
platforms, write barriers order the publications and one full drive flush
completes the transition. A power failure can leave a prefix of the transition,
just as a crash between syncs can on other platforms. A failed final flush
poisons the store until restart.

Ordinary nonterminal phase changes replace only the record. A terminal
transition writes its evidence to the record, then vacates the slot before
releasing in-memory reservations. Retention pruning can subsequently unlink
that terminal record.

Each priced leg uses the same allocator for its payment and a separate slot
for its staged result, including the registration marker. Each intent pins the
leg, the record kind and both permitted states of that record.

On restart the store checks every allocated slot, including vacant slots.
It can discard one excess vacant slot from interrupted growth, resolve a
creation intent from the absence or presence of its validated initial record,
vacate a held slot whose exact record is durably terminal, or resolve a priced
record change from its validated old or new state. A missing held
record, an unaccounted nonterminal record, or a missing or malformed inventory
in a populated store returns `Corrupt`. A successful scan reconstructs
nullifier and output reservations from the verified `Prepared` and
`CommitCertified` legs. No reservation names a pool head.

The inventory and records share the Kura store root. Wiping that root for a
resync erases both. A fresh root opens empty, and replaying the public chain
cannot reconstruct private pre-registration obligations. Rolling back the
entire store to an older internally consistent copy can also pass the scan.
Restoring one ordinary leg's earlier valid phase can pass because the slot binds
its payload digest, which stays the same across phases.

After `Corrupt` or a known custody erasure or rollback, preserve the evidence
and keep the validator out of availability and Prepare signing. To resume with
outstanding legs, use independently authenticated, current committee evidence
to establish each leg’s latest phase and reservations, then verify the repaired
store passes startup. If a complete accounting is unavailable, keep signing
offline until every possible obligation has a verified terminal outcome or has
expired at the finalized height. An empty global lock table cannot establish
this for unregistered legs. Preserve
restricted material through its retention height. A populated pre-inventory
store is refused. Drain it using its existing software, meet its retention
obligations, and provision a fresh store before activating the new signer.

Those locks use exact-route keys: nullifiers are reserved by
`(route, pool_id, nullifier)`, and outputs by
`(route, pool_id, commitment)`. Equal opaque values on different routes do not
alias, while a conflict on the same full route cannot be bypassed by reusing a
pool identifier.

On Windows, APS retains handles to the private root, `.staging` and `.inventory`.
It uses an exclusive original writer lock, bounded original-file reads and
borrowed cross-parent journal publication. Failed mutations retain their original handles;
publication/disposition latches preserve the existing committed-error and restart
boundary. The canonical records, reservation keys and lifecycle policy are shared
with Unix. Native source and failure controls still require current-source
execution and the separate real-process persistence-cut qualification; the
optional governed APS configuration remains disabled by default.

Access views are least privilege:

- the exact four-validator authority may fetch proof, approvals, and opaque
  delta material of a promoted (certified) record until its signed retention,
  whether or not new admissions are open;
- a currently governed auditor may fetch the padded encrypted capsule of a
  promoted record through the exact state-bound policy and stable-identity
  authorization described above, until the same retention; decryption
  additionally requires the exact historical key retained by that identity;
- a validator that signed an availability share keeps serving exactly the
  bytes that share covers until its signed retention, promoted or not, through
  the retained-leg reads: the exact four-validator authority may fetch proof
  and opaque delta material, and a currently governed auditor the padded
  encrypted capsule under the same authorization, by naming the final manifest
  and the complete availability certificate it binds for the leg. These views
  carry no approvals or lifecycle. Rust, Swift, Kotlin, JavaScript and Python
  clients sign the exact POST body and verify the returned view against that
  body, the configured network and the requested payload digest. The Swift,
  Kotlin, JavaScript and Python clients require matching native verifiers.
- public and authenticated client status views expose only lifecycle metadata;
- once a request passes authentication and request admission, missing,
  unauthorized, and retention-expired restricted reads share one unavailable
  result class. That is one response class, not timing indistinguishability:
  a refusal from the in-memory index and one after a record read take
  different time.

Custody starts only at the availability-share route: `persist_and_sign` writes
the sole new record, a provisional one. The leg-upload route promotes an
existing provisional record whose restricted bytes match exactly; it cannot
create one.

A share request carries provisional material. Its manifest has a zero
availability-certificate digest on every leg, because no availability
certificate exists yet. The share route checks the manifest in that
provisional form and refuses a final one. The leg-upload, vote and
certificate routes require the final form, with every digest set.

The share route runs these steps in order:

1. Checks that read no state and run no cryptography. The authenticated
   account must be the manifest sponsor; otherwise Torii answers 403
   `private_settlement_sponsor_required`. This node must be one of the four
   validators the request names; otherwise it answers 503
   `private_settlement_service_unavailable`.
2. The request policy, as one admitted job of the sponsor's account pool on
   one committed view (see request admission under Torii interfaces):
   - the provisional shape of the material and its manifest (400
     `private_settlement_invalid_request`);
   - the manifest's network, the governed admission window and the sponsor
     account (400 `private_settlement_phase_rejected`);
   - the governed participant, expiry-span, proof, capsule and
     auditor-threshold limits; the padding mask in force at this view, which
     must permit the capsule's class (shape validation has already required
     that class to equal the class of the leg's audit policy); the signed
     `retention_until_height`, which must
     equal `expiry_height` plus the committed `sidecar_retention_blocks`; and
     last the committee authority, whose roster proofs of possession are
     cryptographic (400 `private_settlement_invalid_request`).
3. A second admitted job of the same pool, after test-network route control,
   on a new committed view. If the height moved since step 2, the request
   policy runs again at the new height. Then
   `admit_private_settlement_provisional_upload_v1` runs at that height. It
   writes no durable record; it may hold an in-memory reservation and leave
   an in-memory proof verdict (below).
4. In the same job, `persist_and_sign` takes the verified upload that step 3
   returned, writes its provisional record and only then signs the share. An
   exact retry of material already durable here reuses the existing record
   instead of writing a new one. It accepts no other input. Immediately
   before the write it takes a fresh committed view and repeats the network
   and entitlement checks, including the padding mask, of step 2 below
   (`recheck_private_settlement_provisional_upload_v1`). A committed receipt
   or abort, an anchor outside the window, a spent resource or an excluded
   audit class now refuses the write and the share with 403
   `private_settlement_upload_not_admissible`. The write
   repeats the identity and capacity checks under the store lock and takes
   over exactly that upload's reservation, by digest and ticket. An upload
   that holds no reservation, because its material was durable at the
   precheck, is refused with 503 `private_settlement_admission_pending` if
   the record has since been removed and another request now holds the
   digest or bundle leg. If pruning removed the record and no replacement
   is pending, publication returns 404 `private_settlement_unavailable`.
   The retry cannot recreate the record or obtain a share. A new write
   requires a fresh admission and its own reservation.

   A block that commits after that fresh view and before the signature is
   not seen: Torii reads committed state without ordering against block
   commit, and the store lock does not order against it either, so no local
   guard closes this window. Class membership is decided at the last
   committed view used by the check. A terminal receipt or Abort defeats
   subsequent use of that bundle, but a head advance leaves Prepare possible while the anchor stays
   within the window and the required resources stay available. A
   mask change after that view does not invalidate the signature or release
   retained custody. Fresh promotion still checks the current mask.
   Registration, Prepare and finalization retain their own height and state
   checks. A share signed in this window costs its record: it stays charged
   to its own sponsor, the only account that may upload for that manifest,
   until its signed
   retention passes, unless a committed receipt that binds its exact material
   releases the charge earlier (see unbound records below). An abort alone
   does not.

`admit_private_settlement_provisional_upload_v1` runs these checks in order:

1. The material passes its shape check (400
   `private_settlement_invalid_request`) and names this node's network
   (`NotAdmissible`, which Torii maps to 403
   `private_settlement_upload_not_admissible`). A share caller does not see
   that network refusal: the share route's request policy refuses a foreign
   network first, with 400 `private_settlement_phase_rejected`.
2. The current committed World entitles the leg to custody. Otherwise Torii
   answers 403 `private_settlement_upload_not_admissible`. Entitlement means:
   - the bundle has no committed receipt and no committed abort or expiry
     marker. An abort need not move the pool head, so the anchor gates below
     would still admit the legs of an aborted bundle. The refusal covers new
     custody and new shares only. It removes nothing already retained:
     pruning keeps a record until its signed retention passes;
   - the statement's pool has committed state and governance, and both validate;
   - the governance validates against the leg's audit policy at the
     authority-context height: the policy's recomputed digest, which covers its
     capsule padding class, equals the digest of the revision effective there;
   - the padding mask in force at this committed view permits the class that
     the policy body just authenticated fixes. The mask is the current limits
     of the committed private-settlement policy parameter, or the protocol
     default, which permits all four classes, when that parameter is absent; a
     present parameter that does not decode as a valid canonical policy
     entitles nothing. Class membership is decided at this committed view, so
     a check whose view is at or after a mask change's effective height admits
     no fresh material in a class it excludes, even under a revision that
     remains active, and custody already held stays readable;
   - the governance digest (`governance_digest`) of the pool's committed
     governance is non-zero and equals the pool's restricted policy digest. A
     mask-permitted class alone is never an entitlement;
   - route, pool and asset binding match;
   - the pool does not retire at or before the leg's expiry;
   - the statement's anchor (`anchor_epoch`, `anchor_root`) is a retained root
     of the pool inside the anchor window of the committed head, and is the
     head root at the head's own epoch;
   - no nullifier is spent, no output commitment exists, and no output
     recipient is already indexed. A funded commitment must also be fresh
     and its temporary append must authenticate at the retained anchor;
   - the committed pool can still append the leg's three outputs.

   These are the public gates of Prepare, evaluated at the current head.
   Auditor approvals and durable availability do not exist yet; Prepare
   checks them.
3. The store precheck. It measures the record exactly as the write would
   encode it at this height, then decides by identity before capacity:
   - the same full material already durable here, as a provisional record or
     as the certified record promoted from it, passes with no reservation.
     Step 4 still runs: a durable record is evidence of its bytes, not of a
     verified proof, and only an in-memory verdict for the exact verifier
     input stands in for a run of the verifier;
   - a digest or bundle leg durable here with other material is refused with
     409 `private_settlement_conflict`;
   - a digest or bundle leg that another request is admitting is refused with
     503 `private_settlement_admission_pending` and `Retry-After: 1`;
   - otherwise the capacity rules below apply (429
     `private_settlement_sponsor_quota_exceeded` or 507
     `private_settlement_capacity_exceeded`), and the new upload reserves its
     share of every bound. The reservation lasts until the write takes it over
     or the admission is dropped, whichever comes first.
4. Proof verification of the leg intent. Every admitted upload needs a
   successful native verification of its exact verifier input, or the
   store's remembered positive verdict for that input (below); the verifier
   itself does not run for every upload. A relation failure or a proof that
   does not verify is refused with 400 `private_settlement_invalid_request`.
   A verifier that stops on a local resource limit, such as a failed
   allocation, including one while it checks an opened proof row, has not
   judged the upload: Torii answers with the overload
   refusal, 503 `private_settlement_overloaded` and `Retry-After: 1`, which
   the SDK retries like a shed request. A verifier that stops on a local
   invariant or profile fault, again including one in an opened-row check,
   answers 503 `private_settlement_service_unavailable`. Every
   refusal drops the admission, which releases the reservation. Only a
   successful verification mints the
   `PrivateSettlementVerifiedProvisionalUploadV1` that step 4 of the share
   route consumes. It owns the exact material, borrows the store that admitted
   it, and holds that admission's reservation; dropping it releases the
   reservation without a write.

   The store bounds this work per exact verifier input: one digest over the
   canonical proof intent, statement and proof bytes and the genesis hash. The
   authoritative height is the verifier's only other argument. It decides
   nothing but the live window from the authority context height through the
   expiry height, and neither the relation nor the proof transcript contains
   it. Every request decides that window at its own committed height before the
   lookup. A request outside it is refused with 400
   `private_settlement_invalid_request` without a run, and that refusal is not
   remembered: a member that was behind can verify the same upload later. A
   verdict therefore holds at every live height, as on the priced path. At most
   one upload verification of an input runs concurrently on this node. A request
   that reaches this step is first looked up among the remembered verdicts: a
   remembered verdict decides this step at once, passing or refusing the
   upload, even while every verification slot is busy. Only an input with no remembered verdict meets
   the running limit: it is refused with 503
   `private_settlement_admission_pending` and `Retry-After: 1`, and waits for
   nothing, while the same input is being verified or while as many
   verifications run as `sidecar_max_records`, whatever their inputs. A
   definitive verdict (verified, or refused by the relation or the proof) is
   remembered for later identical requests; a resource limit or invariant
   fault refuses the request and is not remembered. The memory holds at most
   `sidecar_max_records` verdicts, forgetting the oldest first. It is kept
   only in memory and keyed only by the verifier input: it is never derived
   from a record's existence and never persisted. So a retry after a fault,
   after its verdict was forgotten or after a restart is eligible for a fresh
   verification, if it passes the steps before this one and finds a free slot.
   Prepare can read a positive admission verdict from this same store while the
   intent is live at its own height, also when blocks have committed since the
   share. It consumes no upload slot, waits for no unfinished verification and
   adds no entry to this memory.

An uploader therefore cannot choose a longer custody period, and two
concurrent requests for one new digest or bundle leg cannot both reach the
verifier. Exact retries of durable material share one concurrent
verification per verifier input and reuse its verdict while the memory holds
it; they are not limited to one verification over the record's lifetime. The
request-admission permits of the sponsor's account pool bound how many
distinct inputs run at once.

**What the proof check establishes.** The native verifier accepts the leg's
proof for its exact statement (the retained anchor, any temporary funding
append, nullifiers and output commitments), bound to the manifest's proof intent, the
network and the authoritative height. Together with the World gates this shows
that the leg uses a retained root or its authenticated temporary funding
append and that nothing committed has already spent or created its
nullifiers and outputs. For a note-only leg this does not show that the
leg moves value. The settlement relation balances inputs
against outputs and accepts a leg whose inputs are all zero-value padding, so
proof acceptance is no evidence of a funded input, of note ownership by the
sponsor, or that the bundle will reach Prepare. What entitles a sponsor to
custody today is only: a registered account that signs the canonical request
and passes the structural sponsor check; a manifest inside the governed
admission window and limits; a leg that passes the World gates and the proof
check above; and room in that sponsor's per-validator quota and the
validator's capacity. No on-chain sponsor permission exists.

A record is **unbound** while it charges its sponsor's quota. On a retained
record only certified evidence ends the charge: a verified Prepare
certificate persisted for the record, or the committed global receipt that
finalized it, recorded as a `Finalized` lifecycle or as the release marker
below. Pruning also ends the charge, by removing the record. A validator that
signed a share but missed promotion keeps only the provisional record; when
the committed receipt binds that record's exact material (the final manifest
with its availability-certificate digests cleared equals the provisional
manifest, which commits the leg's payload digest, and the receipt's leg delta
and committee authority match), the finality worker writes the receipt's
digest into the record as an accounting-only marker. The marker ends the
charge; the record keeps its bytes and signed retention, and open rebuilds the
release from it. The release is monotonic: a late promotion copies the marker
into the certified record, whichever valid availability certificate it
presents, and restart keeps it. A certified record promoted under another
valid certificate for the same availability body is released the same way by
a verified receipt whose final manifest differs from the record's only in
availability-certificate digests and whose leg delta and committee authority
match; its lifecycle is unchanged, so it still expires after its manifest
height. The match is by payload: the receipt does not carry the winning
availability body, so the record's `retention_until_height` is not compared
and the record keeps its own. The release is accounting-only, so it changes
no custody duration. A record is unbound exactly when it has no persisted
Prepare certificate, its lifecycle is not `Finalized` and it carries no
release marker: provisional records, `Collecting` and `Audited` records,
`Prepared` records that hold only this node's own Prepare vote, and `Aborted`
or `Expired` records, each of them only while it has neither that
certificate nor a release marker. A receipt that binds the exact material
can release a record in any of these lifecycles, a still `Collecting` one
included. A local vote is not evidence: otherwise a
sponsor could free its quota with votes that never form a certificate. A
record is **live** while it is provisional or nonterminal; only live records
can still grow. The store keeps two counts:
- for each sponsor, the number and canonical bytes of its unbound records;
- the number of live records.

It rebuilds both exactly from the records on open, so a restart preserves
them. Reservations of admitted but unwritten uploads exist only in memory; a
restart drops them together with their requests.

The bounds below are checked only when a new provisional record is admitted.
Admitted but unwritten uploads count as stored records in every bound. The
checks run in this order:

| Order | Bound | Refusal |
|---|---|---|
| 1 | The new record is at most 11 MiB (`PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1`) and its projected growth fits the 1 MiB reserve | `CapacityExceeded` |
| 2 | The sponsor's unbound and reserved records + 1 ≤ `sidecar_max_unbound_records_per_sponsor`, and their bytes + the new record ≤ `sidecar_max_unbound_bytes_per_sponsor` | `SponsorQuotaExceeded` |
| 3 | All records + reserved records + 1 ≤ `sidecar_max_records` | `CapacityExceeded` |
| 4 | Stored bytes + reserved bytes + the new record + 1 MiB × (live records + reserved records + 1) ≤ `sidecar_max_total_bytes` | `CapacityExceeded` |

An exact retry is recognized before these checks, so material already durable
here is never refused by this new-record budget, even above the current
bounds.

Independently of these bounds, the write of a new provisional record and every
creation of a certified record, promotion included, first check that the
inventory can supply a slot. With all 4,096 slots allocated and none vacant,
either is refused with `CapacityExceeded` (507
`private_settlement_capacity_exceeded`) before any publication and before the
store is poisoned; on the share route no share is signed.

The 1 MiB held per live record (`PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1`)
reserves room for later growth: promotion, approvals, certificates and terminal
evidence. Promotion and lifecycle transitions never check the record count or
byte total. Nothing is evicted to make room. Of the capacity checks, a later
transition of an otherwise valid record is refused only if the record would
pass the 12 MiB readable bound, or, for promotion, by the inventory-slot
check above.

Before proof verification or a quota reservation, admission measures the
extra copy of the delta in the verified leg. It also measures each governed
auditor's fixed-width account commitment and a signature of the exact width for
that auditor's signing algorithm. These measurements use standalone canonical
Norito frames, which include their own headers. Each identity can appear in
the ordered approvals at most once. The bound covers the full roster even
when fewer approvals suffice.

The bound adds 2 KiB per approval for the fixed fields and framing, and 64 KiB
per leg for the remaining lifecycle fields, including the three aggregate
signatures and the successor frontier. The frontier has at most one sibling
per bit of its 64-bit tree size. A projection above 1 MiB returns
`CapacityExceeded` before the store promises custody. The total counts each
grown live record and its full reserve when admitting another upload. File
replacement, staging and the inventory need additional disk space.

Of the capacity limits, open refuses only a store above the hard maximum of
4,096 records. Open also refuses an invalid record format, a store another
writer owns, a record that fails its integrity checks, and an inventory it
cannot recover. A store above a reduced `sidecar_max_records` or
`sidecar_max_total_bytes` still opens, serves its records under the ordinary
read policy and drains, and admits nothing new until it is back within
bounds.

**Retention.** This validator signs an availability share only after the
material is durable here, and the signature promises custody until the
signed `retention_until_height`. The store does not record whether a signed
share left the node, so it treats every record as covered by that promise:
certified and self-attested material keeps its signed retention. These
records become eligible for pruning:
- a terminal certified record, once the observed authoritative height
  exceeds the `retention_until_height` of its signed availability body;
- a provisional record, once the observed height exceeds the same signed
  retention height.

After each reconciliation page the worker prunes the whole store at the height
that page sampled. A successful post-page prune removes every record already
eligible at that page's sampled height. Neither the signed retention height nor
the first page after it guarantees deletion. A certified record must become
terminal. A matching receipt or Abort can resolve it; an unresolved expired
record may wait for reconciliation of its own page. A failed disk operation
interrupts the scan and stops the worker, which fails closed and prunes nothing
while it is stopped. The signed retention
bounds how long custody is promised, not how soon the disk is reclaimed.

Nonterminal `Collecting`, `Audited`, `Prepared`, and `CommitCertified` records
are never pruned. No record is reclaimed at manifest expiry, whatever its
lifecycle or certificates. Only material this validator never attested to
could be reclaimed earlier, and the store cannot tell such material apart:
`persist_and_sign` writes a record immediately before signing it. Committee
and auditor reads of a record end at its retention height at the latest.

Admission and custody have separate lifetimes. Committed policy decides
whether new work may start (Torii's `private_settlement_admission_open_at_view_v1`,
core's `ensure_private_settlement_admitted_v1`): the share, promotion, vote,
certificate-handoff, auditor-approval and Register paths. Reads of existing
custody never consult it: committee-proof, auditor-capsule, the retained-leg
reads, leg-status and sponsor certificate recovery serve a record through its
signed retention under
the record's committed access policy, and Finalize, Abort, expiry,
reconciliation and pruning likewise continue after a closure. A closure takes
effect only after every previously admissible expiry; custody obligations then
drain as reconciliation resolves records and pruning removes them after their
signed retention. `PrivateSettlementFileSidecarStoreV1::obligations_v1` reports
this validator's remaining unresolved and retained records. A route answers
`private_settlement_unavailable` only because the record is absent, outside
retention or not authorized; node configuration holds only capacity and
request permits and can end no obligation early. Revoked auditor authority
remains a legitimate refusal.

A validator that signed an availability share but missed promotion keeps the
provisional record until its signed retention and serves it through the
retained-leg reads (`retained-proof` for the leg committee, `retained-capsule`
for governed auditors). The request names the final manifest and the complete
availability certificate. The store refuses, from its index before reading any
record, an unknown digest, a provisional record reconciliation set aside, a
height past signed retention, a certificate the manifest does not name for the
leg, and a committee reader outside the leg committee. It then reads the
certified record or, if none, the provisional one, and requires the record's
signed body to equal the certificate's byte for byte, the record's manifest
projection (certificate digests cleared) to equal the presented manifest's, and
the certificate to verify under the record's committee authority with this
validator's signer bit set. Core also refuses a manifest that a committed
receipt for the bundle contradicts, which covers the window after a restart
before reconciliation marks the record set aside again. The read writes
nothing, reserves nothing, charges no quota and changes no lifecycle, so it
reopens no voting; promotion after expiry stays refused. A requester can name
stored bytes only by holding a certificate over them that carries this
validator's signature, so the route answers nothing a certificate holder could
not already verify, and both responses authenticate themselves against the
request (`validate_private_settlement_retained_proof_response_v1`,
`validate_private_settlement_retained_capsule_response_v1`).

The `committee-proof` and `retained-proof` responses encode `proof` as one
standard padded Base64 JSON string, the same representation used for upload.
The decoder rejects byte arrays, URL-safe substitutions, missing or excess
padding, nonzero pad bits and decoded lengths outside 1 through 8,388,608
bytes. It bounds both the encoded string and the decoded destination before
allocation. A maximum-length proof and one extra byte both occupy 11,184,812
Base64 characters, so the encoded length alone cannot enforce the raw limit.
Both buffers count against the caller's cumulative Norito allocation budget.
The complete SDK response still has a 32 MiB limit. Binary Norito fields,
proof verification and digest inputs use the original bytes. A successful
response binding check alone does not verify the STARK.

Reconciliation moves an unresolved `Collecting`, `Audited`, `Prepared` or
`CommitCertified` record to `Expired` once the height passes its expiry. The
transition releases the record's nullifier and output reservations;
the record, and its quota charge if it is unbound, remain until pruning
removes the record.

As a consequence, a failed attempt, one that no Prepare certificate or
committed receipt released, charges the sponsor's quota until pruning removes
it. It is eligible for pruning once the observed height exceeds its signed
retention, by default `expiry_height` plus 1,000,000 blocks
(`sidecar_retention_blocks`). A certified record must become terminal. A
matching receipt or Abort can resolve it; an unresolved expired record may wait
for reconciliation of its own page. A successful
post-page prune removes every record already eligible at that page's sampled
height; neither the signed height nor the first page after it guarantees
deletion (see "Retention" above). A sponsor
whose unbound records fill `sidecar_max_unbound_records_per_sponsor` at one
validator cannot store new material there until one of them is pruned or
released; an exact retry of material already durable there is not refused for
capacity. This is the chosen policy: releasing the charge at expiry while
keeping the bytes would let one sponsor fill the global store over successive
expiry windows.

After pruning, the leg-status route answers `private_settlement_unavailable`
for that leg. Bundle status answers from any surviving local leg of the
bundle, or from a public terminal record when one exists.

A finalized global receipt or authoritative abort/expiry is required before
staged reservations are released. Committed terminal rows are found by bundle
identifier, which does not bind the final manifest: this validator can hold
another valid final manifest of the same intent, for example one with a
different availability certificate for some leg, while the network settles
the selected one. The production entry point `reconcile_committed_state_v1`
first refuses a receipt and an abort for the same bundle together, whichever
manifests they name, because committed state never holds both. It then sets
aside a single row that names another manifest: the row does not change the
record's lifecycle, and the record follows its own expiry and retention. A
receipt for another final manifest can still release the record's charge
when it binds the same projected material (see unbound records above). Only
for a provisional record that a verified receipt does not bind is the
set-aside remembered, as a reconciliation optimization: one committed receipt
resolves a bundle, so the index marks the record in memory, reconciliation
pages skip it, and a repeated observation of that receipt reads nothing. The mark is not persisted: after
a restart the first page that reaches the record verifies the receipt once
more and marks it again. Only a receipt whose projected manifest equals the
record's makes that pass read the record; any other receipt is set aside
from the index alone. A row that names the record's manifest must match it
exactly, and any other inconsistency fails closed. Torii's supervised
finality worker runs each reconciliation page as one blocking job. If the
locked store is healthy and holds no certified, provisional or priced records
(including shared evidence), the worker ends the tick without reading State.
An insertion after that observation enters the next scan. Otherwise the job
reads committed rows at one authoritative height, reconciles and prunes at
that height, including when the page contains no candidates.

The page holds no store lock between its snapshot and a record's
reconciliation, so an authorized writer (an audit approval, a certificate)
can advance a record from a newer committed view in between. With no
terminal row, `reconcile_committed_state_v1` then reports
`StaleObservation` for a snapshot height below the record's local lifecycle
height and writes nothing. The worker reads that bundle's rows again from a
new committed view and reconciles the record once more; a record still stale
after that stays pending until the next page reaches it. Any other
reconciliation or pruning error stops the worker and fails the service
closed. The exact-row entry point `reconcile_terminal_state` keeps refusing a
height below the record's as an invalid transition.

## Prepared Rust SDK operation

The Rust request constructor verifies the canonical restricted bytes against
each availability body's digest and size before it retains the material.
Clones share immutable data. The workflow uses those verified content addresses
across checkpoint reads. Every certificate snapshot still has to match every
leg, authority and signature. A new request or direct promotion validates the
caller-supplied bytes again.

`AccountClient::private_settlement` uses the existing durable workflow owner for
caller-retained prepared artifacts. It persists the exact availability snapshot
before promotion, recovers committee certificates, and signs the exact Register
and Finalize carriers through the normal account context. A returned
`VerifiedPrivateSettlementReceipt` requires successful original Finalize
input/output under pinned-genesis finality; a query receipt alone is insufficient.
Read-only resume reauthenticates that original block, including at the final tip.
Without a local Prepare checkpoint, resume still recognizes another
coordinator's settlement of the same final manifest: it verifies the Prepare
QCs of the authenticated Finalize against the retained manifest, deltas and
committee authorities, then applies the same receipt checks. Identical
provisional inputs alone do not give that manifest: it commits to the digest
of each complete availability certificate, and another coordinator may certify
availability with a different valid signer subset. Such a settlement is not
recognized as this request's.
No plaintext witness or restricted proof/capsule bytes enter its public journal.
The caller still owns proving and retention of the prepared artifacts. Promotion
retains the exact availability certificate and attempts every authorized replica;
it requires `q = n - f` bound upload acknowledgements before Prepare. Upload
acknowledgements are transport preflight, not an authenticated quorum; the
independent Prepare QC remains authoritative. Members that hold only provisional
material do not appear in the recovery read, so a read-only resume reports
Prepare pending, not failed, when fewer than three members of a committee answer
and the members that did not refuse admission can still form a quorum (at most
one refuses); active continuation then repeats the journal-bound promotion, to
the members that the audit wait below selects, before any vote. When a leg's
promotion, vote or handoff pass then falls short of
quorum, the call can return a typed refusal observed in that failed pass; it
need not be the refusal that decided the quorum. A leg's initial strict recovery
read with fewer than three bound replies likewise returns an observed refusal,
if there is one, before that leg sends any vote. A later strict confirmation
read can fail the same way after the leg's votes and handoff, and sibling legs
proceed concurrently meanwhile. The two-refusal rule belongs to the read-only
Prepare probe alone: with two refusals and fewer than three bound replies it
returns the preferred refusal.
The prepared operation asks for no Prepare vote until three counted members of
every pending leg's committee report the audit threshold (`Audited` or later).
The operation keeps, per pending leg and only in memory for its current Prepare
round, each member's last definitive answer to this journal's promotion in this
process. An acknowledgement (stored or already stored) binds the member. 409
`private_settlement_conflict` marks it conflicted and ends an earlier binding
until the member acknowledges again. Any other failure changes neither. Every
such answer is applied once its leg's requests have joined, a rehydration's
answer last, whether or not that leg's or another leg's promotion then fails. In
a pass a member is counted when it is bound and, in that pass, either
acknowledged the promotion or reports a status row whose lifecycle is not
terminal. A status row alone never counts: it names no availability certificate.
The binding is exact because a sidecar never replaces a certified record, and it
answers a promotion under another availability certificate with 409
`private_settlement_conflict` and writes nothing.

A first start reads no status. A continuation of the waiting round first reads
every pending leg's status from each member. Three members of one pending
committee that report terminal custody (`Aborted` or `Expired`), bound or not,
end the call with the protocol error `private-settlement committee reported
terminal custody` before any upload and before any Prepare vote request,
whatever the other legs answer. The pass then selects uploads for each pending
leg on its own:

- A leg with fewer than three counted members, which is every leg on a first
  start and in a new process, is promoted to its whole committee under the
  promotion quorum rule, conflicted members included, with the journaled
  certificate and at most one rehydration of each failed member. One call does
  this at most twice per leg; after that the leg waits.
- A leg with three counted members sends one upload, with no rehydration, to
  each member that is neither bound nor conflicted, at most once per member in
  one call: in the first Prepare pass of a call that resumes the round, and
  otherwise in the pass whose status read finds three counted members of every
  pending leg at the threshold. In that first pass of a resuming call, such a
  leg with fewer than three of its counted members at the threshold instead
  sends that one upload, with the journaled certificate, to every member that is
  not counted in the pass: also to a conflicted member and to a bound member
  that reports no row, whatever a status row says about it. If that upload fails
  other than by 409 `private_settlement_conflict` or an admission refusal, the
  member gets at most one rehydration: one availability request with the
  original material and, when that member answers it, one more upload. The
  upload and its rehydration are charged to the member's allowance for the call
  before anything is sent. A matching acknowledgement binds the member again,
  and a repeated 409 leaves it conflicted. A failure there is no failure of the
  pass.
- Otherwise the pass uploads nothing, so a committee whose bound members are
  still being audited receives no upload, however short the poll interval.

After the uploads the terminal check runs again over that pass's
acknowledgements and status rows and takes precedence over a promotion error. A
promotion that fell short of its quorum then ends the call with its own error
(the preferred admission refusal, else the first failure), with every member's
answer already applied. Otherwise the pass asks for Prepare votes when three
counted members of every pending leg report the threshold, a member being judged
by its acknowledgement in that pass, else by its status row; if not, the round
waits. Nothing is journaled for a terminal or promotion error, and the round
keeps, with no failure, the state the workflow engine recorded before the pass
(waiting, for a continuation).

Bound and conflicted members and the per-call upload counts live only in the
operation's memory: a new process or a new round starts with none, every call
starts with fresh counts, and a leg whose Prepare vote collection fails loses
its bound and conflicted members. After the first Prepare pass returns pending,
the caller's `observation_timeout` limits when another pass may start. Between
passes the client sleeps, on the operation's workflow clock, for the lesser of
`PrivateSettlementRunOptions::prepare_audit_poll_interval` (default: the
workflow `poll_interval`) and the remaining window. A pass already in progress
can finish later. If Prepare is still pending when the client observes expiry,
it returns `RoundPending` with the round available to resume. One limit remains:
a bound member that loses its durable record and is then promoted by a competing
coordinator under another certificate still counts while it reports a row. If
that leaves its leg short of three votes, the call ends with that leg's vote
error (the typed phase quorum error, or a typed refusal observed in that pass as
stated above), the leg loses its bound and conflicted members, and the next call
promotes the leg's whole committee again.
The prepared operation's active Commit collection, whose every failed leg fell
short only by members answering the Commit signer's uniform phase rejection,
as voters whose State has not yet applied the Register answer, is collected
again within the caller's `observation_timeout`; step 6 of the lifecycle states
the condition, the bounds and what the call returns when they end the wait.
While Prepare waits for audit, the client may repeat read-only probes, committee
status reads and the bounded uploads stated above within one call. This wait
does not retry a failed Prepare vote collection or a standalone collection.
Recovery to a replica missing the original provisional material is still being
qualified. The new SDK tests use
synthetic outputs with real certificates; genuine localnet integration remains an
acceptance requirement. See [the workflow contract](zk_durable_workflow.md).

A Torii admission refusal carries a typed status and error code. For 503
`private_settlement_overloaded`, 503 `private_settlement_admission_pending` and
429 `private_settlement_account_busy`,
the prepared operation and native wallet allow at most two retries per endpoint
request, with fresh HTTP authentication over the same body. They wait the exact
single `Retry-After` delta when it is one to five seconds and fits the original
request deadline. A 429 `private_settlement_sponsor_quota_exceeded` or 403
`private_settlement_upload_not_admissible` ends that endpoint request immediately.
The bundle carrier route uses ordinary transaction ingress. Once sent, a carrier
retains its journaled identity and any ambiguous admission, even if the HTTP response
contains an overload code. Only the workflow authorizes retransmission.
A committee can still meet quorum through other members. When policy prevents
quorum, the caller receives the policy refusal and retains the original wallet
reservations. The sponsor can explicitly resume after its quota or eligibility changes.

An ordinary `abort(reason, &options)` requires a verified Register. The sponsor
selects `ParticipantRejected`, `AuditUnavailable` or `SidecarUnavailable` and
signs the original manifest and fee intent. A signed Finalize with unknown
outcome excludes an ordinary Abort. A finalized rejection of that exact
Finalize permits an ordinary Abort while the authenticated cursor is below
`h_e`. Once the SDK knows that finality has reached `h_e`, it refuses to sign
an ordinary Abort because the next execution height requires `Expired`.

Run, Abort and Recover share the request's action lease. A call waits for
another call on the same handle. A reopened handle returns a custody Busy
error while another runner holds the lease. Run resumes the durably selected
reason-bound child. Recover observes it and returns its progress. Each
settlement carrier step admits one signed identity. An explicitly authorized
retransmission uses its original bytes. A new child can mint its own first
identity when the sponsor selects an eligible Abort or supersedes an ordinary
Abort with Expired. An ambiguous or rejected submission never grants another
identity for that same step.

For a registered bundle, authenticating global finality through `h_e` permits a
paid Expired Abort, including after an unresolved Finalize or ordinary Abort.
With the original availability-complete manifest and either an unsigned
Register or its authenticated rejection, finality must reach **strictly past**
`h_e` before the sponsor can select Expired. A signed Register of unknown
outcome also permits Expired strictly past `h_e`, where no Finalize can
execute. The durable workflow (`AccountClient::private_settlement` or
`settlement_with_evidence`, which the one-call wallet uses) neither builds nor
signs a Register once its locally authenticated height leaves fewer than the two
inclusion heights admission requires at or before `h_e`. A Register built and
journaled before then and resumed after it is checked again at signing, so it
gains no identity. A stale local height can only under-report; a Register signed
then stays subject to the unknown-outcome rule above. The low-level Register
builder (`build_private_settlement_prepare_registration_request_v1`) has no
finality cursor and applies no height check. Only
successful Abort execution verified under
global finality releases original reservations bound to a round; a never-bound
staged intent refused by one-call preflight can instead be withdrawn locally (see
the one-call withdrawal below). A settled bundle returns
its authenticated settlement. The block-start sweep, a height, a missing receipt
and a rejected carrier leave wallet reservations in place.

Each submitted Register, Finalize, ordinary Abort or Expired Abort is subject
to normal fee admission, including a rejected attempt followed by another
eligible carrier. An Abort creates no private reimbursement.

Native preparation requires the signed retention height to equal the bundle expiry
height plus the authenticated sidecar retention window. A mismatch or arithmetic
overflow fails before preparation requests a wallet opening or reserves an input.

The one-call request names no capsule class, and neither its exact digest nor the
schema-set digest of an expanded World schema family has one in its preimage; the
native request file refuses a class field like any other unknown field. Each
leg's class is the one its governed audit-policy revision fixes, so the legs of one
bundle may carry different classes; there is no default and no automatic upgrade.
Before any wallet call, preparation authenticates for every leg the original
selected cut with its governance digest and epoch, policy digest, limits,
deadlines and public intent. It then takes each leg's restricted policy from a
read-only authorized opening, or from a validated original artifact, binds its
recomputed digest to that leg's proven governance at the selected height,
validates route, epoch and lifecycle, and checks the policy's class against the
governed mask of that cut, for every leg before the private fit of any leg is
inspected. An excluded class is refused with the generic `Binding`, also when only
a later leg is excluded; a policy read may precede that refusal. Checking the
padding class reads the authorized policy; exact sizing may also read the staged
wallet authorization.

Before reserving any leg, fresh preparation sizes each leg lacking a durable
prepared artifact and validates any retained artifact against its original cut. On
the original round lease it verifies each leg's selected context. It reopens a
durable prepared leg against its original verified selected cut, never a successor:
the leg's capsule class must match its original policy, the public revision
when selected, and the mask at that cut. The driver checks all three before
using a cached verification or verifying the proof. It validates the leg and
charges it once, as it is retained, against
the per-artifact and cumulative byte budgets. For every other leg it opens the
governed policy and checks the openings against the selected cut; after every leg
has passed, it asks the wallet, in leg order, for `preflight_authorized`: the
non-witness inspection of the exact original
authorization that reservation would return. Sizing reads the wallet. The file
wallet decrypts, decodes and validates the staged authorization under its custody
lock, with the same terms, opening, original-digest, input-exclusion, signature and
bound-round checks as reservation, and returns that inspection, which includes the
exact canonical Norito length of the audit plaintext. Preflight creates no new
wallet reservation, binds no wallet reservation to a round, generates no proof and
publishes no prepared leg. Taking the wallet lock may recover an interrupted earlier
write. Preparation rewrites only fixed-width memo
digests and commitments, so that length is the one sealed. If any leg does not fit
the class its policy fixes, the call stops before any new reservation, proof or
prepared-leg publication on any leg. Earlier staged exclusions, reservations and
prepared legs survive. Reservation reacquires the custody
lock and repeats its round, terminal and selection checks, so a conflict still
stops that leg. The reserved authorization's inspection must then equal the sized
one, length included, before that leg is proved. Leg preparation checks the fit
again at entry, seals in the class of the authenticated policy and requires the
same canonical length at seal. On a first-pass mask or fit refusal before any round
binding, the journal retains the round identity with no participant, transcript,
custody handle or verdict. The selected context is durable and a preparation
finality checkpoint may also exist. The workflow remains in progress. With the same
staged authorization, resuming the same request records the round as waiting and
repeats the refusal against the original cut. Requesting cancellation can leave
this workflow in the cancelling state indefinitely.

A fit refusal is a local typed error that carries the leg ordinal, the governed
class and the exact count. Only the count's accessor reveals it: Display names the
leg and class, Debug redacts the count, and the error has no codec. The local fit
error maps to the workflow code `ResourceLimitExceeded`. This first-pass refusal
writes no failure code or plaintext byte count to the journal. Transient local
capacity maps to `LocalResourceUnavailable`. Settlement never retries a leg in another class. The
exact plaintext byte count stays local to the authorized wallet caller, although an
observer may infer a refusal from timing or the absence of subsequent requests.

The native one-call command `Abort(reason)` uses the same prepared operation.
For either form of successful Abort, the native wallet validates every original
reservation, then releases all input exclusions and records immutable completion
markers in one publication. After interruption, Recover reauthenticates the
terminal evidence and retries that publication. A repeated reconciliation has
no effect. A consumed reservation can never be released, and a released
reservation can never be consumed for the same intent.

After a first-pass mask or fit refusal before any round binding, the wallet
owner can release the refused intent's staged inputs with
`OneCallPrivateSettlementOperation::withdraw_refused`. Preparation, run,
recovery and Abort never call it, and no error, timeout or height implies it.
After the operation's call lock and call budget it takes the round's proof
lease; once the lease moves into the native worker that calls the wallet, it is
held until that worker exits, even if the caller stops waiting. Under the lease
it rereads the journal, which must show this request's workflow in progress or
cancelling and its round started or waiting, with no transaction, participant,
transcript, custody handle or failure. It authenticates the original cut as
preparation does, reverifies the durable selected context, which it never
fetches or writes, and requires every prepared-artifact slot to be empty and
readable. The wallet then decides under its writer lock, without releasing it,
and requires a record for every ordinal of the intent. If every record is a
never-bound staged original, it reopens all of them and re-establishes the
refusal on that material: it authenticates every opening against its leg's
verified context and every authorization against the terms, intent and ordinal,
recomputes every exact length, checks every leg's class against its cut's mask
before any fit, and takes as the decision the first leg whose class its cut's
mask excludes or, if none is excluded, the first leg that does not fit. If every
leg is admitted and fits, nothing is released; no reported byte count enters the
decision. Otherwise the wallet publishes, in
one atomic step, the release of those input exclusions and a marker on every leg
holding the decision and a disposition digest over the request digest, round,
original contexts, decision and ordered original identities, and only then
returns the receipt. A failed eligibility check preserves custody. If
publication or its acknowledgement is uncertain, reopen the same wallet and
retry this invocation to establish its disposition. If every record is a marker
identical to the one this
invocation recomputes, it returns the same receipt without publishing, which
covers an acknowledgement lost after the publication, also across a restart. Any
other state (a missing, mixed, bound, consumed, aborted, differently withdrawn
or corrupt set) releases nothing, and rows of other intents are untouched. The
receipt carries the round, the cause, the failing leg, the class and the
disposition digest, holds no terms, opening or byte count, and authorizes
nothing. The withdrawal publishes no selected context, prepared leg or journal
event; the bounded finality-checkpoint acquisition and the wallet's cleanup of
an interrupted staging write may still write, even when the withdrawal is
refused. `Withdrawn` maps to the workflow code `BindingMismatch`.

Withdrawal leaves the workflow journal unchanged. An active preparation that
reaches a withdrawn original returns the wallet's Withdrawn error. A cancelling
workflow can remain pending under read-only recovery.

Withdrawal retires this intent across requests in this wallet. Its legs cannot
be staged, opened, sized or reserved again. Reusing a released input requires a
new intent, explicit authorization and independent context validation. Local
withdrawal does not certify that an input is unspent on chain.

The wallet's writer lock orders withdrawal against reservation across requests
that share the intent: a reservation binds its round under that lock before it
hands out an authorization, so if the reservation wins every row is preserved,
and if the withdrawal wins a later reservation finds the marker. This holds
within an intact file wallet and establishes nothing for a copied or rolled-back
wallet directory. `PrivateSettlementWallet::withdraw_refused` is a required
method with no default implementation, and a store that cannot withdraw must
refuse. Its input, `PrivateSettlementWithdrawal`, is the live invocation, which
a caller cannot construct, clone or keep. An implementation reopens every
ordinal of the intent from its own authenticated custody under its own exclusive
lock and obtains a fresh receipt only from `PrivateSettlementWithdrawal::decide`
over that material. It releases only when every ordinal is a never-bound,
never-handed-out staged original, and it publishes the release and a marker
carrying the receipt's redacted parts atomically before it returns that receipt.
On a complete matching marker set read from its own custody it returns the
receipt of `PrivateSettlementWithdrawal::replay` without publishing, and in
every other state it releases nothing. Native and JavaScript clients have no
withdrawal command: the native session's commands (`Prepare`, `Run`,
`Prepared`, `Recover`, `Abort`) include none. A holder using those clients must
use the Rust operation on the same wallet, journal and artifact directories to
withdraw.

Within one phase the requests to the four validators of a leg's committee
overlap, and up to four legs overlap, so at most sixteen requests are in flight.
Every started request and leg joins before any response is used, and responses
are read in roster order and leg order for certificate selection. When a joined
window cannot progress, an upload policy refusal takes precedence over a sponsor
quota refusal, and either takes precedence over temporary overload. On a failure path a later
validator or a later leg of the same window may already have been asked. Every
worker runs in the calling thread's Tokio runtime context, if it has one, so the
SDK's blocking-call guard refuses exactly the requests it would refuse on the
calling thread.

## Protocol state machine

The durable lifecycle is:

```text
Collecting -> Audited -> Prepared -> CommitCertified -> Finalized
     |           |          |               |
     +-----------+----------+---------------+-> Aborted / Expired
```

1. The client creates the proof and encrypted capsule locally, uploads exact
   provisional material to all four validators, and obtains a canonical exact
   3-of-4 availability certificate. A certified sidecar is fsynced before the
   provisional file is removed.
2. An authorized auditor fetches and decrypts its capsule, recomputes all
   bindings, applies local policy, and submits a signed approval.
3. Every committee validator independently verifies the proof, approvals,
   retained anchor inside the window of the current governed pool head,
   nullifier/output uniqueness, expiry, fixed shape,
   and durable availability. It fsyncs the verified delta and reservations
   before returning its Prepare vote. The gates that read only public state and
   the leg's own bytes run first. Validators look up the leg's two nullifiers
   and three output commitments by key, plus the funding commitment for an
   account leg. An unretained or out-of-window anchor, a spent nullifier or
   an existing output fails these checks before proof verification.
   For an ordinary leg, Prepare checks the complete certified manifest.
   The validator can reuse its own positive in-memory admission verdict only
   for the same proof intent, statement, proof bytes, genesis hash and
   current height. Admission and Prepare use the same native intent verifier.
   On a miss, including after eviction, restart or a height change, Prepare
   runs the full verifier. The record on disk alone proves no verification.
   Each replay repeats the live checks and requires proof verification on
   the same terms. A conflict with another leg's local
   reservations is found only when the verified leg is staged, after proof
   verification. A native verifier that stops on a local resource limit, such
   as a failed allocation, or on a local invariant or profile fault has not
   judged the leg: the vote route answers as the share route does, 503
   `private_settlement_overloaded` with `Retry-After: 1` or 503
   `private_settlement_service_unavailable`. It signs no vote and stages
   nothing. No verdict is stored for this stop. A later admissible request
   that reaches the verifier can run it again. Because the verifier runs after
   the public-state validation gates, these two answers reveal to the
   authenticated sponsor no more than that its request passed them; the same
   codes also come from permit shedding and worker failures, so a code alone
   does not show that the verifier ran. Every other failure of these checks
   answers the uniform 400 `private_settlement_phase_rejected`; that includes
   a local persistence failure while the leg is read or staged, which this
   release does not separate from a refusal. This is a stated limit: the SDK
   does not resend that 400, skips that member for the pass, keeps the
   sponsor's records and reservations, and can still complete with three
   other eligible members; if a second member is also unavailable, the pass
   falls short of quorum even though the leg is valid.
4. The coordinator selects the canonical lowest exact three valid votes and
   hands the resulting Prepare QC to every successfully staged responder;
   three exact acknowledgements from distinct configured members complete the
   handoff. An acknowledgement is unsigned public status with no responder
   signature and no digest of the stored QC. A member that already retains a
   quorum-equivalent QC (same phase body and authority-catalog index) keeps it
   and acknowledges, so its signer bitmap and aggregate signature may differ
   from the submitted QC. Given authenticated distinct roster peers, at most one
   Byzantine member and functioning honest storage, three acknowledgements imply
   that at least two honest responders retained a valid certificate for the
   same phase body and authority-catalog index at handoff; without
   authenticated channels they are only the coordinator's observation. The QC
   is valid because of its three member signatures, not because of the
   acknowledgements.
   Once every leg has a Prepare QC, the complete Prepare barrier is immutable.
5. The sponsor submits that complete barrier in one exact
   `RegisterAtomicPrivateSettlementPrepareV1` control carrier through the
   ordinary bounded public-fee path. Global consensus atomically installs one
   bundle row plus opaque nullifier, output, and recipient resource rows in
   WSV, after the anchor and capacity gates of
   [anchored spends](#anchored-spends-and-deferred-append). Certified-body-equivalent barrier retries are
   WSV-write-idempotent even when valid signer subsets differ (each accepted
   transaction remains subject to ordinary fee admission); substituted,
   conflicting, terminal, or expired barriers fail closed. Registration must
   finalize strictly before expiry so at least one successor height remains for
   the financial carrier. The Rust
   `register_private_settlement_prepare_and_wait_v1` coordinator API waits for
   the exact signed transaction to reach global, state-resolved `Applied`
   finality; block-height advancement or cache-only status is not sufficient.
   A wait that ends without a final answer returns
   `TransactionDispatchOutcomeUnknownError` with the transaction hash. The
   sponsor then reconciles that transaction: a second call signs a new one,
   which pays its own fee.
   Registration and finalization are two separately admitted ordinary
   transactions, so an enabled fee schedule may charge both. The designated
   reimbursement leg's private amount and terms commitment binds the exact
   public fee intent and the V1 constant of two successful fee-bearing
   carriers, and local auditor policy must accept the agreed aggregate
   sponsorship cost in that leg's CBDC. V1 does not introduce a fee-free
   control transaction or silently infer a second reimbursement. Without a submitted carrier the sponsor pays no
   settlement-carrier fee. A never-registered bundle can incur the Expired Abort
   fee alone, or fees for a rejected Register and its Expired close-out. For a
   registered bundle the sponsor can pay for Register, a subsequently rejected
   Finalize or ordinary Abort, and a later eligible Abort. Each attempted carrier
   follows normal fee admission. Only settlement creates private reimbursement.
6. Every validator verifies that the barrier's certified-body identity and its
   complete replicated WSV lock set are live before voting Commit. The canonical
   Commit QC binds the exact complete-bundle digest and is handed to every
   successful responder; three exact acknowledgements complete the handoff,
   with the limits stated in step 4: under its assumptions they show that at
   least two honest responders retained an equivalent Commit QC, not
   necessarily the submitted encoding. Commit certification does not mutate
   WSV.
   Every SDK Commit call that takes a separately supplied committee authority
   first requires it to equal the authority the barrier's catalog assigns to the
   leg and otherwise sends no request: another valid roster for the same route
   must neither receive the registered Prepare QC nor certify a Commit QC.
   Statements here about individual members assume that the caller supplies
   the four endpoints in authenticated roster order; the SDK checks only that
   they are valid and distinct. A member votes Commit only with its own durable
   Prepare QC. Before collecting
   Commit votes, both SDK Commit collectors, the fresh one and the restart-safe
   one, read the leg's committee in one logical pass (one read per member, apart
   from request retries) and attempt to hand the registered barrier's Prepare QC
   for the leg to every valid answering member that reports none, such as a
   staged member whose Prepare handoff was lost. Their read thresholds differ.
   The fresh collector sets none: after a failed or inconclusive read it still
   asks every member for a vote. The restart-safe collector first requires three
   valid bound replies, and it returns a Commit QC that three members already
   report without repair or votes. The repair adds no acknowledgement threshold.
   Neither collector reports an individual member's failed repair, and the fresh
   collector does not report a member's failed read. A local worker that cannot
   be created or joined is still returned as an error, and a restart-safe read
   with fewer than three valid bound replies fails, with a typed admission
   refusal observed from a member when there is one. A failed read or repair of
   one member does not by itself exclude that member: one that already
   holds its Prepare QC may still vote, although holding it does not guarantee
   a vote, and a lost acknowledgement can follow a successful write. A successful
   repair restores only that one prerequisite, subject to the member's current
   eligibility and every other check, and makes no Prepare vote. Forming a
   Commit QC still takes three exact roster-aligned votes, and completing the
   handoff takes three exact acknowledgements, with or without a repair. Past
   the Prepare deadline and until the Commit deadline, Torii accepts a Prepare
   QC only as this repair: it must be quorum-equivalent to the leg's certificate
   in the live registered barrier at the authenticated height, and the member's
   store still requires its own staged record, the expected body, a valid
   aggregate signature, a height at most the expiry and no conflicting
   certificate. The repair creates no vote.
   A voter checks the registered lock set in its own State at its own
   authoritative height, so the sponsor's verified `Applied` Register does not
   mean that every voter's State has applied it yet. The Commit signer of a
   voter that has not refuses the vote with the uniform `400
   private_settlement_phase_rejected`. The signer gives that answer for every
   failed phase check, and the route gives it for a malformed barrier and past
   that member's Commit deadline. Earlier gates of the route keep their own
   answers, including 403, 404, 429 and 503. Two voters refusing with the
   uniform answer in one committee leave fewer than three votes. The prepared
   SDK operation, and the one-call wallet that runs it, therefore repeat their
   active Commit collection when every leg that failed in it fell short of three
   verified votes only by members that gave the uniform answer: that leg's
   verified votes plus those members reach three, no failed leg returned a typed
   admission refusal or any other error, and no leg worker failed to start or
   panicked. The rule is applied to every failed leg and every leg worker of the
   joined collection before the leg fan-out selects the one error it returns, so
   a later leg worker's failure prevents the repeat even when an earlier leg's
   qualifying shortfall is returned. Among returned leg results that error is
   chosen by the fan-out's precedence: a known admission policy refusal, then an
   ordinary failure before a transient admission refusal, and otherwise the
   first failed leg in leg order. A leg worker that could not start or panicked
   returns no result: beside a policy refusal it takes precedence, beside a
   transient refusal it ranks as an ordinary failure, and otherwise it ranks in
   leg order. A read-only probe, the standalone collectors and the direct bundle
   call make one collection, subject to their per-request admission retries.
   Before each repeat the operation waits one `poll_interval` of the caller's
   `WorkflowRunOptions`. A repeat reuses every leg already verified for the
   round and reads every other leg under the wallet recovery rule below (three
   valid bound replies and one verified Commit QC) before it repairs, votes or
   hands off. A QC that another authorized coordinator left with one or two
   members therefore completes the leg after the leg's voting has closed. No
   repeat starts later than `observation_timeout` after the call's first active
   collection started, but the last collection can finish after the deadline
   for starting repeats. A call repeats at most 64 times; with the default 30 s
   and 500 ms at most 60 repeats start. After each wait and before the repeat,
   the operation stops once its locally authenticated height leaves no Finalize
   inclusion height (`height + 1 > expiry`). The height check fetches no new
   proof: it loads the local finality checkpoints and can verify their pinned
   execution evidence. Its height can trail the network's, which can allow work
   after actual expiry but never stops a wait early. A local failure of the
   check, such as a held lease, an unavailable worker, a corrupt checkpoint or a
   failed binding verification, ends Commit collection with the local error and
   sends no further Commit request. Normal terminal observation still runs. The
   uniform answer names no cause, so a member that refuses for good, for example
   past its own Commit deadline, is asked again until the same
   bounds end the wait. Unless the call independently verifies a terminal
   outcome, it then returns the last collection's selected error, the typed
   `PrivateSettlementPhaseQuorumError`, whose `phase_rejected_roster_indices`
   names the refusing roster positions; a collection that fails otherwise ends
   the wait with its own error. The failed collection journals no failure or new
   intent, though earlier steps of the same call may have journaled progress. No
   Abort is sent, and a later call resumes the journaled Commit round with a
   read-only probe before its active collection. A refusal is never counted as a
   vote, and the voter's check is unchanged. Signing a repeated Commit vote
   reads the voter's restricted journal and does not mutate its WSV; a repeated
   repair hands the same registered Prepare QC to a member that reported none.
   A uniform answer does not prove registration lag. A Commit vote 404 from the
   route's configuration check, for example when the State height changes during
   it, cannot justify a repeat; a qualifying collection may ask that member
   again. A Prepare vote shortfall is never repeated: there is no full
   Prepare-pass retry. No real-network run has established that the default
   budget lets a lagging voter catch up.
7. The sponsor signs and submits one carrier containing exactly one
   `FinalizeAtomicPrivateSettlementV1` instruction. The carrier binds the
   sponsor and exact public fee intent and carries the complete certified
   bundle. Coordinator and WSV preflight measure the complete boxed
   finalization instruction, including its registered instruction framing.
   Torii admission and the core transaction-scoped carrier binding additionally
   measure the exact canonical sponsor-signed transaction--including authority,
   metadata, fee intent, and signature--against the fixed continuation allowance
   reserved at Register. A later tighter admission cap cannot revoke that original
   allowance. Consensus-assigned `finalized_height` is not signed carrier
   material. Torii rejects already stale ingress and requires room for at least
   the next block within the manifest expiry window. Before finalization, the
   same sponsor may instead submit one
   `AbortAtomicPrivateSettlementV1` carrier that binds the complete public
   manifest and a stable public reason class; it never carries a delta or
   confidential sidecar material.
8. Global receipt planning verifies every authority/QC/delta, the registered
   certified-body identity and exact resource rows, and every current
   WSV invariant. Only after all fallible checks succeed are all pool heads
   (each leg's outputs appended to the head current at that transaction),
   root provenance entries, nullifiers, encrypted outputs, replay receipt, and
   public receipt inserted and the complete replicated lock set removed in one
   overlay. Dropping or rejecting the transaction leaves the parent state
   byte-identical.
9. Local stores reconcile the immutable public receipt or abort marker after
   finality and on restart. Only then do they mark the sidecar terminal and
   release its staged reservations.

An exact still-live signed carrier retry is acknowledged by Torii after fresh
ingress authentication and bounded authentication of the original complete native
execution. The membership hash alone is insufficient: the authorization proof and
entire entrypoint must match the original carrier. Acknowledgment neither queues
the carrier nor charges another fee or repeats its effects. Unavailable or changed
history fails closed. A newly signed intent remains a new transaction subject to
current fees and the WSV replay rules.
This acknowledgment does not waive instruction-specific current admission policy:
for example, threshold-key lifecycle certificates still require their exact next-height slot.

When participant transactions travel on a lane, the lane only certifies their
admission; the global block that merges the lane block executes them against
the world state in its one canonical order
([`sumeragi_lanes.md`](sumeragi_lanes.md)). Sumeragi persists its safety record before
sending the corresponding consensus message. A participant signing Prepare
verifies its committee and leg against one committed State view and durably
stages the leg and its reservations before signing. Commit signing checks the
registered global lock set and the participant's durable Prepare certificate.

The complete prepared-bundle digest commits to every certified Prepare body and
authority-catalog index, but normalizes away the signer bitmap and aggregate
signature. Every exact three-of-four subset over the same body is therefore
quorum-equivalent: a coordinator restart cannot fork Commit digests merely
because a different honest validator is unavailable. Certificate cryptography
is still verified independently before the normalized digest is accepted.
Participant nodes expose a sponsor-authenticated, leg-scoped recovery read for
their locally durable Prepare and Commit QCs. The restart-safe recover-or-certify
methods read every committee member and require three bound replies; they
canonically select any recovered equivalent QC. When fewer than three members
report it, a pass that succeeds collects votes, re-fans the QC out and reads
again to confirm that the certified body remains durably recoverable; a vote,
handoff or confirming read that falls short ends the call with its error. A
public recovery read alone sends no handoff, and the fresh Prepare collector
returns on three exact handoff acknowledgements without a follow-up read. A
recovery report is one endpoint's observation under the authenticated roster
mapping, not an independent proof of durable storage.
A genuine Prepare QC proves certification, not custody: Commit needs three
members that each hold it, so the restart-safe completion test for Prepare is
three distinct members reporting an equivalent QC. A leg that three members
already report is complete: the restart-safe collector returns its QC from the
recovery read without new votes. A read-only resume reports a QC held by fewer
members as pending, or returns a typed refusal under the two-refusal rule above.
Active continuation reads such a leg again and promotes it only if it is still
pending on that read; when three members now report the QC it skips promotion
and votes. Otherwise, subject to the audit wait above, it sends the leg's
journal-bound promotion to the members that wait selects, and runs the
restart-safe collector only once that wait allows a vote; the collector's own
read may by then find three holders and return their QC without votes. If not, a
pass that succeeds collects three votes and hands out the QC
that read recovered, if any, and otherwise a new equivalent aggregate of those
votes; a vote, handoff or confirming read that falls short ends the call with
its error.
In the wallet, Commit is complete for a leg once three members return bound
answers and one of them reports a valid Commit QC; that QC is the leg's Finalize
evidence. The standalone restart-safe Commit collector, and the restart-safe
bundle call that delegates each leg to it, return a QC without repair, vote or
handoff only when three members report it. With one or two reports, and only
after their initial read reached three bound answers, they request votes and,
when the vote pass succeeds, redistribute. Once that leg's Commit window has
closed the vote pass fails, so a direct bundle call can fail where the wallet's
continuation succeeds.
The wallet repeats its active Commit collection, within the bounds of step 6,
when the members that answered the uniform phase rejection could close the
shortfall of every leg that failed in it. Each repeat reads every leg it has not
kept under the rule above, so a QC that one or two members report completes the
leg without votes. The standalone collectors and the direct bundle call make one
pass and return its error.
The wallet keeps, in memory, the certificate of every leg that it accepted as
complete for the current round of Prepare or Commit (one or two valid holder
reports of a Prepare QC do not complete a leg), bound to that round's identity
and start ordinal, the exact statement the certificate signs and the bundle's
leg count. Each leg is kept as soon as its own collector accepts it, so a
sibling's failure in the same call does not discard it. Keeping it leaves the
leg fan-out's joined-window rule (`leg_fanout.rs`) unchanged: a window with a
failed or pending leg returns one selected result, so an earlier pending leg can
decide it before a later leg's ordinary failure, at most one failure is
returned, and no later window starts; the outer `run` or `abort` call still
returns, in place of that error, a terminal outcome it authenticates once the
workflow stops. Every later probe and retry of the round reuses the kept legs
without reading them again: the active continuation within one call, a later
public call on the same live operation, and each public call of the same live
one-call wallet operation that reaches a prepared settlement phase (`run`,
`abort`, and a `recover` past preparation), each of which opens the prepared
operation anew; `id`, `prepare` and `prepared_request` open none. Each reuse
first checks the kept certificate again against the leg's exact statement,
inside that leg's own task, so it is not ordered before a sibling's read. The
other legs are read again, window by window, and only those still pending are
promoted and certified. A closed window on a kept leg therefore cannot block a
sibling, even when a member that reported the leg omits it later. A different
round binding replaces the kept legs, and they are discarded when the driver
next loads a journal that records the phase complete or another current round;
at most one certificate is held per leg and round phase. The journal has no
place for partial certificates, so only the live process holds them: a process
stop, or a new operation opened over the same request without the same evidence,
loses them, and that new owner must obtain again from the committees any
evidence the journal has not checkpointed. Its probe reads the legs window by
window and can stop at an earlier pending or failed leg before later legs are
read. If a member whose report completed a leg then withholds it (the third
Prepare report, or the only Commit QC report) and no other member reports an
equivalent certificate, that leg is pending again for the new owner and, with
its window closed, cannot be certified again. The wallet may then stay pending
until another holder reports an equivalent certificate, a peer coordinator
finalizes, or the bundle expires. This residual affects liveness only: no
certificate is used without verification, and the Expired Abort described above
and the block-start expiry described below remain available and safe, subject to
their own finality and admission conditions.
The finalized carrier and receipt still retain the exact certificate bytes the
sponsor presented; an authenticated coordinator transcript is the evidence for
historical signer-subset collection when a deployment requires that provenance.

Height-based block-start expiry removes expired replicated WSV lock sets;
expiry reconciliation or an authoritative abort also releases local staged
locks without applying any leg. Exact terminal replay, conflicting replay, finalized-after-abort,
abort-after-finalized, or expired finalization is rejected deterministically
without changing any root, nullifier, output, receipt, or terminal marker.

## Torii interfaces

The canonical route catalog is
`crates/iroha_torii_shared/src/route_catalog/private_settlement.rs`.

| Route | Principal | Result |
|---|---|---|
| `POST /v1/nexus/private-settlements/legs` | canonical account signature | encrypted leg upload |
| `POST .../legs/availability-shares` | canonical account signature | one validator availability share |
| `POST .../phases/prepare-votes` | canonical account signature | one independently verified Prepare vote |
| `POST .../phases/commit-votes` | canonical account signature | one complete-barrier Commit vote |
| `POST .../phases/certificates` | canonical account signature | persist exact Prepare/Commit QC |
| `GET .../legs/{payload_digest}/phase-certificates` | canonical sponsor signature | locally durable Prepare/Commit QCs for recovery |
| `GET .../legs/{payload_digest}/status` | canonical account signature | redacted leg lifecycle |
| `GET .../legs/{payload_digest}/committee-proof` | identity-bound exact validator | proof, approvals, opaque delta |
| `POST .../legs/{payload_digest}/retained-proof` | identity-bound exact validator plus the final manifest and certificate | share-covered proof and opaque delta, promoted or not |
| `POST .../legs/{payload_digest}/audit-capsule` | identity-bound governed auditor plus exact governed-policy body | padded encrypted capsule plus historical/access-policy bindings |
| `POST .../legs/{payload_digest}/retained-capsule` | identity-bound governed auditor plus the final manifest, certificate and governed-policy body | share-covered padded encrypted capsule, promoted or not |
| `POST .../legs/{payload_digest}/audit-approvals` | identity-bound governed auditor | record approval |
| `POST /v1/nexus/private-settlements/bundles` | canonical sponsor signature | submit exact Prepare-lock registration, finalization, or abort carrier |
| `GET .../bundles/{bundle_id}` | public | redacted bundle status |
| `GET .../bundles/{bundle_id}/receipt` | public | finalized receipt, abort marker, or `Pending { bundle_id }` |

Receipt polling reads the active service configuration and public terminal records
from one committed WSV view. Finalized receipts take precedence over abort markers;
otherwise the response is HTTP 200 `Pending { bundle_id }`. Pending means only that
this node has no public terminal record for the identifier. It does not establish
that the bundle is known, accepted, or locally stored, and carries no lifecycle.
Malformed identifiers and unavailable/inactive service configuration remain errors.
Receipt polling never reads encrypted sidecars. The separate bundle-status route
aggregates the node's validated local ordinal subset; advanced all-leg lifecycle
states still require every manifest leg to be present locally.

**Request admission.** Every route in the table except carrier submission runs
its admitted handler jobs on Tokio's blocking pool through
`spawn_blocking_recoverable`: the handler's cryptography, sidecar reads and
writes, and the encoding of proof-sized responses. So does the
committed-state request policy of the share, leg-upload, vote and certificate
routes. Work before admission does not run there (listed below). Before such
a job starts, Torii takes a permit
from one of three node-local pools. Each pool has `max_inflight_requests`
permits:
- canonical-account routes;
- identity-bound routes (committee proof and the two auditor routes);
- the unauthenticated bundle-status and receipt routes.

One canonical account may hold at most `max_inflight_requests_per_account`
permits of its pool. The permit moves into the worker and is released when
the job ends, including when the client disconnects. A caller that
disconnected receives nothing, although its job still holds the permit until
it ends.

A request that finds no permit is shed with `Retry-After: 1`:
- 503 `private_settlement_overloaded` when the pool is full;
- 429 `private_settlement_account_busy` when the account is at its cap.

No request waits for a permit. A worker panic or cancellation answers 503
`private_settlement_service_unavailable`. The share route gives the same 503
`private_settlement_overloaded` answer and hint when its native proof
verifier stops on a local resource limit (step 4 of
`admit_private_settlement_provisional_upload_v1`), and so does the
Prepare-vote route (step 3 of "Protocol state machine"), so the SDK retries it
as it retries a shed request. Neither route remembers a verifier stop. A
verifier fault, like a worker failure, answers 503
`private_settlement_service_unavailable`, which the SDK does not resend; a
later new request is eligible.

The permits bound admitted jobs, not all work a request causes. Before a
permit is taken:
- the transport, the authentication middleware and the body extractor run,
  including signature verification and the JSON decoding of the bounded body;
- handlers sample the committed height and run checks that need no
  committed-state policy: the sponsor match, digest parsing, the share and
  upload routes' committee-membership check, the Commit-vote route's barrier
  shape check, and on the authenticated read routes the active-configuration
  check.

Admitted jobs of all three pools share Tokio's blocking pool and the store
mutex. A permit therefore isolates how many jobs each class runs, not their
latency: a long store operation in one class delays store access in the
others. Store reads under the mutex are kept short where the index allows it.
A committee-proof read refuses a key outside the leg's four validators from
the in-memory index before reading the record, and sponsor certificate
recovery refuses an account other than the indexed sponsor the same way.
Bundle status reads only that bundle's local legs, found by a range of the
leg index, and validates each of them. A read the index admits still reads
and validates a full record under the mutex: the index decides which requests
read a record, and does not bound store latency.

The share, leg-upload, Prepare-vote, Commit-vote and certificate routes admit
two jobs in sequence: the request policy (with the phase deadline on the vote
and certificate routes) before test-network route control, then the signing
or promotion job after it. A request held by route control
therefore holds no permit, and the second admission can still shed it.

Bodies are bounded before they are buffered:
- Canonical-account authentication reads at most 12 MiB
  (`PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1`) for upload, share, vote,
  certificate and carrier bodies, and 0 bytes for authenticated `GET`s. It
  answers 413 `request_payload_too_large` above that.
- The identity-bound routes give their signature middleware
  (`enforce_identity_bound_signature`) an outer limit, applied while it reads
  the body and before any signature work: 12 MiB for the retained-leg, auditor
  capsule and approval `POST`s, and 0 bytes for the committee-proof `GET` and the
  test-network state-commitment `GET`. The limit never exceeds the
  operator-wide `max_body_bytes`. A longer body, chunked or not, is refused as
  soon as the read passes the limit with 413
  `operator_signature_body_too_large`, the code the middleware already used
  for the operator-wide limit. The auditor routes keep the 12 MiB extractor
  limit behind it.

All restricted and authenticated settlement responses advertise private
`no-store` behavior. The ordinary leg-status response exposes lifecycle and
public route/timing fields only; audit approval counts and the governed
threshold remain restricted committee/auditor material. Handlers return
bounded stable error classes rather than echoing identifiers, plaintext,
parser detail, or policy internals. SDKs retain a server reject-code header only
when it matches the bounded public grammar `[A-Za-z0-9_.:-]{1,128}`. Response
decode and validation failures discard parser causes as well as body text, so
cause-aware logging cannot recover attacker-controlled field names or response
documents.
Carrier admission returns only the bundle identifier, observed admission
height, and signed carrier hash. It does not claim that a queued abort is
already durable; the public status and receipt routes are the authoritative
terminal projection. Every SDK requires both identifiers to be canonical,
checksummed Norito `Hash` JSON literals and the height to be an unsigned
64-bit integer; missing, additional, mistyped, non-canonical, or overflowed
fields fail closed before the response reaches application code.
Success status is part of the exact V1 contract: carrier admission requires
HTTP `202`, while every other private-settlement operation requires HTTP `200`.
SDKs reject an alternate successful `2xx` code before accepting its body and
do not echo that unexpected response body through client errors.

Restricted response acceptance is a native cryptographic boundary, not a
schema-only SDK check. Rust performs the authoritative validation directly;
Python, JavaScript, Kotlin/JVM, mirrored Java Android, and Swift call the same
Rust rules through their shipping native bridge. Committee-proof verification
binds the exact response bytes to the configured network and requested payload
digest and validates the complete authority roster, proofs of possession,
signatures, proof statement, opaque delta, approvals, availability, and
lifecycle. Auditor-capsule verification additionally binds the exact governed
auditor signing key, while approval acknowledgement verification also binds the
exact request bytes sent by the client and verifies the local approval
signature. Missing bridge symbols, an ABI mismatch, or any native rejection
fails closed with a fixed redacted error; restricted HTTP dispatch does not
begin until bridge availability is established. Public redacted status and
receipt queries do not depend on access to restricted verification material.

## Committed validity policy and local capacity

The typed `PrivateSettlementPolicyV1` under custom parameter
`private_settlement_policy_v1` owns private-payment admission limits in the
existing `World.parameters` cell. It holds current limits, at most one pending
update and an optional captured protocol-closure drain. Its canonical Norito JSON
payload is bounded to 4096 bytes. Authenticated absence means the immutable native
V1 baseline; a malformed, noncanonical or invalid present value never selects that
baseline. Local codec refusal preserves retry custody. Bootstrap and replay do
not create a missing parameter.

`PrivateSettlementValidityLimitsV1` binds participant count, original
context-to-expiry span, three phase durations, the mask of permitted capsule
padding classes (`capsule_padding_classes`: bit 0 `KiB4`, bit 1 `KiB16`, bit 2
`KiB64`, bit 3 `KiB256`; at least one bit, no other bit), proof and complete
canonical capsule bytes, canonical signed carrier bytes,
the sidecar retention window and minimum auditor threshold. The mask does not
choose a class: each audit-policy revision fixes its own. The mask restricts in
which classes fresh material is admitted. Share and upload admission and the
pre-write recheck compare the class that the authenticated policy body fixes with
the current limits at their committed view, where a committed policy parameter
that does not decode admits nothing, and wallet preparation compares it with the
mask of the original selected cut. Class membership uses the currently effective
mask. Pending effective heights still bound admission.
The public padding addition also enforces this mask on activation and rotation
writes as described above. The selected-context
proof authenticates the complete Parameters cell before extracting the extension,
and the native protocol's exact optional policy row or its absence in the same
World cut. Neither node configuration nor a caller-supplied policy grants native
admission. The proof profile, audit schema and policy version are fixed V1 values.

Governed `SetParameter` schedules a successor without replacing current limits or
an outstanding update. At ordinary height `H >= 2`, a changed policy activates at
`E > H + current.max_expiry_blocks`, using checked arithmetic. New admission must
have original expiry strictly below every pending private-policy or native
relation-closing deadline. Scheduling a generic native-policy closure while the
extension exists or staged locks remain atomically captures its protocol
identifier, scheduled and effective heights, canonical successor-limit hash and
original private expiry span in this extension. Subsequent private-policy changes
cannot shorten that drain. With neither extension nor staged locks, a valid
closure updates only its original protocol-policy row; it does not insert a
parameter or require a missing capture. Its pending effective height still
exclusively bounds new admission. Block-start processing validates linkage for
present extensions, applies due limits and clears completed captures in the same
overlay. Snapshot restoration checks both current and predecessor policy state.
No policy-history archive is introduced.

A successor mask that excludes a class drains like any other limit change. Up
to `E - 1` fresh material in that class is admitted under the current mask.
Fresh admission requires original expiry below `E`. Retention, authorized
historical access and cleanup can continue past `E`. From `E` an audit-policy
revision in that class stays recorded and active, but a check whose last
committed view is at or after `E` admits no fresh material in that class, and
governance may rotate the pool to a permitted class. Registered recovery, exact
replay, terminal and
expired cleanup, and retained access continue under their existing rules, and
retained capsules keep their original class: no mask or class is applied
retroactively to bytes sealed earlier. Committee Prepare checks the capsule's
class against the leg's authenticated policy and any selected public revision.

The original general privacy-policy layouts remain unchanged, and moving the
protocol-policy key into Model preserves its sole nominal wire identity,
`iroha_core::privacy_state::PrivacyProtocolPolicyKeyV1`. The genesis-signed SORA
Nexus policy keeps its original private-settlement field order and frozen V1
baseline values, including fixed sidecar capacity slots. Those signing slots are
independent of both this governed extension and current node-local capacity;
they do not reconstruct arbitrary historical configurations. See
[`first_release_history_cutover.md`](first_release_history_cutover.md) for the
unchanged-fixture replay qualification contract.

Signed genesis may initialize this policy with a strictly future activation,
including `E = 2`. No prior monetary obligation exists at genesis: the canonical
Core carrier boundary rejects Register, Finalize and Abort at height one. This
exception does not waive any height-two-or-later drain. No pool activation or
rotation can run in the genesis block either (see governed pool activation).
Pool setup otherwise retains its existing independent authorization rules.

Audit-policy bodies and digests produced before the mandatory `capsule_padding`
field carry no class. Rolling this format onto an existing network is not
covered by this specification's checks: durable certified and provisional
records embed the old policy or material, signed retention can outlast expiry,
and an old policy digest cannot authenticate a newly filled body. Before such a
rollout, establish that no private-settlement material
or pending work exists under the old policy format, or complete or drain it with
the original software while honoring retention, historical audit and wallet
recovery, and rotate the affected policies under governance before fresh use.
The same inventory, retention and recovery checks apply to material produced
under an earlier APZ1 proof-profile digest. A historical class is never
inferred and no obligation is discarded. If continuity
cannot be established, the rollout is withheld. The public padding addition
does not migrate populated pools or rewrite retained material.

Policy validation checks every permitted capsule padding class against a
conservative complete-capsule envelope for `min_auditor_approvals` auditors.
The sealer wraps the DEK for the policy's whole roster, which can be larger, so
SDK material admission and Torii compare the actual canonical capsule with the
applicable byte ceiling. Actual capsule
bounds count canonical `PrivateSettlementAuditCapsuleV1` bytes, including AAD,
nonce, ciphertext, vector framing, auditor identifiers and every wrapped-DEK row.
The selected context refuses an audit opening below the governed threshold; SDK
preparation and Torii also enforce actual proof/capsule size and signed retention.

`max_carrier_bytes` counts the complete canonical `SignedTransaction` frame,
including original sponsor identity and roster, metadata, fee intent, instruction
framing and signatures. Register reserves the larger of its own frame and the
conservative complete Finalize/Abort envelope derived from its original manifest,
account and fee context. Each projection already includes the authority, witness
and primary signature. It reserves another 16 × 11,884 bytes for future signers
using the same ML-DSA-87 allowance as the committed privacy-action check. The
privacy submission's fixed framing applies only to that submission. The sole
canonical writer counts the frame with one V1 wire-to-frame conversion. Execution
recomputes the manifest and carrier digests. The manifest digests are streamed and
need no frame buffer. If this node's encode-work allowance runs out while the carrier
executes, the attempt is deferred and no rejection is committed.
The SDK Register, Finalize and
Abort builders and the durable workflow signer apply the same frame rule, with
Register's reservation, to the actual signed bytes, after the signer returns them
and before they return or journal a signed carrier; a refusal there leaves no
identity. The low-level Finalize and Abort builders take the caller's local
allowance, not the governed Register limit, and hold the carrier to the fixed
cleanup frame within it. The bundle submit call sends the carrier it is given
without this check. The durable workflow keeps the
caller's local allowance separate from the governed Register limit. Its phase
limit is the smaller of the two for Register, and the fixed cleanup frame within
the allowance for Finalize and Abort. When it builds a payload, and again before
signing and before dispatch, it compares the canonical instruction encoding with
the phase limit. After the signer returns, and again before dispatch, it compares
the canonical signed frame with the phase limit and, for Register only, also the
reserved Finalize/Abort continuation; the reservation is not checked before
signing. A small governed Register limit therefore cannot refuse the Expired
Abort of a never-registered bundle. Native preparation supplies both limits. Native carriers allow at most sixteen
actual signers, while retaining the complete original nonsigning account roster.
Current signature authentication and revocation still apply. While the same
authenticated World cut contains staged private-settlement locks, generic
resource updates must preserve the fixed 4 MiB complete continuation frame,
sixteen signer slots and the existing block reserve. The dedicated Torii route
and the shared transaction queue each check the generic limits and the Register
reservation against one committed view. This also covers ordinary signed
submissions that skip the dedicated route. Even a single-key Register requires
the full cleanup allowance. Torii and Core use the same committed policy reader
and count the same complete signed frame. If the node lacks resources to read
the policy or size the continuation, Torii returns HTTP 503 with `Retry-After`
before queuing the Register. The sponsor can retry the same signed transaction.
Finalize and Abort retain the fixed cleanup frame when the limit for new
registrations falls. Final-candidate validation sees
newly registered locks before publication. Snapshot checks use the matching
current or predecessor cut. With no such obligations and no explicit extension,
the immutable baseline does not impose new generic transaction/signature floors
on an existing history. An explicit extension separately requires its current
and scheduled carrier caps to fit the generic transaction cap, even when no locks
remain.

Finalize and Abort consume their exact original registered obligation and native
evidence after a later admission policy takes effect. They do not pass through
fresh current count/byte admission. A terminal status or receipt remains readable
after admission closes. These rules do not treat expiry, a rejected carrier,
local capacity refusal or an absent response as an authenticated business abort.

`[nexus.atomic_private_settlement]` contains only node-local resource bounds.
They are excluded from consensus policy identity:

| Key | Default | Bounds |
|---|---|---|
| `sidecar_max_records` | 256 | 1–4,096 |
| `sidecar_max_total_bytes` | 3 GiB | 1 byte to 48 GiB |
| `sidecar_max_unbound_records_per_sponsor` | 32, or `sidecar_max_records` when that is lower and this key is omitted | 1 to `sidecar_max_records` |
| `sidecar_max_unbound_bytes_per_sponsor` | 384 MiB, or `sidecar_max_total_bytes` when that is lower and this key is omitted | 1 to `sidecar_max_total_bytes` |
| `max_inflight_requests` | 32 permits per pool | 1–1,024 |
| `max_inflight_requests_per_account` | 8, or `max_inflight_requests` when that is lower and this key is omitted | 1 to `max_inflight_requests` |

An explicitly configured child limit above its parent is refused at parse
time; an omitted one follows a lowered parent.

The defaults admit the store's all-new worst case: 256 records at the 11 MiB
admitted maximum plus their 1 MiB reserves need exactly 3 GiB, and 32 such
records fit the 384 MiB sponsor byte quota. Grown live records can lower the
number of new records that fit (see the growth reserve above).

A member's priced committee records (`specs/private_swap.md`: the shared
evidence object and the staged result of its own priced leg) count against
`sidecar_max_records` and `sidecar_max_total_bytes` together with the ordinary
records. Ordinary admission and priced staging apply the same check, which
also counts uploads admitted but not yet written and the growth reserve of
every live ordinary record; a priced record is written once and takes no
reserve, and is not yet charged to a sponsor quota (TODO). A staged leg of
either kind reserves its nullifiers and output commitments against the
other kind in the same note pool. A priced leg holds these reservations
only while its Prepare body remains unexpired. Disjoint legs can share a
retained anchor.

The SDK checks the original sponsor, payload and certificate once for each
leg in a promotion pass and encodes one Norito JSON body. Member requests
and rehydration retries reuse those bytes. If a member needs provisional
material again, the leg encodes its original availability request on first use
and shares that immutable body across the challenged members of this pass.
Each endpoint still has its own signed request. Its response must name the
expected bundle, leg and digest, and its share must match its roster position.

For each leg, the SDK validates and encodes one Prepare vote request and
one Commit vote request per collection pass. Commit still checks the complete
Prepare barrier, assigned committee and sponsor before the vote fan-out.
Each member and transport retry gets a new signed request with its own nonce.
Every vote is checked against the shared expected body and its roster slot.
No shared request survives the pass.

Finality catch-up can read one height ahead. Each HTTP read costs one unit
of the caller's budget, including a speculative read discarded on failure.
Preparation and settlement share the allowance (64 reads by default).

Torii's single-height and interval GETs can require the full shared query
memory pool. An original read that encounters contention releases both
worker permits before waiting in the bounded memory queue. It must reclaim
both workers immediately upon receipt of memory or give the memory back.
The queue shares the request's original time limit, and a zero queue timeout
keeps admission nonblocking. A read with an inherited reservation keeps
the existing memory charge and limits.

The account-signed private context POST reads exactly one current cut.
Before authentication, Torii charges the request body to the routed-read body
pool and bounds its read. It then queues the memory of its authorization and
of its proof as one acquisition in the same bounded queue as finality reads,
so a queued finality read delays it instead of refusing it. The per-address
gate in front of authentication holds its permit until the response ends. It then takes both
workers immediately or gives the memory back. An authorization check that
meets a block publication waits for it. The queue and these waits share one
admission time limit. If capture encounters a busy State reader or World
writer, Torii releases its worker permits and reports query capacity
pressure. It never replays the signed request. Poisoned storage or an invalid
snapshot does not qualify as contention.
A height that the node has not applied is refused with 503
`private_settlement_context_unavailable`. A height below its committed tip is
refused with 409 `private_settlement_context_superseded` and no
`Retry-After`: only the current cut is served, so no repeat can succeed and
the caller must select and authenticate a later cut.
Only a typed admission refusal or a matching `query_capacity_exceeded`
HTTP 429 can trigger a repeat. Both share the two-repeat signed-request
budget. A capacity refusal needs the same single header and envelope
agreement as a finality read below. Each retry signs the original height
and selector bytes with a fresh nonce under the original deadline.
An unclassified query validation failure, a quota or permission denial,
and a bad proof are terminal. No approval or carrier is resubmitted.

On a global proof GET, Torii's HTTP 429 `query_capacity_exceeded` permits
up to five repeats at that height. The reject header and bounded error
envelope must agree, and a single `Retry-After` of 1–5 seconds must match
the envelope. The client waits at least the server delay, with a backoff
floor of one second on the first wait, two on the second and four thereafter.
Both the wait and the repeated GET use the original deadline,
the earlier of the inherited deadline and the configured request timeout
when present. This policy never repeats a submission or a failed proof check.
Only the next contiguous verified decision can advance the durable checkpoint.
The client publishes it before exposing the new cursor. A saved terminal
decision can still be recovered with no new reads.

Request load per validator follows from the SDK fan-out: one pass of a phase
sends at most one request per leg to each of the leg's four committee
validators and runs at most four legs at once
(`crates/iroha/src/client/private_settlement/leg_fanout.rs`); a pass need not
reach every member, since a certificate handoff can skip a member that has
not responded. A validator therefore receives at most one concurrent request
per active leg and member in a pass. This bounds concurrency, not the
requests of a phase: recovery, the vote, a certificate handoff and admission
retries are separate sends and can each contact the same member again for
the same leg. With three legs on sixteen validators in four disjoint groups
of four, as in the localnet harness, that is at most one concurrent request
per bundle per pass; with overlapping committees it is at most four. One
request's two jobs take permits one after the other, never both at once. The
account cap of 8 thus covers at least two of one sponsor's bundles in the
same pass at one validator, and eight with disjoint committees, while no
other request of that account holds a permit there; every account's requests
also compete for the pool's `max_inflight_requests` permits.

Records are counted separately from requests. A three-leg bundle leaves at
most three unbound records for its sponsor on a validator that serves all
three legs, so the 32-record quota holds ten such bundles at once, failed
attempts included until they are pruned or released. Eight sponsors at the
default quota can fill an empty store's 256 records. The quota is not a
minimum number of sponsors needed to fill a store: retained records that no
longer charge a quota still occupy it, so fewer sponsors can fill a store
that holds them. Once the store is full, a bundle already started can be
delayed where it still needs new custody. These figures are arithmetic from
the configured bounds, not measurements of throughput or latency.

Exhaustion refuses local custody or sheds the request without establishing a
settlement outcome or releasing unresolved reservations. Retired semantic
configuration keys are rejected; there are no compatibility fields or
environment-variable bypasses. Strict startup constructs settlement signers
from the original configured node key and opens the durable store with these
local bounds. Missing signers or a failed store open refuse Strict startup.
Emergency Fast keeps the store and signers absent until a Strict restart.

## Determinism and recovery invariants

- All hashes and signatures cover canonical Norito objects with explicit domain
  separation; no JSON or platform-native layout enters consensus.
- Committee choice is canonical and independent of arrival timing once at least
  three valid votes exist.
- Finalize may execute through the manifest expiry height. An Expired Abort can
  execute only at a strictly greater finalized height.
- A QC is never returned before the corresponding sidecar/delta/certificate is
  durably persisted. Every acknowledged nonterminal certified sidecar has a
  durable inventory obligation. With intact inventory, restart refuses a
  missing obligated record. This check assumes the store and the leg's phase
  have not been rolled back and the Kura root has not been erased.
  Only a persisted terminal transition permits release.
- Commit votes require the complete all-Prepare certified-body identity to be
  present in the globally replicated WSV lock map. Independently valid 3-of-4
  aggregate encodings over the same bodies are accepted without rewriting the
  original lock; transaction admission, height advancement, and local sidecars
  alone do not satisfy this gate.
- Commit QCs are evidence only and never mutate state. The separately finalized
  registration carrier changes only opaque global control-lock state; every
  confidential financial effect occurs together in the single finalization
  `StateTransaction`.
- Every global leg is validated before the first overlay write.
- A staged recovery checkpoint includes the exact post-commit replay ledger and prepared DA quota writes, including first-touch MV undo history. The projection is read-only; ordinary expiry remains a commit operation and autonomous retention semantics are unchanged. Immutable checkpoint/post-commit hash parity remains mandatory.
- Loading verified relay caches never mutates canonical contract storage. Stale or mismatched-incarnation records remain ineligible; canonical removal occurs only through the committed lane lifecycle transition.
- Replay markers and terminal receipts survive snapshots, Kura replay, and
  restart; ambiguous local state fails closed and reconciles from immutable WSV.
- Snapshot decoding accepts exactly the current `World` schema,
  including all eight private-settlement maps. Missing, reordered, renamed,
  additional, or retired fields are rejected; V1 has no predecessor-schema
  migration path. A positive-height signed snapshot remains an export rather than
  execution authority; startup requires the original signed genesis and complete
  native certified replay history.
- Governed pool projections retain exact policy-revision lineage so historical
  finalized receipts remain restart-valid after a rotation while exact replay
  is rejected byte-silently and old-policy in-flight bundles remain inadmissible.
- Signed RS16 `PayloadManifest`/`PayloadChunk` availability is mandatory for
  deployment qualification. The node driver integrates it: startup wires the
  payload worker (`crates/iroha_core/src/sumeragi/driver/startup.rs`), which
  carries signed manifests, authenticated RS16 row acquisition and source-bound
  payload custody. Whole-node loss/withholding, committee-geometry and resource
  qualification remain open, so private-settlement qualification still requires
  candidate runs that exercise that signed availability path; component tests
  are not substitute evidence. See
  [open question 8 in the Sumeragi goals](sumeragi_goals.md#open-questions-for-the-owner).

## Verification and publication gates

### Correctness and cryptography

- Roundtrip and negative Norito fixtures cover 2 and 255 legs, ordering,
  duplicates, authority catalogs, exact quorum, and all digest substitutions.
- Proof tests cover real/dummy selector combinations, balanced two-input/
  three-output transitions, salted asset binding, audit binding, sponsor
  reimbursement, fee substitution, root/nullifier/output replay, and witness
  terminal zeroization.
- State tests assert byte-identical roots, nullifiers, commitments, outputs,
  receipts, and balances after any invalid leg; success advances every leg
  exactly once.
- The count-symmetry TLC model covers atomicity, idempotency, expiry, crash
  recovery, and bounded liveness for 3 and 255 legs, with negative controls
  that must violate safety when the atomic guard is removed. The complementary
  committee-indexed refinement covers independent exact four-validator
  committees, static `f=1` Byzantine/unavailable identities, local auditors,
  authenticated channel faults, global quorum, and every named durability
  boundary. The indexed model uses a canonical representative for exchangeable
  validator identities. Concrete Hold, Drop, and Delay controller modes refine
  to one common delivery-blocking formal state; kind-specific delay delivery,
  retry timing, and hold release remain real-process obligations. This quotient
  is part of the specification rather than TLC `SYMMETRY` or `VIEW`, preserving
  sound liveness checking with the pinned tool. The model abstracts blocked
  delivery until healing. The real-process trials exercise Torii route loss and
  a held request released by Pass. Consensus-message faults remain a release
  obligation. The comment at lines 22-26 of the pinned
  `AtomicPrivateSettlementV1CommitteeFaults.tla`, which says that the
  real-process matrix retains and distinguishes the three concrete controller
  modes, is historical and does not describe the current harness; it is left
  unchanged because `formal/private_settlement/MODEL_CHECK_EVIDENCE.md` records
  that file's SHA-256 for the recorded model-check results. Durability is a
  temporal action property over every transition. The global receipt, abort, or expiry removes
  the replicated staged-lock rows, and each participant releases its local
  staged reservation only later, by reconciling that authenticated terminal
  outcome; a crash may fall between the two, and
  `APSStagedReleaseOnlyAfterTerminal` requires every local release to start
  from a committed terminal outcome. Dedicated indexed mutations must violate
  these properties by losing a staged record on crash and by releasing a
  reservation before any terminal outcome. Exact signer sets are retained
  until certification;
  a third temporal action property checks every new sidecar, Prepare QC, and
  Commit QC against its authenticated pre-state quorum before that no-longer-
  observable vote history is discarded. Durable QCs are opaque markers rather
  than retained signer bitmaps, and recovered-state initialization would need
  an explicit provenance witness. Faults are injected at the first clock-free
  phase where they can affect voting or delivery, and future-inert local state
  is canonicalized after Commit. Aggregate weak fairness is justified by
  finite fault budgets, state-changing recovery, and monotonic progress; any
  future unbounded retry cycle requires per-instance fairness. Fault budgets
  are independent per committee rather than shared across the bundle. The
  indexed expiry action abstracts crossing the configured height and does not
  claim to model block-height passage or timing. The release runner requires the N=2
  validator-focused and full bounded-fault configurations, paper-primary N=3
  fault configuration, N=4 clean path, N=3 expiry/replay configuration, and N=3
  abort/expiry configuration with committee, coordinator, and global crashes.
  Current frozen-input runs pass all six indexed positive rows, including
  120,215 distinct states for full N=2 and 11,827,554 for paper-primary N=3,
  and each indexed mutation produces its required violation: status 13 for the
  staged-loss and early-release mutations, status 12 for the others. These are
  frozen-input development results, not clean-candidate release evidence.
- Complete formal-release evidence is fail-closed over one exact ordered
  `(configuration, expected outcome, model)` matrix. Its source-sealed digest
  binds both TLA+ models, every configuration, and a separate evidence-code
  digest for the report producer, runner, result-contract helper, and Java
  resolver. The archived transcript uses canonical metadata and exact ordered
  model-qualified sections; the DOI verifier independently replays SANY and
  TLC parsing, rejects injected/reordered headers, noncanonical run controls,
  unexpected diagnostics, duplicate JSON keys, and report/transcript row
  drift. The report also records the resolved Java executable byte digest and
  bounded version output. Independent release review must match that runtime
  identity to the declared builder environment; recording it is not itself a
  trusted-runtime attestation.
- Independent review must cover the revised AIR, its binding to the retained
  anchor, dummy selectors, asset/capsule bindings, reimbursement relation,
  hybrid encryption, approval/QC domains, and state machine.

### Real-network fault matrix

Run exact four-validator processes for every dataspace at N=2,3,4,8,16, using
N=3 as the paper's primary configuration. The canonical participant profile is
one non-universal public dataspace followed by N-1 restricted dataspaces; the
global coordination dataspace remains public and is not a settlement leg. The
primary N=3 capture therefore contains eight public P2P validator ports (four
global plus four public-participant validators) and eight restricted P2P
validator ports. Both the frozen configuration and each harness request bind
this ordered visibility vector, and any omission, reordering, substitution, or
all-restricted profile fails closed. Stop/restart one validator in every
committee plus coordinator/global nodes. Use only the authenticated consensus
message controller, acknowledge each hold/drop, and exercise 5%, 10%, and 20%
loss, phase-cut partitions, delayed delivery, healing, and crashes after
sidecar, staged delta, Prepare QC, Commit QC, receipt publication, and both the
Kura-append and WSV-application boundaries of the all-Prepare registration and
finalization carriers. Continuously assert that no strict subset becomes
visible or spendable and that every node converges after healing. Keep signed
RS16 DA/RBC enabled. This revision does not yet meet this paragraph: no
authenticated consensus message controller exists (the fault trials control
authenticated Torii private-settlement routes instead), and the N=2
persistence-cut trial is separate from this matrix and has no recorded pass.
[Real-process fault evidence at this revision](#real-process-fault-evidence-at-this-revision)
lists what runs.

The matrix requires a feature-isolated adversarial daemon that exposes one-shot
process cuts for the distinct durability boundaries above. Each command must
bind the exact public bundle id, be stored in the peer's owner-only control
directory, and be acknowledged with an fsynced canonical record before the
process aborts. The sidecar, staged-delta, and committee-certificate cuts must
occur only after the corresponding record and directory entry are durable; the
Kura cut must follow the block and V2 finality append; the WSV cut must follow
atomic state publication; and the receipt cut must follow durable committee
reconciliation. Shipping binaries must not compile these abort hooks. Presence
of a hook is not evidence: the release harness must retain its exact
command/acknowledgement and demonstrate restart convergence.
`crates/iroha_core/src/private_settlement/process_cut.rs` implements these cuts
for validators. Only unit tests and the validator's private-settlement test
feature, `test-network-private-settlement-route-control`, compile it. The
fault matrix does not arm them: its crash-boundary list is still empty.
For every trial whose nonfinalized checkpoint is after Prepare registration
(all route-loss/phase-cut trials, Commit-QC cuts, both registration cuts, and
all finalization cuts), the retained snapshot must show the complete `1 + 8N`
replicated reservation rows with one identical commitment on every validator.
Global validators must have an empty committee-local lock plane; every one of
the four validators in each participant committee must expose exactly two
nullifier and three output reservations with an identical committee-local
commitment. Sidecar, staged-delta, and Prepare-QC cuts occur
before global registration and therefore retain the empty replicated plane.
Every terminal snapshot must restore both lock planes to their exact empty
commitments. At this revision only the route-loss and phase-cut trials exist:
the harness requires both complete planes in each trial's nonfinalized snapshot
and both empty planes, with zero lock rows, in each terminal snapshot. The
matrix retains no persistence-cut trial or snapshot.

Release execution first requires a completed
`scripts/private_settlement_smoke_campaign.py` campaign: ten consecutive fresh
N=3 runs, each with sixteen distinct validators, governed pool bootstrap and
activation, native proof admission, continuous financial-state observations, signed RS16
finality, idempotent acknowledgment of the exact finalized carrier, and restart of every validator. The driver builds
the exact signed clean source and retains requests, process inventories,
state/certificate/finality artifacts, command logs, and source/executable
digests outside the checkout. Skipped tests, failed runs, reused identities,
changed bytes, or incomplete evidence invalidate the campaign. Synthetic
validator tests do not satisfy this prerequisite.

The smoke waits for sponsor-side `Applied` registration, then for every
validator's replicated reservation plane to match the sponsor's complete
`1 + 8N` map before requesting Commit certificates. The bounded wait requires
the exact original peer inventory, an empty replicated baseline and unchanged
financial state throughout convergence; partial or different maps fail.
It preserves three-of-four committee-local Prepare semantics and does not
require a local Prepare copy at a validator that did not answer that phase.

`scripts/private_settlement_release_runner.py execute` requires
`--smoke-campaign <retained-campaign-directory>` at the exact plan commit. It
revalidates the campaign and execution source before starting any job and
again before completing the output fragment. A bound prerequisite receipt
records the ten-run gate in the fragment; raw smoke evidence stays in its
owner-only directory. This gate does not establish an independent audit or
complete the other release requirements.

Execution uses a fresh owner-only output directory and permanent
`attempts/<ordinal-request-id>/` directories. Each retains the request, raw
stdout/stderr, response bytes, evidence and immutable process/response/semantic
outcomes, including malformed responses and unsuccessful commands. A failed
campaign retains its frozen plan, completed jobs, failed job, unstarted request
IDs and failing reports. A new campaign is required for another attempt.
The completion fragment is atomically linked from fully synced pending bytes
after final source and smoke revalidation; a failed publication preserves those
pending bytes and its failure record without a success filename.

Each real-process fault run emits one strict JSONL record for
`scripts/private_settlement_fault_report.py`. The reporter requires the exact
N=2,3,4,8,16 matrix across at least ten seeds per N, one validator restart in
every committee, coordinator/global restarts, acknowledged 5/10/20-percent
loss for restricted DA, Prepare, and Commit, the four named phase cuts (three
route holds and the restart trial), true summary fields for convergence,
unchanged invalid-leg state (`invalid_leg_state_byte_identical`), exactly-once
success and an idempotent exact retry (`exact_retry_idempotent`), and zero
partial visibility or spendability observations. The reporter checks those
summary fields, not the acknowledgments, balances or state; the Rust restart
trial makes the detailed assertions behind them (see "Real-process fault
evidence at this revision" below). It requires every record's
`crash_recoveries` collection to be empty and reports an empty
`crash_boundaries` requirement, so a passing report does not show the
persistence-boundary crashes the matrix above requires.
Every run binds the same full source commit and archived hardware-description
SHA-256, plus the archived N-specific configuration SHA-256. A canonical
configuration manifest covers N=2,3,4,8,16 in order and binds every exact
configuration file while asserting four validators, 3-of-4 quorum, and
mandatory signed RS16 DA/RBC. It also binds the exact bounded coordinator/
prover Rayon width and validator scheduler, Rayon, and pipeline worker width.
It binds the signed block cadence of each campaign: 1000 ms, the protocol
default, for benchmark sessions, and 4000 ms for the fault and leakage
campaigns, whose sixteen validators share one host. The localnet builder signs
that one cadence into both the Global genesis and the participant lane policy.
The real-process launcher must override any ambient `RAYON_NUM_THREADS` value
with the recorded coordinator/prover width; the localnet builder must write the
recorded validator width into every peer configuration; and the Rust harness
must reject either mismatch before starting a validator. The execution record
also fixes Cargo build jobs, release codegen units, and incremental compilation.
The launcher removes its listed environment overrides and sets the recorded
build and Rayon values. The Rust harness checks its own named settings. The
summary binds
every raw JSONL file by length and SHA-256. Every individual loss, phase-cut,
and crash row (this revision produces no crash rows) also identifies
one globally non-reusable record reference inside a SHA-256-bound archived
authenticated-controller transcript and one inside an archived atomicity
observation capture. The final DOI verifier resolves both digests to unique
manifest artifacts and requires each referenced JSONL row to match its raw
participant count, seed/run, collection, trial index and fault parameters. It
also checks the exact controller acknowledgement/recovery fields and the
capture's positive continuous-check count plus zero partial visibility and
spendability observations before regenerating the summary from the archived raw
runs rather than trusting a detached matrix claim.
Synthetic or simulated records are test fixtures only and must never be
published as real-process evidence.

N=17 through 255 are deterministic state-machine, codec, carrier-size, and TLC
tests. They must not be labeled real-network latency measurements.

#### Real-process fault evidence at this revision

This subsection records what the tests exercise. It does not relax the matrix
above, which this revision does not yet meet.

The ignored, release-only test `atomic_private_settlement_real_process_fault_harness`
runs one network of 4 + 4N validator processes and one coordinator child
process and settles thirteen fresh bundles in order:

- Nine loss trials, one for each phase (restricted DA, Prepare, Commit) and
  rate (5, 10 and 20 percent). The route controller on the first validator of
  the first participant committee refuses exactly 1, 2 or 4 of 20 repeated
  sponsor requests to that validator, and its acknowledgement must match those
  counts. The harness then heals the route with `Pass`, and the ordinary
  fan-out runs without a fault.
- Three hold trials (`da_before_availability_qc`,
  `prepare_before_complete_barrier`, `commit_before_complete_barrier`) at the
  same validator. The controller holds one request until a `Pass` command
  releases it, and the trial is recorded as delayed delivery.
- One restart trial (`restart_before_global_finality`). After the complete
  Prepare barrier, the first validator of every participant committee is
  stopped with SIGTERM and killed only if it has not exited after 18 seconds.
  Prepare recovery returns the same barrier, and Commit makes exact 3-of-4
  progress without those validators. They restart, and then the first global
  validator restarts. The idle coordinator child is killed with SIGKILL; its
  replacement receives the manifest, endpoints, authority catalog and deltas
  and runs recover-or-certify. The recovered barrier has the same normalized
  digest, and the replacement obtains a valid Commit certificate for each leg;
  the trial does not compare either set of certificate bytes with the
  originals. A carrier with an invalid leg delta is refused and leaves unchanged
  APS state commitments and counts on every validator. The carrier built from
  the recovered certificates finalizes. Retrying that exact signed carrier is
  acknowledged with the same bundle and carrier identity inside the live height
  window, and leaves the fee balance, the receipt and the APS state commitments
  and counts unchanged; the trial does not compare the original acknowledgment
  byte for byte. These assertions belong to the Rust restart trial; the
  coordinator kill is not a crash at a persistence boundary.

Every trial checks the ledger unchanged before finality, both complete lock
planes in its nonfinalized snapshot, convergence, finalization exactly once with
the exact carrier fee, the continuous atomicity observations, and signed RS16
finality. The crash-boundary list must be empty, so every `crash_recoveries`
collection is empty, and the release runner and
`scripts/private_settlement_fault_report.py` both require it to be empty.

The ignored, release-only test
`atomic_private_settlement_real_process_leakage_harness` starts one N=3
network for one `left` or `right` variant and settles one bundle. It scans the
carrier block, carrier events, receipt queries, telemetry, continuous atomicity
observations, coordinator and operator logs, and every regular file found
below each validator's declared storage roots after shutdown for canaries. It
writes nine non-packet artifacts. It captures no packets and compares no
variants: the one-shot driver owns the loopback packet capture, and the
left/right differential belongs to
`scripts/private_settlement_leakage_audit.py`.

After shutdown the leakage run inventories each validator's storage. It first
requires the coordinator and every validator process it recorded before
shutdown to have exited and been reaped, within 30 seconds:

- The storage roots come from the configuration the validator's latest start
  loaded, read the way `iroha3d` reads it: the node file, the `--sora` profile
  when that start used it, no `data_dir`. They are the node's state paths
  (`iroha_config::parameters::defaults::data_dir::STATE_PATHS` and
  `ENABLED_SERVICE_STATE_PATHS`), the Sumeragi record directory and
  installation log, the Sumeragi body store that `iroha3d` derives from the
  Kura store, and the SCCP keeper key directory. A root the harness cannot
  resolve fails the run.
- Every file below a root must match the validator's declared filename
  grammars, and it is classified as exactly one declared storage component
  with a descriptive id, such as `lane_frame`, `native_context`,
  `private_settlement_sidecar_record`, `snapshot_generation` or
  `sumeragi_safety_record`. A declaration follows the names the validator's
  writers produce: the seven SoraFS lock files by exact path, tiered manifest
  chunks with the writer's prefix of at most three lowercase hex digits, cold
  payload directories from the writer's segment table, snapshot indexes as
  canonical integers no later than their snapshot, and the previous safety
  record that a record write exchanges and keeps
  (`sumeragi_previous_safety_record`). A filename that matches a
  grammar does not show that the validator wrote the file. The run fails on an
  undeclared file, including a plausible name no declared grammar admits, a
  symbolic link or other non-regular file, an unreadable file, or a missing
  mandatory component. A component whose requirement is `exported` needs a
  non-empty file on every validator, and sidecar records need one on every
  participant-committee validator; an optional component is exported when a
  non-empty file is present. An empty file counts as present but is not
  exported. The SCCP keeper key is classified as a secret: it is scanned in
  memory and is neither exported nor hashed.
- Before reading anything, the run records a manifest of every directory and
  regular file below the roots without following links: type, device, inode,
  link count, mode, size and modification and change times. A file whose link
  count exceeds its names below that validator's roots is also reachable
  outside the capture boundary and fails the run, as does an inode named both
  as key material and as exportable content; the tiered writer's links between
  snapshots stay inside the roots. Each file is opened relative to its root,
  one directory at a time, without following links, and must match its
  manifest entry when opened and after it is read. The manifest is taken again
  after the last read and must be unchanged. Exported storage bytes are
  charged, before each file is read, against one pre-read budget shared by the
  whole network: the 2 GiB restricted-archive bound less the restricted
  sources already held (the carrier block wire and the event, query,
  telemetry, operator-log, coordinator and atomicity-observation sources). That
  budget covers exported storage bytes only. The `carrier_shape` record, the
  per-validator inventory records generated after acquisition and the
  archive's row framing are outside it. The archive writer enforces the final
  2 GiB cap after appending each row, so it refuses an oversized archive but
  does not bound the memory used before that refusal.
- Block stores and lane frames form the `merge_artifact` group, and the
  snapshot pointer and generations form the `snapshot_artifact` group. Every
  other component is in the `kura_artifact` group, sidecar records included,
  so there is no separate confidential-DA group. Snapshot checkpoints are
  optional: a root produces them only under a committed checkpoint policy, and
  the test network commits none.
- The leakage network alone enables the snapshot writer, through the test
  network's per-peer configuration layer (`snapshot.mode = "read_write"`,
  `snapshot.create_every_ms = 2000`). Before shutdown the run waits until
  every validator logs a published snapshot at or above the settlement's
  finalized height. Its 300-second deadline is an acceptance deadline, not a
  hard wall-time limit: the deadline is checked before each poll and again
  before a successful observation is accepted, so the last acceptable
  observation is one that completes before the deadline, and each requested
  sleep is capped at the time that remains. A synchronous log read begun
  before the deadline, or a late operating-system wakeup, can finish after it,
  and such an observation is refused. Each validator's snapshot pointer must
  name a generation holding exactly the five canonical artifacts.

The storage evidence is schema version 2. Version 2 changed group and path
identity: sidecar records moved from the separate `confidential_da` restricted
group into `kura_artifact`, a `storage_inventory` group was added, and a file's
source path no longer appears in the public frame or as an archive row name.
Each storage group's public frame (`iroha:aps-leakage-artifact:v2`) lists, for
every exported file in archive order, its component id, the digest of its
synthetic archive path, its size and its digest. The restricted archive
(`APSRAW2`) retains each exported file at `<component>/peer-<index>/<ordinal>`
under its group, ordinals following the canonical order of the validator's
paths, and one `storage_inventory` record per validator (`peer-<index>.json`).
That record lists the validator's roots and every file with its root, relative
and peer path, component, disposition (`exported`, `empty` or `withheld_secret`)
and size, plus a per-component summary; only exported files have a content
digest and an archive path, so source paths, empty files and withheld keys
appear only here. The release runner replays each record against its mirror of
the declared components: root paths must be unique, each `peer_path` must be the
one derived from its root, its file or companion kind and its relative name,
files must be in canonical path order, and counts must be integers, not
booleans. It binds the exported files to the retained rows and rejects any other
layout.

The restricted archive also holds one `carrier_shape` record
(`carrier-shape.json`), version 2. It gives the bare Norito lengths of the
carrier transaction, its one instruction, the committee-certified bundle, its
manifest and authority catalog, and of each leg's delta, encrypted outputs and
Prepare and Commit certificates, each leg's nullifier and output-commitment
slot counts and signer counts, the carrier block's transaction count, and the
carrier's ordinal among that block's transactions, found from its signed
transaction entrypoint hash. The release runner requires exactly these fields,
version 2, one leg per participant and an ordinal below the block's
transaction count. A version 1 record, which has no ordinal, does not pass.

The audit's paired differential keeps the raw rule: equal public file sets,
sizes and JSON shapes, and equal lengths for every row of the restricted
fixed-shape groups. With `--structure-output` it also reports three
predeclared structural checks, each with its own verdict, and fails if the raw
rule or any of them fails. Before it reports any structural check, each side
must pass, on its own, the release runner's single-side validation, which the
audit calls instead of reimplementing it: the side must hold the one canonical
`carrier_shape` record, valid under the runner's typed layout, the one
retained `carrier-block-wire.bin` row, whose length and SHA-256 the public
`block-wire.bin` must equal (the binding the release replay applies), and the
full set of validated per-validator inventory records with their storage
groups. Two equally malformed or equally incomplete sides therefore fail
instead of comparing equal.

1. Carrier shape: the two validated `carrier_shape` records must be equal field
   by field. The public `block-wire.bin` of each side is read to its field
   boundaries: its frame and Norito header, the block signature count, the
   transaction count and every transaction. Each transaction is decoded one
   level further against the current signed-transaction layout: the signature
   and payload structs must hold exactly their fields, the creation time, time
   to live and nonce must have their fixed widths, every option (time to live,
   nonce, attachments and multisignatures) must carry a valid tag and, when
   present, exactly one body, and a field that does not decode fails. Fields
   the layout leaves opaque at that level (the signature bytes, domain,
   authority, instructions, fee payment, metadata, attachments,
   multisignatures and the mandatory fourth field `authority_witness`)
   are checked only for their framing and compared by length. This structural
   check does not authenticate the controller, signer or signature. The
   block signature count, the transaction count and every transaction's field
   and nested field lengths must be equal on both sides. On each side the
   record's transaction count must equal the wire's, its ordinal must name a
   transaction of the block, and that transaction's encoded length must equal
   the record's `transaction_encoded_bytes`.
2. Inventory structure: per validator, the inventory header, the roots
   (compared literally), the component summary and the per-component
   disposition counts must be equal. Each file's `peer_path` must follow from
   its root and relative path, and the relative path must match its
   component's declared grammar. The files must be equal as a multiset keyed by
   root, component, group, class, disposition, path skeleton, path length,
   final-name length and, for empty and withheld files, size. The skeleton
   replaces only the writer-defined 64-hex digest slots of the declared
   grammar, never text in a root string or elsewhere in a path. When those
   multisets agree, the equality partition of digest names, that is which
   slots in which files and directories hold the same name, must also agree up
   to one consistent renaming over all of the validator's slots. Roles, lengths
   and multiplicities are kept, and no digest value is compared between runs.
   The search for that renaming is bounded (at most 10,000 search nodes per
   validator, each refined to stability), and an undecided search fails.
3. Settlement-state structure: in every snapshot generation, matched by
   validator and height, the `private_settlement_pools`,
   `private_settlement_outputs`, `private_settlement_staged_locks` and
   `private_settlement_receipts` subtrees are decoded with an explicit schema.
   The registered single-key sponsor requires an explicit null
   `sponsor_policy` in each receipt and staged manifest. Omission and
   substitution fail even if both sides agree. Each delta carries an explicit
   `account_batch_digest` (null or a hash). Registered bundles carry the ordered
   `pinned_locks` hash list. Both are empty or null for note-only payments.
   Fixed-width fields must hold their canonical absolute width and form:
   32-byte digests with their one-element wrapper, 96-byte BLS aggregates,
   64-digit tree hexes, and hash-literal and BLS-key syntax (no hash checksum
   is recomputed and no BLS point is validated).
   Variable strings compare by UTF-8 length, integers by decimal length,
   variable byte lists and lists by count, and staged locks by key variant; the
   row multisets must be equal. An unknown field or lock variant, or a
   malformed fixed field, fails even when both sides share it, and so does any
   validator with no generation to compare. The World must hold exactly
   today's eight settlement tables (`crates/iroha_core/src/state/tiered.rs:4465-4472`):
   these four, and `private_settlement_governance`, `private_settlement_roots`,
   `private_settlement_nullifiers` and `private_settlement_aborts`, whose
   contents are covered only by the raw rule. A ninth settlement table fails,
   so a future table gains no coverage by implication. Only the separately
   declared [`padding-v1` schema](#public-capsule-padding-class) requires and
   decodes `private_settlement_padding`. The report names the schema it applied.

Contents outside the four decoded tables have no additional state-structure
check; the inventory-structure check still covers their paths and file
multiplicities. Tiered-state contents and every other storage component's
contents are covered only by the raw rule. A same-side difference neither
cancels a pair's raw failure nor rules out a smaller systematic signal; any
revised release criterion must be specified before its runs and reported
separately.

The N=3 smoke and cold one-call tests stop and restart every validator, one at a
time, after finality; the cold one-call test runs each SDK continuation in a
fresh child process that exits normally at a journal boundary, which is not a
process crash. In the [cold fixture](../integration_tests/tests/nexus/atomic_private_settlement_onecall/wallet.rs),
policy reads leave custody unchanged. After all classes pass, sizing first
checks the encrypted wallet for an existing authorization. Only an absent
authorization permits the explicit input supplier to reconstruct the funded
note. The fresh authorization stays in memory until reservation checks its
round and bundle and stages it through the file wallet. Recovery cannot call
the supplier. The happy-day test injects no fault.

Five kinds of ignored real-network tests start twelve validators and settle
funded two-pool payments
(`integration_tests/tests/nexus/atomic_private_settlement_registered_restart.rs`
and its modules):

- `registered_restart` restarts a Prepare signer after Register, then holds out
  the one validator that did not sign, so Commit needs the restarted signer.
- `registered_expiry` carries a registered payment past its expiry height,
  including an owner restart and a failed publication cursor.
- `process_cuts` aborts nine different validators, one after each durable
  boundary listed above, and restarts each before the next phase.
- `registered_abort` aborts a payment whose second committee could not reach
  Prepare, checks that a competing spend of the same note can then prepare, and
  aborts that payment after Register and Commit.
- `storage_loss` removes the `Prepared` record of one validator and changes a
  byte in the record of another. Both must refuse to start and leave the
  evidence unchanged while the other validators settle. Each starts again only
  with its original record.

The last three have no recorded passing run. None of the five belongs to the
fault matrix or to a registered campaign. Other crash, abort and expiry
behaviour is tested only below the real network:

- sidecar-store in-process I/O cuts that fail the k-th durable call and reopen
  the store (`crates/iroha_core/src/private_settlement/sidecar_store/crash_tests.rs`,
  including `abort_and_height_expiry_survive_each_terminal_write_cut`), and the
  refusal of a missing obligated record
  (`sidecar_store.rs::missing_prepared_record_refuses_restart`,
  `sidecar_custody_tests.rs::sidecar_inventory_rejects_missing_or_truncated_evidence_with_a_live_record`);
- coordinator crashes inside Prepare, resumed against stateful simulated sidecar
  committees with real BLS votes but no real proofs, World execution or store
  persistence (`crates/iroha/src/client/private_settlement/operation/tests/crash_recovery.rs`);
- abort and height expiry on an in-memory State
  (`crates/iroha_core/src/private_settlement/global_state.rs`,
  `global_state/tests/max_legs.rs`, `global_state/tests/state_lock_indexes.rs`),
  SDK abort receipts over synthetic outcomes
  (`operation/tests/abort_receipt.rs`), and wallet abort cleanup over a
  synthetic execution result
  (`crates/iroha_private_settlement/src/wallet_store/tests/abort.rs`). The
  [native wallet regression](../crates/iroha_private_settlement/src/wallet_store/tests/one_call_abort.rs)
  reopens after a lost Register response. It presents a locator pointing
  at Register, withholds the external Abort proof, then restores the proof
  and checks replay with a zero proof-read budget. It uses a file wallet,
  native preparation and synthetic committee and execution responses.
- the TLA+ models in `formal/private_settlement/`, whose crashes, sponsor abort
  and expiry are abstract transitions.

No test covers, on a real network: a sponsor crash at a persistence boundary;
damage to block or State storage; loss or delay of the restricted-DA, Prepare
or Commit fan-out itself, or of Sumeragi P2P traffic; or a Byzantine validator:
no trial scripts Byzantine validator behavior. Every peer must run the same
validator executable, which does not by itself establish how each instance
behaves.

TODO: record passing runs of the persistence-cut, abort and storage-loss trials,
add process-cut hooks for the sponsor, and bring these cuts into the fault
matrix for each required participant count. Until then the matrix above is not
met.

At the measured revision `447cb721aa` neither real-process harness could
produce a passing run. They had the defects below. Each was repaired in
harness code alone. No validator, SDK, Torii or core source changed. The
repairs corrected several expected outcomes and added checks, and several of
them changed what the harness accepts or exercises. For
example, the repair of defect 6 deliberately waits for the replicated
registration before requesting Commit votes, the repair of defect 9 replaced
the mandatory refusal of an exact retry with the acknowledgement checks, and
the repair of defect 10 replaced one-shot startup readiness with a bounded
retry of named transient responses; the repair of defect 5 also changed which
Commit signer bitmaps pass, and the repair of defect 11 changed where the
carrier block evidence is read. An independent review found no changed
settlement predicate and no loosened quorum threshold:

1. The parent created the coordinator runtime root below the default macOS
   TMPDIR, whose `/var` prefix is a symlink to `/private/var`, and the
   coordinator child refused the exported root as not canonical, so neither
   harness could run under that TMPDIR.
2. The leakage run submitted its carrier with the blocking SDK call from a
   Tokio blocking-pool thread, which the SDK's guard against blocking calls
   inside a runtime refuses.
3. Every route-loss request error counted as a route-control refusal, so
   another error could pass as controlled loss, and a count mismatch reported
   neither the counts nor the error kinds.
4. The route controller was armed on the first validator of the first
   participant committee, while the loss and hold requests went to that
   committee's first endpoint in peer-id order, generally another validator.
5. The restart trial required Commit signer bit 0 to be clear, which holds
   only when the stopped validator sits at position 0 of its committee roster.
6. The fault trials requested Commit votes as soon as the sponsor saw its
   Prepare registration `Applied`. The first fault run returned zero verified
   Commit votes after sponsor-side `Applied`. Later runs waited until every
   validator held the replicated registration before requesting Commit.
   Registration lag is only the suspected cause of that run's failure: its
   error reports the quorum count without per-validator lock observations, and
   State advancing between the authenticated height and the signing view also
   produces a redacted rejection. As a consequence the fault trials no longer
   exercise a Commit request made before every voter holds the registration.
   How the production SDK behaves under registration lag is a separate product
   item that these runs do not test.
7. The restart trial's finalization fee window also contained the replacement
   coordinator's re-submitted Prepare registration, which pays its own carrier
   fee.
8. The restart trial never checkpointed its post-recovery observer phase, so
   that phase's coverage could not be met before its deadline.
9. The leakage run required Torii to refuse an exact retry of the finalized
   carrier, which the protocol state machine above says Torii acknowledges.
10. Startup controller readiness read each validator's status once and failed
    on the typed retryable `status_state_busy` response, which the harness's
    own startup inventory retries until the startup deadline. The first repair
    covered only the fault and leakage runs. The happy-day smoke, its restart
    and cold one-call variants and the retained benchmark session kept the
    single read until a happy-day smoke failed on it before any settlement
    step. Every network path now uses one rule. The deadline is the time taken
    before the network starts plus the network's startup budget. Readiness
    retries only HTTP 503 with exactly one status reason, `status_state_busy`
    or `status_deadline_elapsed`. Each peer must return valid status before
    the shared cutoff. The wait is inside startup and process wall time.
    Workflow and session-attempt timers start later, potentially under
    different conditions.
11. The leakage run located the carrier block with a signed all-dataspace
    block query from a sponsor that may not read the two restricted
    dataspaces, and Torii refused it. The block is now read from the sponsor
    validator's canonical block journal.
12. The leakage canary inventory hex-decoded the canonical account rendering
    without removing its `0x` prefix.
13. The leakage run scanned merge-ledger (`merge_ledger/**/*.log`) and
    WSV-checkpoint (`wsv_checkpoints/**/*.norito`) files. The validator at
    this revision writes neither and refuses both as retired storage, so the
    harness's source inventory was empty. The run now inventories every file
    below each validator's resolved storage roots, as described above.
14. After finality, the leakage run read each validator's status once for its
    telemetry record and failed on the typed retryable `status_state_busy`
    response of defect 10. That read now retries only the typed `StateBusy`
    status refusal, within one 120-second deadline shared by every
    validator's read. Each request's timer is that deadline's absolute instant
    (`tokio::time::timeout_at`), so time lost before a request starts does not
    extend it; the scheduler can still observe the cutoff late, and an answer
    observed at or after the deadline is refused. A local request timeout
    without an HTTP answer, every other named refusal and every other error
    propagate at once, and a sustained `StateBusy` refusal fails at the
    deadline.

Defects 1-4 were found by earlier diagnostic runs and defect 5 by reading.
Defects 6-8 were found by three fault runs and defects 9-13 by five `left`
leakage runs of the partly repaired harness, each run stopping at one defect.
Defect 14 was found by a `right` leakage run after the review fixes.

The independent review of these repairs found that the repair of defect 3
still accepted a generic status-only HTTP 503 from the vote client, which
discards the response body; it already rejected typed admission errors. The
route controller counts a drop before it publishes its acknowledgement, and an
acknowledgement I/O failure returns `private_settlement_control_invalid`, also
with HTTP 503, while the counts that later requests publish still match. The
route-loss trials now send their requests on three paths:

- The restricted DA trial sends every ordinal with the SDK share client, which
  keeps Torii's HTTP status and public error code.
- The Prepare and Commit trials send each expected refusal ordinal with the
  harness's own probe, which carries the sponsor's canonical request signature
  over the same body the SDK vote client sends and keeps each refusal's HTTP
  status and public error code. The probe fails on a refusal body over 4,096
  bytes, a JSON body that does not parse or a JSON code that is not a string,
  so a matching reject-code header cannot stand in for an unread body.
- Their later ordinals and the healing request are sent by the SDK vote
  clients, which verify the returned vote.

Each route-loss trial must refuse exactly ordinals 1 through its configured
count with HTTP 503 and `private_settlement_controlled_loss`, and every later
request must succeed; the controller counts are still checked independently,
and a test supplying the right counts with a wrong code fails. The networks run
after this repair therefore verify Torii's vote refusal codes and the SDK's
subsequent success, not how the SDK vote methods handle those refusals. Only
the four earlier networks exercised the stock SDK vote failure path under
injected loss, and that path accepted a generic status-only HTTP 503. Neither
design injects loss into the wallet's fan-out to several committee members.
Following the same review, every fault trial's balance from before its first
Prepare registration to after finalization must fall by exactly its net carrier
fees (two, or three in the restart trial) in addition to the per-window checks,
the leakage needles include the printable canonical hexadecimal account string,
and each startup readiness status request is cut off at the shared startup
cutoff itself.

Repaired-harness runs on 2026-12-06 and 2026-12-07 (UTC). The test executable
was rebuilt in release mode, with the measured build's features, from
`447cb721aa` plus the harness fixes; it is not the measured test executable.
Every validator ran the measured `iroha3d` executable (SHA-256
`efd7363e6c7ecde299f984a9353b1f8777b1f7d00b176d14156ab7ad2566a40b`). Runs were
sequential on one host and used the default per-user macOS TMPDIR
(`/var/folders/.../T/`, reached through the `/var` to `/private/var` symlink)
without an override; every test network lived below it.

- Fault harness, N=3: four fresh networks passed all thirteen trials, 52 trials
  in all: seed 0 with fixes 1-8, and seeds 1, 2 and 3 with fixes 1-12. In each
  network every route-loss trial reported its configured first 1, 2 or 4 of 20
  sponsor requests to the armed validator as refused and the other requests as
  passed, and the controller acknowledged 20 matched requests with matching
  dropped and passed counts; each hold acknowledged one held request and its
  release. The share client identified the public loss code; the Prepare and
  Commit vote clients identified only HTTP 503, so these four runs do not
  establish which public code each vote refusal carried. The restart trial
  made exact 3-of-4 Commit progress, each signer bitmap naming exactly the
  three running validators of its committee, and its recovery and finalization
  windows each charged exactly one carrier fee. Each network reported 0
  partial-visible, 0 partial-spendable and 0 aborted private state changes over
  34,800 to 36,790 continuous atomicity checks, and an empty crash-recovery
  list. The three earlier failing fault runs, which found defects 6-8, are not
  counted.

- Fault harness, N=3, after the review repairs: two more fresh networks, seeds
  4 and 5, passed all thirteen trials, 26 trials in all, with a test executable
  rebuilt from `447cb721aa` plus every harness repair above except the probe's
  failure on an oversized or unparsed refusal body, which was added after these
  runs. In each network the share, Prepare-vote and Commit-vote route-loss
  trials refused exactly ordinals 1 through 1, 2 or 4 of their 20 requests,
  each refusal with HTTP 503 and public code
  `private_settlement_controlled_loss` (21 refusals per network), every later
  request succeeded, and the controller counts matched. The restart bitmaps
  again named exactly the three running validators of each committee, every
  trial's net carrier fees from its first Prepare registration through
  finalization matched exactly, and the two networks reported 0
  partial-visible, 0 partial-spendable and 0 aborted private state changes over
  44,294 and 29,621 continuous atomicity checks, with empty crash-recovery
  lists. Not counted: a seed-4 run that stopped on a defect of the new refusal
  request (it built header names in a form that panics on Torii's mixed-case
  names) before its first vote refusal, and a seed-5 run during which the host
  slept.

- Leakage harness, N=3, on 2026-12-06, before the repair of defect 13: no
  run passed. The furthest `left` run scanned seven
  non-packet source classes (carrier block wire, carrier event, receipt
  queries, telemetry, continuous atomicity observations, coordinator logs and
  operator logs) and found no canary, then stopped at defect 13, before the
  Kura, confidential-DA and restricted audit-source scans and before writing
  the nine non-packet evidence artifacts; it had written its port manifest. No
  repaired `right` run started; earlier `right` diagnostics of the unrepaired
  harness did run.

- Leakage harness, N=3, on 2026-12-07, after the repair of defect 13 and
  before the review fixes below: two networks, `left` (run 17) and `right`
  (run 18), with a test executable rebuilt from `447cb721aa` plus the harness
  repairs through defect 13. Each passed its in-process canary scan of every
  source class above, including every regular file found below the declared
  roots: 1,992 files per network (1,528 exported, 448 empty, 16 withheld keeper
  keys), with every validator's snapshot at height 9. The release runner's
  replay of each network's 16 inventory records passed. The paired non-packet
  comparison FAILED the raw rule. The public file sets were equal, but
  `block-wire.bin` had 24,983 and 25,041 bytes and `operator.json` 3,575 and
  3,576 bytes, and 645 restricted rows differed in length: the carrier block
  wire, 12 SoraNet ticket-revocation files, 24 Sumeragi safety records, 16
  tiered-state manifests, 496 tiered-state chunks, 16 canonical block stores,
  48 lane frames and 32 snapshot generations. The carrier transaction encoded
  to 11,422 bytes on both sides with equal field lengths, and its block held
  one transaction on both sides. The 58 block bytes are one skipped-leader
  public key in the block's consensus certificate: the carrier's height was
  decided in view 0 on the left and view 1 on the right. What caused that view
  change is unestablished. `operator.json` differs because validator stdout
  byte counts cross a decimal digit boundary. No planted canary was found and
  no disclosure of a planted secret was established, but the pair is a failed
  differential.
- A third network, a second `left` run (run 19) with the same executables,
  served as a same-side control. It passed its canary scan with the same
  inventory counts and replay, and differed from run 17 in every class in
  which run 18 did. Its figures are calibration only.

Calibration from runs 17, 18 and 19 (L1 = run 17, L2 = run 19, R = run 18).
A same-side difference neither cancels the pair's failure nor rules out a
smaller systematic signal. Rows are restricted fixed-shape rows; the last
column counts rows equal in L1 and L2 but different in R.

| Class | L1 / L2 / R bytes | Rows differing L1-L2 / L1-R / L2-R | Equal in L1, L2 only |
| --- | --- | --- | ---: |
| public `block-wire.bin` | 24,983 / 25,041 / 25,041 | 1 / 1 / 0 | 0 |
| public `operator.json` | 3,575 / 3,574 / 3,576 | 1 / 1 / 1 | 0 |
| `carrier-block-wire.bin` | 24,983 / 25,041 / 25,041 | 1 / 1 / 0 | 0 |
| `soranet_ticket_revocations` (16) | 11,280 / 10,080 / 10,080 | 13 / 12 / 11 | 1 |
| `sumeragi_safety_record` (64) | 27,792 / 27,792 / 27,792 | 16 / 24 / 32 | 20 |
| `tiered_state_cold_manifest` (32) | 13,232 / 13,280 / 13,280 | 16 / 16 / 0 | 0 |
| `tiered_state_cold_manifest_chunk` (512) | 1,793,696 / 1,791,504 / 1,793,584 | 496 / 496 / 512 | 16 |
| `canonical_block_data` (16) | 3,229,808 / 3,233,520 / 3,234,464 | 16 / 16 / 16 | 0 |
| `lane_frame` (48) | 117,168 / 116,224 / 116,224 | 16 / 48 / 48 | 32 |
| `snapshot_generation` (160) | 27,016,256 / 27,015,584 / 27,015,936 | 32 / 32 / 32 | 0 |

The other public files and the event and query rows had equal lengths in all
three runs. The 20 safety-record rows are a permutation: each validator's
safety-record size multiset is equal in all three runs. The 32 lane-frame rows
are a different order of the same sizes in L2 and R. The 16 chunk rows are one
`private_settlement_outputs` row whose key hash placed it in tiered bucket 5
only in R. The one ticket-revocation row holds 48-byte entries, whose number
depends on connections and time.

Per height, from validator 0's block journal (all 16 journals give the same
rows): encoded block bytes, the view in which the block was decided, and the
skipped-leader count with the skipped global validators.

| Height | L1 | L2 | R |
| ---: | --- | --- | --- |
| 1 | 67,250, genesis | 67,250 | 67,250 |
| 2 | 13,936, v4, 4 [3,2,0,1] | 13,936, v5, 4 [3,0,2,1] | 13,936, v4, 4 [1,3,2,0] |
| 3 | 14,088, v0, 0 | 14,146, v1, 1 [0] | 14,088, v0, 0 |
| 4 | 14,088, v0, 0 | 14,088, v0, 0 | 14,088, v0, 0 |
| 5 | 14,584, v2, 2 [1,3] | 14,526, v1, 1 [1] | 14,526, v1, 1 [0] |
| 6 | 14,468, v0, 0 | 14,526, v1, 1 [3] | 14,584, v2, 2 [1,3] |
| 7 | 14,468, v0, 0 | 14,584, v2, 2 [0,2] | 14,643, v4, 3 [3,2,1] |
| 8 | 24,018, v6, 3 [0,1,2] | 24,018, v9, 3 [2,1,0] | 24,018, v9, 3 [2,0,1] |
| 9 | 24,963, v0, 0 | 25,021, v1, 1 [1] | 25,021, v1, 1 [0] |
| Total | 201,863 | 202,095 | 202,154 |

Every per-height difference is in the certificate's skipped-leader vector: 58
bytes per key, plus one byte when the vector's length prefix grows. View
changes occurred at several heights in both `left` runs.

Snapshot size depends on digest values. The snapshot writer persists the State
as JSON (`crates/iroha_core/src/snapshot.rs:5156-5188`), and every fixed-width
privacy digest is written as a JSON array of decimal byte values
(`crates/iroha_data_model/src/json_helpers.rs:201-225`, applied to every digest
type by `define_privacy_digest!` at
`crates/iroha_data_model/src/privacy.rs:1160-1185`). Each byte takes one to
three digits, so a generation's size is a function of the values of its
fixed-width digests as well as their widths. In the four settlement subtrees of
runs 17, 18 and 19, over all 16 validators and both heights, row counts and the
lengths of every key, hash string, decimal string and base64 ciphertext were
equal. The only leaves of different length were such arrays: 32-byte roots,
nullifiers, output commitments and encrypted-output commitments, ephemeral keys
and recipients, and 96-byte Prepare and Commit BLS aggregates. Aligned by role
(receipt, barrier, pool by data space, output by leg and position), 14,496
leaves were compared. The three-run comparison found no leaf value stable
across both left runs alone. Some fixture openings are derived from public
context, so this comparison does not establish size independence from the
planted amount or asset. The carrier itself carries values of these kinds: each
`PrivateSettlementLegReceiptV1` row of the Finalize bundle holds the leg's
`PrivateSettlementDeltaV1` with `anchor_root`, `anchor_epoch`, `nullifiers`,
`output_commitments` and `encrypted_outputs` (recipient, ephemeral key,
commitment and ciphertext), and its Prepare and Commit
`PrivateSettlementPhaseCertificateV1` with its `quorum_signature` (a 96-byte
BLS aggregate on these BLS committees; see `PrivateSettlementPhaseCertificateV1`
in `crates/iroha_data_model/src/nexus/private_settlement.rs` and
`crates/iroha_data_model/src/privacy/credentials.rs`). These runs do not
establish that each snapshot leaf equals a carrier value.

Open limitation of the product representation, which predates the harness and
tooling repairs described here: the state JSON writes each privacy digest
newtype that uses `fixed_bytes`
(`crates/iroha_data_model/src/privacy.rs:1181-1185`) as a list of decimal byte
values (`crates/iroha_data_model/src/json_helpers.rs:203,218`). A nullifier is a
stable public value derived from the spending secret, with no fresh per-spend
randomness
(`crates/iroha_core_privacy/src/privacy_engines/ivm_private_note/relation.rs:1049-1069`),
so each stored nullifier contributes a number of digits that depends on its
value. A reader who sees only storage sizes is in scope
(`specs/private_settlement_threat_model.md:100-114,157-164`). The same nullifier
is public on the carrier. No extra disclosure of an honest user's amount was
demonstrated. This document claims neither that this representation discloses a
private value nor that it does not, and the limitation stays open (APS-T13).

Disclosure of the leakage fixture: its secret openings are not independently
sampled. The asset-opening salt is fixed by leg ordinal
(`integration_tests/tests/nexus/atomic_private_settlement_localnet.rs:1337`).
The funded-note openings (spending authority, rho, blinding and memo digest)
are derived from the network id, the pool's governance digest and ordinals
(:1483-1539, used at :1586), and the reimbursement commitment's salt is derived
from public context (:1723,
`crates/iroha_data_model/src/nexus/private_settlement.rs:266,1645`); the
real-process harness selects the private leg at
`integration_tests/tests/nexus/atomic_private_settlement_real_process_harness.rs:12524`.
Given that public context, the anchor root and the nullifiers depend
deterministically on the selected private input, and the fresh
output-encryption and capsule randomness does not re-randomize the funded leaf.
A prospective claim about honest-wallet privacy needs independently sampled
secret openings. The fixture is unchanged.

An independent review of runs 17 and 18 found harness and tooling gaps, which
were then repaired in harness and script code alone. The paired audit compared
synthetic archive ordinals instead of source paths, so a rename or an extra
empty file could pass (now the inventory-structure check). A file hard-linked
outside the capture boundary could be exported. Some declared filename rules
accepted names the validator never writes. The snapshot wait could accept a
success after its deadline. Replay did not derive `peer_path` or require
unique roots, canonical order and strict integers. Acquisition did not require
reaped processes and an unchanged tree. The collection byte bound applied per
validator, not to the network. The carrier-shape and settlement-state checks
were added at the same time. All three structural checks were specified before
the next pair ran; applying them to runs 17, 18 and 19 afterwards is not
evidence.

- Leakage harness, N=3, on 2026-12-07, after the review fixes and the repair
  of defect 14: one `left` run (run 22) and one `right` run (run 23) on fresh
  networks with one test executable, a harness rebuild from `447cb721aa` plus
  the harness repairs, not the measured test executable. Each passed its
  in-process canary scan of every source class above, with the same inventory
  counts as runs 17 and 18, and the release runner's replay of each network's
  16 inventory records and of its carrier shape record passed. The separate
  Python postchecks of runs 20, 22 and 23 and the Python test suites run for
  these repairs used a native extension built with plain cargo, not the
  project's maturin build, and are engineering evidence; the byte-only pair
  comparison needs no native extension. The pair ran no packet capture, no
  production wheel qualification and no complete release campaign. The four
  predeclared results of the pair, each reported on its own:

  1. Raw rule: FAILED. `operator.json` had 3,573 and 3,574 bytes, because five
     validators' stdout byte counts crossed 100,000, and 635 restricted rows
     differed in length: 11 SoraNet ticket-revocation files, 32 Sumeragi safety
     records, 16 tiered-state manifests, all 512 tiered-state chunks, 32 lane
     frames and 32 snapshot generations. The public block wire, the carrier
     block wire and the canonical block stores had equal lengths on both
     sides. Each validator's safety-record and lane-frame size multisets were
     equal on both sides.
  2. Carrier shape: passed, with no mismatch.
  3. Inventory structure: passed, with no mismatch.
  4. Settlement-state structure: passed, with no mismatch in 32 snapshot
     generations and 1,808 rows.

  The tools at `22775493de` reported three structural passes for runs 22/23.
  Those checks were subsequently found incomplete. The current paired check
  refuses their v1 carrier records, so the three passes have not been
  re-established.

  The raw rule is the specified criterion, so this pair is also a failed
  differential. The three structural passes do not cancel that failure, and
  one pair cannot rule out a smaller systematic signal. Two earlier runs with
  the same fixes except the repair of defect 14 are not part of the pair: its
  `left` run (run 20) passed, and its `right` run (run 21) stopped before a
  scan verdict on defect 14. These results were produced by the tools at
  `22775493de` and stand as recorded. The stored records of this pair are
  version 1 carrier records, so with this revision's tools they fail the
  single-side validation and the paired structural checks are refused for
  them.

- Leakage harness, N=3, on 2026-12-07, after the fixes to the structural
  checks and to defect 14 described above: one `left` run (run 24) and one
  `right` run (run 25) on fresh networks with one test executable, a harness
  rebuild from `447cb721aa` plus every harness repair above, not the measured
  test executable. Each passed its in-process canary scan of every source
  class above, with the same inventory counts as runs 17 and 18, and each side
  passed the release runner's single-side validation of its version 2 carrier
  record and its 16 inventory records. Its separate Python postchecks used
  the same plain-cargo native extension. Like the earlier pairs, it ran no
  packet capture, no production wheel qualification and no complete release
  campaign. The four predeclared results of the pair, each reported on its
  own:

  1. Raw rule: FAILED. `block-wire.bin` had 25,041 and 24,983 bytes. The
     carrier transaction had equal lengths, and the 58 bytes lie in the signed
     block's fourth top-level field; in runs 17 and 18 a 58-byte difference
     was one skipped-leader public key in the block's consensus certificate,
     and the cause in this pair was not established. `operator.json` had 3,575
     and 3,573 bytes, because four validators' stdout byte counts crossed
     100,000. 651 restricted rows differed in length: the carrier block wire,
     10 SoraNet ticket-revocation files, 32 Sumeragi safety records, 16
     tiered-state manifests, 496 tiered-state chunks, 16 canonical block
     stores, 48 lane frames and 32 snapshot generations. Each validator's
     safety-record and lane-frame size multisets were equal on both sides.
  2. Carrier shape: passed, with no mismatch.
  3. Inventory structure: passed, with no mismatch, including the grouping of
     digest names.
  4. Settlement-state structure: passed, with no mismatch in 32 snapshot
     generations and 1,808 rows.

  The raw rule is the specified criterion, so this pair is also a failed
  differential, and the three structural passes do not cancel that failure.

At this revision no paired real-process leakage differential has passed, and
the release criterion is unmet.

Open work, not an adopted criterion: a prospective leakage criterion as an
independent review proposed it. Adopting a release criterion is the owner's
decision. The proposal:

- Four results, each reported separately: the raw rule, carrier shape,
  inventory structure and settlement-state structure.
- Exact length equality only for format-proved fixed fields and frames under
  equal public parameters: fixed-width digest and signature encodings, fixed
  output slots and padded envelope classes, fixed-width storage descriptor
  frames for the same entry identities and count, and fixed-schema event and
  query projections where the writer guarantees the lengths; that guarantee is
  established before any other row is added. A carrier transaction's length
  can be required for matched topology, leg count, instruction and encoding
  profile. Whole signed blocks, journals, ticket lists, variable-width operator
  JSON, full decimal snapshots and tiered chunks have no such guarantee.
- Raw differences kept and reported for every class, with the complete raw
  length distributions and per-role lengths.
- A size-only observer pre-registered before the runs, with its features, the
  public covariates and the allowable effect size.
- Independently seeded `left`, `right` and same-side networks, randomized
  within interleaved host and time blocks, with matched route and public
  workload and recorded block composition.
- Production-quality, independently sampled secret openings.
- Networks as the independent unit of analysis.
- Blocked permutation tests of label association, and a prespecified
  equivalence interval or held-out distinguishing-advantage bound, with
  adequate power and multiplicity control. A failure to reject an association
  is not equivalence. If conditioning on public context is claimed, what an
  observer of lengths alone can infer is reported as well.
- Deterministic tests of exact invariants kept separate from that statistical
  result. Neither a same-side control nor the structural passes changes any
  recorded raw failure.

These runs show route-loss, hold and restart behaviour on real processes for
N=3 only. They include no persistence-cut, abort or expiry trial, no Commit
request under registration lag, no other N and no release seed matrix, no
packet capture and no passing left/right differential, and they
are not a release qualification: the release runner's complete validation,
the smoke-campaign gate and the fault reporter were not run, and the test
executable is not the measured one.

### Leakage and performance

Capture Torii, restricted/public P2P, block wire, Kura/merge artifacts,
snapshots, queries, events, logs, and telemetry. Plant account, asset, amount,
memo, and capsule canaries in multiple encodings. Differential runs in which
only secrets change must preserve public shapes and traffic counts; only
cryptographic values may differ. Publish the residual metadata listed above.
`scripts/private_settlement_leakage_audit.py` enforces this with byte-level
canary scans, exact public file/size/JSON-shape comparison, and mandatory paired
V1 traffic-count manifests covering Torii requests/responses,
public/restricted P2P packets, blocks, queries, events, logs, and telemetry.
Its report binds the canary manifest, every scanned artifact, and both
traffic-count manifests by byte length and SHA-256.
The restricted source archive also carries a separately raw-bound registration
checkpoint for every validator, captured only after the exact registration
transaction reaches state-resolved finality. Independent replay requires the
checkpoint height to lie within that validator's retained observation interval,
the financial ledger to remain byte-identical to baseline, the same complete
`1 + 8N` replicated lock on all validators, no local locks on global validators,
and one exact five-row local leg lock on every member of each participant
committee. State responses must be canonical compact JSON and every Iroha hash
literal must have a valid checksum; syntactically shaped but noncanonical or
checksum-corrupted evidence is rejected.
Canonical account and asset canaries are expanded into their protocol-native
I105-controller and asset-UUID byte encodings as well as ordinary text, integer,
hex, Base64, URL, and JSON representations. The real loopback capture is split
by the exact per-run Torii, public-lane P2P, and restricted-lane P2P port
manifest with `scripts/private_settlement_capture_split.py`; packet payloads and
timestamps are copied unchanged into canonical pcapng surfaces, and an empty
declared channel fails closed. The unfiltered classic pcap is retained as an
owner-only `restricted_packet_source`; final capture provenance binds its exact
bytes, the canonical port manifest, and the raw `tcpdump` stderr. Validation
reparses the capture statistics, requires a nonzero capture with no kernel
drops, rejects truncated/fragmented packets, scans the complete raw capture for
canaries before filtering, and reconstructs all four published pcapng surfaces
byte-for-byte from that retained source.

Non-packet evidence is retained once more in an owner-only
`restricted_audit_source` archive. Its canonical rows preserve the exact source
bytes for block wire, queries, events, operator/coordinator logs, telemetry,
Kura/merge/snapshot inputs, the storage inventory records, the carrier shape
record, and all 16 peer atomicity observations. Confidential sidecar records
are exported files of the `kura_artifact` group and are listed in the storage
inventory records; there is no separate confidential-DA capture. Replay
verifies each public digest projection against those raw bytes. Atomicity
replay additionally requires a common byte-identical baseline
and terminal state across every peer, bounded nondecreasing heights, no baseline
or terminal staged locks, and exactly the expected N=3 pool/root/nullifier/
output/receipt transition with no partial visible or spendable state.
The DOI-bundle verifier independently requires those bindings to cover every
archived public and restricted capture, Kura/merge and snapshot artifact,
query/event/log/telemetry record, both retained raw-source archives, and both
traffic-count manifests; a clean report from another capture set cannot satisfy
the gate. It reloads each archived capture-provenance response and reruns the
release runner's complete raw-pcap, restricted-source, and atomicity validator
against the archived left/right directories. It also reloads the canary
manifest and independently rescans every archived privacy surface, so a
digest-rebound report with suppressed findings still fails. A separate
canonical differential-pair manifest binds the left and right artifact paths,
kinds, lengths, and SHA-256 digests for every required privacy surface. The
verifier requires the declared left/right roots to contain exactly that paired
archive inventory and loads every pair itself. Public/fixed-shape surfaces must
have equal byte lengths and JSON shapes. The entropy-bearing raw pcap and
restricted-source archive are explicit whole-file size exceptions; instead the
verifier requires equal packet link types and per-packet length sequences, equal
restricted row identities, and equal lengths for the restricted fixed-shape
groups. Changing a same-size public field name, a packet boundary, a
capture-provenance claim, or an unpaired differential file cannot be hidden by
rewriting summary reports and their digests.

Qualification requires at least five actual warmups on each persistent network
session contributing measurements, and at least thirty measured bundles for
each profile/N across independent network seeds on pinned hardware. Report
p50/p95/p99 with confidence intervals
for proof, upload/availability, auditor response, committee verification,
Prepare QC aggregation, all-Prepare registration finality, Commit QC
aggregation, financial finalization, and end-to-end latency, plus throughput,
CPU, RSS, network bytes, proof/receipt size, and storage growth. Transparent AMX
is the control. The first release publishes its measured envelope; later releases fail
when p95 regresses by more than `max(10%, 3 MAD)` or p99 by more than 20% against
the signed baseline.

`scripts/private_settlement_benchmark_report.py` validates the raw JSONL matrix
and emits deterministic bootstrap intervals. The final release verifier parses
the retained raw samples again, regenerates every p50/p95/p99, MAD, and
deterministic confidence interval, and requires the published measured-run and
seed identities, stage/resource shapes, counts, and passing regression result
to match exactly. Every raw sample and the generated report bind the same full
release commit, archived hardware-description digest, stable hardware-profile
digest, and exact N-specific configuration digest, so results from another
build, host profile, network configuration, or altered summary cannot be
relabeled. The stable profile is the canonical hash of the validated host,
operating-system, kernel, architecture, CPU/core, memory, storage, network,
clock, power, and virtualization fields; only the release-specific commit,
collection timestamp, and validation marker are excluded. This lets a later
candidate carry its own commit-bound hardware artifact while still proving that
it ran on the same pinned environment. Later-release regression comparisons
reject a baseline captured with a different stable hardware profile,
configuration matrix, or benchmark requirements before applying the p95/p99
thresholds.

A wallet fetches at most one native finality proof at a time from its
validator. A read can reserve the entire default finality working set.
The next read overlaps local verification and durable publication of the
preceding height. Each read still consumes one unit of the original budget.
Errors are observed in height order and a failed publication cannot advance
the authenticated cursor. For a fresh successor the wallet can export the
checkpoint from the same authenticated proof witness before releasing it.
A different proof at the same height still undergoes independent verification.
An enclosing decoder budget retains both original validation passes and charges.

The three-leg happy-day diagnostic joins all three authenticated auditor
reads, checks each view against the original durable wallet material, then
runs the three approval requests concurrently. Both phases join every worker
and report errors in leg order. Approval remains a prerequisite for Prepare.

The ignored `atomic_private_settlement_n3_benchmark_cadence` test runs the
same three-leg happy-day workflow with the protocol-default one-second
cadence signed in genesis and in each participant policy. The correctness
and restart tests retain four seconds. Both happy-day runs verify the
original carrier, collect all sixteen validator observations and check
idempotent replay without restarting validators. The `read_only_restart`
test checks the original receipt, fee, finality and ledger across sixteen
serial restarts without resubmitting the payment, even if a read fails.
The harness reads each peer's prefix in intervals of at most sixteen heights
under the same response byte limit and requests the target proof separately.
Record the cadence and exact entrypoint with every observation.

Separate ignored tests in `atomic_private_settlement_latency.rs` compare
matched transparent and private transfers, vary the number of data spaces
(2, 3, 4 or 8), and dispatch up to eight private bundles together. They use
fresh networks at the one-second benchmark cadence. The two- and three-party
matched fixtures need public home data spaces for direct asset registration.
They record their economic vectors. The larger and concurrent cases keep
mixed visibility, pay for CBDC registration and record separate case digests.
One genesis factory authors both the normal and funded topologies. Installing
a second factory clears previously set parameters, so a test authenticates
the original fee policy from the funded genesis block.
Before dispatch all replicas must agree on the final funding height.
Each wallet obtains fresh authenticated context inside its timed call.
Concurrent wallets use distinct validator endpoints in topology order,
starting with the same peer as the single-wallet case. They share one fee
sponsor and one Rayon pool. Each has a proving worker, with up to three
additional helpers shared by the process. No failed wallet call is resubmitted.

The current consensus driver rejects a transparent transaction spanning
multiple physical routes. Keep that observation as a failed matched control.
The separate `transparent_global_three` diagnostic uses new global asset
buckets, a distinct settlement ID and fresh owner signatures. It retains
the three primary amounts and the sponsor reimbursement. Its one-route
time cannot estimate the cost of privacy across data spaces.
The transparent controls check owner grants through the sponsor's signed
effective permissions, read exact scoped balances at a stable committed
height and check transaction inclusion in each peer's authenticated history.
Each peer supplies its own verified exact quorum. Cross-peer agreement
requires identical certified context (block and execution result), header,
executed wire length and hash, and original transaction entrypoint. Local
certificates may use different authorized signer subsets. The original
first peer's complete frame is retained for byte counts and replay checks.
A missing balance counts as zero only for typed absence of the requested
holding and a matching registered account. Concurrent bundles have
disjoint pools and wallets, a shared payer for carrier fees, and one proving
pool. Each registration balance must reflect whole carrier charges within
the pending batch. The final debit must cover exactly two carriers per bundle.
The batch clock includes dispatch and ends after matching receipts and
authenticated finality from every peer. Once receipts agree, each peer's
history is authenticated from signed genesis once for this batch. Only the
requested blocks are retained, bound to the peer identity and process ID.
Each distinct target still requires its own native finality response,
original quorum and signed transport observations. The private wallet return times use
the same origin. These exploratory observations are excluded from registered
latency percentiles, throughput and release qualification.

Both matched profiles keep domain creation, domain transfers and the session's
read permissions in genesis. Each attempt uses fresh accounts. Before timing,
the sponsor registers each source and recipient, transfers one signed fee
maximum in XOR to each source, registers its asset and mints its scoped balance.
Each instruction uses a separate paid transaction. The reimbursement uses the
first source's original consent. This keeps the account-registration gas for
all attempts out of the same genesis block. The single-route control also
registers both ends before funding.

The builder checks signed bootstrap for two, three, four and eight participants,
including eight attempts per session. Sixteen participants still exceed the
eleven-input limit for validator funding and stake. The matched definitions
have public homes in `universal` with balances in the participant data spaces.
These cases do not qualify a restricted home on a global root.

Each registered private attempt runs the public wallet operation once for all matched
legs, including the three legs in the primary profile. It stages the funded wallet authorizations before the ready boundary.
The timed call opens its original authenticated context, constructs proofs and moves
the funds. Independent auditors receive the original durable availability certificates,
read the promoted capsules and submit approvals to each governed committee. A wallet
refusal ends the attempt. Independent peer observers read balances and pending receipts
without delaying the next wallet step. Timing ends when the wallet returns the SDK-verified
financial receipt. The harness then confirms every peer serves that exact receipt.
During the existing signed RS16 postcheck, each authenticated native history
must contain one successful Register followed by one successful Finalize for
the bundle. The former must match the durable wallet transaction and entrypoint
hashes. The latter must match the original SDK transaction, height and charge.
The two network outputs must each debit the fixture sponsor under the signed
Nexus fee schedule on the fixture's universal data space and lane zero.
All peers must agree on the certified registration decision
and both fee receipts. The independent balance and no-third-charge checks remain
mandatory.

The preparation clock includes authenticated context reads, proving and
durable publication. Availability ends at observation of all promoted capsules.
Auditor response spans the first capsule observation through the last approval.
An independent auditor attempts the first capsule read immediately. While
waiting for promotion it checks for wallet completion and the original
deadline before every pass. The first delay is 10 ms. Subsequent delays
double with a bundle-specific offset up to 320 ms. A longer typed admission
delay takes precedence within the remaining time. This pacing applies only
to authenticated capsule reads. The one-call observer checks an authenticated
quorum and then the exact Collecting view at each pinned endpoint before
the single approval fan-out. Validators may report different authenticated
heights. The fourth member must have promoted the original material because
the observer subsequently checks proofs from every member. The protocol's
approval quorum is unchanged.
Committee verification spans the independent all-member proof reads. Prepare spans
the wallet’s durable availability checkpoint through its durable Prepare certificates. The registration
and Commit clocks use completion of the original journal steps. Concurrent leg
intervals and committee observations can overlap.

Both profiles require positive stage durations. The worker times the entire
attempt and records `elapsed_ms` in whole milliseconds, rounding down. The
end-to-end interval retains fractions and must be less than `elapsed_ms + 1`.
The worker waits for both measurement acknowledgements. The adapter's interval
from `ready_received_ns` through `resources_finished_ns` must fit within that
same worker bound. End-to-end time must fit from `baseline_published_ns` through
`finished_received_ns`, allowing eight binary64 units in the last place of the
interval in milliseconds. The adapter records `begin_written_ns` after sending
the start signal, so the timed call can already be running by then. Replay
compares durations from each monotonic clock independently.

The session validator subtracts the consecutive Prepare, registration, Commit
and financial-finality durations from end-to-end time to recover the time to
durable availability. That checkpoint must lie between completion of preparation
and the last promotion observation. Both independent observer spans must fit
between the checkpoint and the verified receipt. These bounds allow binary64
rounding of the separately measured intervals (eight units in the last place
of end-to-end time). They do not add overlapping observations.

Benchmark execution uses one mandatory V1 terminal envelope. It binds the exact
request ID, nonce, request-byte digest, commit and participant count before the
request moves into the Rust worker. Its outcome is either a complete successful
measurement, a bounded worker failure, or a typed exhausted completion deadline.
Only existing declared stage deadlines produce `timed_out`; diagnostic strings
and transient polling failures do not classify a timeout. Failure and panic
terminals are published durably before the worker's unsuccessful exit is
preserved. They contain no successful measurement payload.

The Python adapter retains `evidence/benchmark-protocol/rust-result.json` and
`adapter-outcome.json` even after a nonzero Rust exit. Missing terminals remain
incomplete; malformed, substituted or contradictory terminals are invalid.
Successful publication requires the exact two-file transport inventory and a
response matching the retained Rust measurement. The pure protocol checks live
in `scripts/private_settlement_attempt_accounting.py`; they do not confer
release qualification.

The planner freezes the outer deadline and all seven Rust deadline budgets in
`benchmark_accounting`. `register-scope --campaign <id>=<plan> --output <scope>`
registers the complete ordered campaign set before execution. `execute` requires
`--scope` and `--campaign-id`; its only output locator is
`<scope-parent>/campaigns/<id>`. A durable start binds scope, campaign, exact plan,
request and nonce; a retry cannot overwrite that locator or replace its outcome.
The execution timeout comes from the frozen plan, without an execution override.

Every accepted benchmark retains `benchmark-sample.json` before the next job.
Its acceptance record binds exact sample and response bytes. Canonical JSONL and
CSV rows carry `attempt_id`; identical workload coordinates from different
registered campaigns remain distinct. Destination publication I/O is a typed
job-invocation failure, without asserting that a financial settlement rolled back.

`account-scope` authenticates every registered campaign and its quiescent closure,
including process closure for preceding fault/leakage jobs. It rechecks retained
record bytes, metadata, missing records and directory inventories after collection.
The shared pure reducer requires exact successful-row joins and computes
`planned = not_started + attempted` and
`attempted = succeeded + failed + timed_out + incomplete`. It preserves separate
profile/N/warmup cohorts. Missing authoritative terminals remain incomplete;
malformed or contradictory evidence is rejected. Campaigns must share source,
hardware and declared deadlines, including unsuccessful predecessors.

`close-unstarted` exclusively claims a registered campaign directory and retains
the original frozen plan and all transitive input bytes before closing it as
`not_run`. An existing or partially prepared execution directory cannot be
reclassified through this command. Missing process outcomes require recovery;
elapsed wall time does not establish quiescence.

`execute` publishes `campaign-artifacts.json` after its own completed closure.
`finalize-scope --scope <scope> --qualification-campaign-id <id>` requires all
registered campaigns to have complete accounting and selects one completed
campaign for the fault/leakage evidence. It reconstructs every retained request
from its canonical frozen plan, replays accepted measurement semantics, and
archives the exact controlled records below `accounting/campaigns/<id>`.
The `benchmark_scope`, `benchmark_accounting_record`, and
`benchmark_accounting_report` artifact kinds are mandatory. The release verifier
requires the exact controlled inventory and independently recomputes the counts
and statistical report from these original records. Failed predecessors and
accepted samples preceding a later failure remain in the same registered scope.

The reporter requires the registered scope; benchmark JSONL rows alone cannot
produce a report. Statistics use successful measured jobs, while public job
accounting separates measured and warmup cohorts and includes failed, timed-out,
and unstarted jobs. The paper importer exports only those aggregate counts and
statistical summaries after complete canonical release verification. It does not
export attempt identifiers, diagnostic text, canaries or retained request data.
The diagnostic `account-scope` command alone does not qualify measurements or a
release. Synthetic accounting tests are not empirical benchmark evidence.

The per-job adapter refuses benchmark requests. The release runner uses
`build_benchmark_session_plan` to assign contiguous warmup and measurement
attempts to each profile, N and seed. Adjacent counterbalanced profile pairs
share an economic workload commitment. The [native session owner](../integration_tests/tests/nexus/atomic_private_settlement_session.rs)
starts one network and coordinator for the session. Each successful attempt
must receive durable acceptance of its exact records before the next dispatch.
Failure stops the session. Process shutdown and exit evidence belong to the
session closure. The reporter resamples complete session groups, preserves
empty groups and undefined replicates, and conditions quantiles on successful
measured attempts.

The [matched workload](../integration_tests/tests/nexus/atomic_private_settlement_matched_workload.rs)
specifies N primary payments and one sponsor reimbursement. The transparent
control requires payer consent to the complete `SettleAtomic` intent. Both
profiles still require restricted-home registration on the global root,
the control requires multi-route admission, and larger topologies exceed
the signed bootstrap budget. Qualification requires actual matched executions
with common initialization, finality and convergence windows, proof-worker
resource records, complete sampling and workload-attributed network bytes.
Measure sustained throughput separately from single-bundle latency.

### Release artifact

Focused suites, workspace tests, strict clippy, format verification, ten strict
randomized seeds, two-hour soak, serial privacy-release checks, release
inventory, reproducible build, SBOM, and every real-network matrix must pass.
Archive raw CSV/JSON, exact configurations, sanitized captures, plots, logs,
manifest hashes, commit id, hardware description, threat model, protocol
argument, limitations, and independent audit reports in a DOI-backed artifact
for the BCK26 paper.

Validate the final, already-published artifact with
`scripts/private_settlement_release_evidence.py <bundle>/release-manifest-v1.json`.
The V1 manifest binds every file by byte length and SHA-256, rejects unlisted
files and symlinks, and requires the exact real-network participant/loss/crash
matrix, four-validator 3-of-4 committees, ten randomized seeds, a two-hour
soak, benchmark sample minima, reproducible-build/SBOM evidence, a complete
independent-audit scope, an auditor key-custody/rotation report, and a canonical
DOI. Focused/workspace tests, strict Clippy, format verification, SDK,
inventory, ten-seed randomization, two-hour atomic soak, and serial
privacy-release gates are structured V1 reports bound to the exact source
commit and to distinct separately archived operator transcripts; a one-line
placeholder cannot satisfy them. Reproducible-build evidence must contain at
least two distinct builder/environment records that produce byte-identical
archived release binaries, and the CycloneDX 1.5/1.6 SBOM must bind the same
commit and SHA-256 hashes. The hardware description is a commit-bound structured
record and derives the stable hardware-profile binding used for cross-release
benchmark comparison. The configuration manifest must bind every archived
N=2,3,4,8,16 configuration used by both the fault and benchmark matrices. This
verifier deliberately does not manufacture or waive any of those external
results.

The release inventory is derived, never ratcheted to a literal count. The
candidate producer must first prove a clean `HEAD`, index, and worktree, then
archive the raw Git commit object, canonical recursive
`(path, mode, object_type, object_id)` tree rows, the exact binary source path
list, the deterministic `iroha-workspace-source-seal-v1` archive, and the
candidate `Cargo.lock`. The verifier hashes the raw commit object to the
release commit, reads its tree header, reconstructs that root tree from the
rows, derives the file count, compares the path list byte-for-byte, streams and
rehashes every regular file or symlink in the source seal to its Git object,
checks gitlink shape, recomputes the full-permission workspace manifest, and
requires the sealed `Cargo.lock` bytes to equal the separately archived
lockfile. Missing, unexpected, or changed paths are reported by name; two
matching self-reported counts cannot satisfy the gate.

Both the producer and the independent verifier resolve the complete archived
symlink graph before acceptance. A target that is lexically in-root but escapes
after another archived link is followed, a cycle, `.git` traversal, or a
Windows-drive/backslash target fails closed before any link is materialized.
Valid deeply nested inventory paths are reconstructed iteratively rather than
through the host language's recursion stack. The source manifest and every
structured command-gate report are reread through a stable bounded file handle
and authenticated against the exact artifact digest and length at the point of
JSON parsing. Exactly one archive, raw commit, lockfile, path list, source
manifest, and release-inventory report may appear in a release bundle.

Generate those source artifacts from the final clean checkout before assembling
the DOI bundle:

```sh
python3 scripts/private_settlement_source_evidence.py \
  --repository-root . \
  --bundle-root /absolute/path/to/release-bundle
```

The command refuses an output directory inside the checkout, any staged,
unstaged, untracked, or unmerged source, an existing destination, non-canonical
tree rows, or source identity drift during capture. It publishes
`evidence/source` by one directory rename only after repeating the source and
inventory checks. Add every artifact declaration printed in its JSON result to
the final release manifest; the final verifier remains the authority for the
complete DOI bundle.
