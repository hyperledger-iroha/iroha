# Kaigi final V1 authorization and retained state

This is the implementation-coupled specification for the first-release Kaigi
cutover. Core, model and SDK integration is being validated; the source changes
are not a deployment qualification. Current evidence and outstanding release
gates are recorded in [privacy_first_release_closure.md](privacy_first_release_closure.md).

## Security statement

Private Kaigi proof-bearing actions prove knowledge of a full canonical nonzero Pasta Fp
blinding and bind the exact authenticated ledger context. Transaction signers,
original participation accounts, roster commitments, mutation counts/timing,
and the submitted duration/gas tuple are ledger-visible. This relation does
not claim anonymous transaction submission, hidden roster membership, hidden
billing amounts, or attestation of an encrypted media log.

The circuit uses the same deterministic Pasta Poseidon construction on every
host. Its canonical identity adapter hashes complete canonical Norito identities
with the shared native BLAKE3-256 canonical frame owner and frozen
`native.commitment.blake3-256.frame-v1` semantic profile. The identity type
retains exactly 32 raw bytes as four full u64 words, without field reduction
or a ledger Hash marker. The Kaigi protocol and distinct account/call roles are
explicit frame fields. It includes every multisig
member, weight and threshold; display prefixes, aliases, low-word projections
and field reduction are not identity adapters.

Multisig construction orders complete public keys by canonical algorithm name
and unsigned key bytes. External I105, Norito and JSON policies must already
carry that exact order, V1, distinct members with nonzero weights, and a
reachable nonzero threshold. Decoders reject malformed policies instead of
normalizing them into another identity. The canonical member-count capacity
is 65,535 (u16); the shared `multisig-accounts-v1` fixture generator includes
all eleven signing algorithms and a 256-member account.

## Wire and circuit catalog

`KaigiParticipantCommitment` contains only `commitment` and
`KaigiParticipantNullifier` contains only `digest`. Both fields, and each usage
commitment, have type `KaigiAuthorizationScalarV1`: exactly 32 little-endian
canonical Pasta Fp bytes. Zero is a valid public output; values at or above the
modulus are rejected. These fields never pass through `Hash` or its reserved
marker bit. JSON uses exact 32-byte arrays. The removed alias and issuance-time
fields are rejected, including empty or zero-valued instances.

The authorization circuit ID is `pipa-r/pasta/kaigi-authorization-v1`, with
schema `kaigi-authorization-v1`, domain size `k = 12`, and exactly one instance
column containing these 25 rows:

| Rows | Meaning |
| --- | --- |
| 0–3 | Genesis-derived network bytes as four little-endian u64 limbs |
| 4–7 | Complete native call identity as four u64 words |
| 8–11 | Complete native original host identity as four u64 words |
| 12–15 | Complete native original subject identity as four u64 words |
| 16 | Ledger-owned participation sequence |
| 17 | Closed action: host create 0, join 1, leave 2, host end 3 |
| 18–21 | Action-specific pre-state digest as four little-endian u64 words |
| 22–24 | Commitment C, action nullifier N, authorization A |

Host actions require subject = original host and sequence zero. Join and leave
require a different subject and a positive sequence. C binds network, call,
host, subject, sequence and private blinding. N binds the same identities and sequence to the
action, without a blinding or caller-selected nullifier seed. A binds the entire context,
including action and the pre-state digest, to C, N and the same blinding. The framed sponge
constrains domain, length, terminator, padding and persistent capacity state.
All integer words are range checked to their complete u64 range. Each native
digest bit is retained by the injective u64-to-Pasta representation.

Core recomputes rows 18–21 and checks the instruction's `roster_root` against
that same digest. Host create binds the empty roster and host end binds the full
current roster. Join and leave bind one original participant's standing. Iroha's
marked BLAKE2b-256 `Hash::new_from_chunks` hashes this concatenation.

```text
"iroha:kaigi:participation:v1\0" || network || call || host || subject ||
u64_le(sequence) || u64_le(action) || presence || active_commitment
```

The prefix ends in one zero byte. Each identity occupies its exact 32 bytes
from rows 0–15. Join requires vacancy, encodes a zero presence byte and omits
the commitment. Leave requires a live entry, encodes a one byte and appends
the stored C's 32 canonical field bytes. Core checks the participant's lineage,
sequence, eligibility, nullifier and standing against the current record. The
same public column and authorization relation bind the recomputed digest.

The usage circuit ID is `pipa-r/pasta/kaigi-usage-v1`, with schema
`kaigi-usage-v1`, domain size `k = 12`, and one 21-row column: network 0–3, call
4–7, original host 8–11, pre-root 12–15, ledger segment 16, positive duration
17, billed gas 18, stored host C 19 and usage commitment U 20. Segment is u32;
other integer limbs are u64. It proves the same host C opening established by
host create. U binds this complete context and private opening. Core compares
every row against trusted state and the signed usage instruction.

Both families use native PIPA-R over Vesta with generic backend `pipa-r/pasta`
or their exact circuit-specific registry label. `NativePipaRProofV1` carries the
canonical public scalar vector and native transcript. The registry key is Core’s
canonical Norito `CompiledVerifyingKeyV1` containing the exact compiled descriptor
and processed VK bytes. Processed bytes alone do not bind transcript and public
schema, so raw key carriers are rejected. Retired Halo2 labels and transcripts
are rejected.
Both families require the full canonical outer circuit ID, exact public-input
schema, canonical `OpenVerifyEnvelope`, empty auxiliary bytes, exact proof
column dimensions, and the matching compiled circuit/key geometry. A trailing
zero instance row is rejected. Governed keys must be active, include a gas
schedule and nonzero proof-size bound, and match the envelope key commitment.
`proofs.kaigi_authorization_vk` of the committed `zk_validity_policy_v1`
parameter selects the sole authorization key for all four actions;
`proofs.kaigi_usage_vk` selects the distinct usage key. Both are chain policy,
set in genesis or by an authorized `SetParameter`, never node configuration. Retired per-action
configuration and roster circuits are not aliases. Unit tests and production
use the same verifier; the mock-verifier feature has been removed.

## Lifecycle and ownership

A call's permanent identity is its genesis-derived network and canonical
`KaigiId`. Create rejects an existing call, including an ended call. Protected
native metadata cannot be overwritten or deleted through generic metadata
instructions, and the containing domain cannot be unregistered while it retains
that state. Reusing the call name cannot create a second proof incarnation.

Room admission and proof policy are independent. In an authenticated room (the
default), the host signs an artifact-free `JoinKaigi` targeting the participant
to invite them. Only the participant's own signed join can change roster membership.
A successful join consumes one grant. A failed proof or storage write leaves the
grant intact. In a public room, an account can join directly unless the host
has removed it. A host-signed join lifts a public ban. Neither action emits a
roster update. A grant is a permission to join and reserves no seat.

The host cancels a pending grant or removes a participant with an artifact-free
`LeaveKaigi` targeting that participant. Removing an active private participant
advances its sequence and removes its commitment. No participant proof or
nullifier is attributed to the host. In a public room eviction also blocks the
lineage until the ban is lifted. The host's participant metadata holds at most
4,096 entries. In an active public room each occupied seat reserves one of
those slots. Eviction exchanges the seat for a ban, voluntary departure frees
its slot, and lifting a ban frees the decision slot. A public join that would
leave too few slots is rejected. Lifting a ban requires a registered current
target, so bans on unregistered accounts can reduce the remaining admission capacity.
Each decision key consists of `kaigi_admission_v1_` and the lowercase
hex canonical account digest, with JSON value `true`. The signer, target and
decision remain visible on the ledger. For an invitation with no retained
private seat, a change of account ID requires a fresh invitation.

Every call expires at creation plus 86,400,000 ms, saturating at the protocol
timestamp ceiling. Scheduled start is descriptive. All time checks use committed
block time. An early end takes the current block timestamp. At or after the cutoff
all other mutations stop and any registered signer may submit `EndKaigi` with
only the call ID. That transaction records the exact cutoff, releases outstanding
dependencies and cannot produce a host authorization nullifier. Until someone
submits it, an expired call retains its dependencies. Idle chains create no
blocks. Torii exposes the cutoff and distinguishes expired from finalized calls.

Private create requires C, N, the empty roster root and a real host-create
proof. Before expiry, host end requires the same stored host C and a distinct host-end proof
against the current root. A host signature alone does not replace either proof.
An active canonical rekey successor may exercise the original host's authority
with that private opening.

`KaigiRecord.private_participation` is a mandatory bounded ledger of complete
original `AccountId` values, current sequences and optional live commitments.
It is sorted by canonical account identity and validated against the complete
roster in both directions. A subject starts at sequence one, owns at most one
live C, and consumes its sequence on leave. The original account and advanced
sequence remain after departure. Rejoin uses the next sequence; rekeying or
alias reassignment cannot reset it. Join at the maximum sequence is rejected
so leave can always advance without overflow.

Voluntary join and leave require the unique registered active endpoint of
the participant as signer. Core resolves that component to exactly one
retained original subject and rejects the host component. Leave verifies the
opening of the exact stored C, then removes it atomically and appends its
nullifier. The public roster and authoritative ownership map provide membership;
the circuit makes no hidden Merkle-path claim.

While the call is active, the derived account-dependency index retains the
original host, every original private subject including departed subjects,
transparent participants and pinned relays. Snapshot reconstruction includes
current and undo projections. Current restored private owners must resolve to
unique registered endpoints; independent components receive independent lineage
work bounds. End releases active dependencies while retaining permanent call
history. Full rekey/undo/lifecycle qualification remains a release gate.

## Client flow

The ledger owns every public input, so a client reads them before proving.
`GET /v1/kaigi/calls/{call_id}/participation` is signed by the caller's account and
reports only that account's standing, from one committed state: the retained
original subject, the sequence, any live commitment, the roster root and the usage
segment. The signed `admission_granted` flag allows the CLI to check the invitation
or ban before generating a join proof. It never guarantees remaining capacity. It cannot be used to probe another account's membership. It reveals the
original host only to the host and to retained participants, so a first join takes
the host from the invitation. A private create binds the deterministic empty roster
root and sequence zero, so it needs no read.

`iroha app kaigi` runs this flow with `--secret-file` and proves locally. The file holds
one owner-only scalar, is created on first use, and is required again to leave or
end the call. Comparing the computed commitment with the stored one lets a wrong
secret fail before any proof work or fee. `iroha_core_zk::kaigi_client_v1` owns the
same construction for other Rust clients. JavaScript exposes
`generateKaigiBlindingV1`, `KAIGI_EMPTY_ROSTER_ROOT_HEX_V1` and the two proof builders.

A join or leave proof stays valid across changes to other participants. This lets
several people prove from one snapshot and submit independently. Each action
still requires an active call and current admission checks. A changed sequence
or commitment requires fresh standing and a new proof. The CLI submits each
member action once. A rejection still costs the full transaction fee.

Host end and usage bind the complete roster. The CLI checks standing again
before submission and retries stale host proofs with jitter, up to three paid
attempts. The signer can read `KAIGI_STALE_ROSTER_ROOT_ERROR_V1` or
`KAIGI_STALE_USAGE_CONTEXT_ERROR_V1` through the signed transaction-details
route. The public status route omits rejection reasons.

## Bounds and accounting

V1 allows at most 4,096 concurrent participants, 4,096 retained private subjects,
8,194 action nullifiers, and 4,096 usage commitments. Counts are upper bounds:
the encoded record must also fit the 1-MiB protocol JSON ceiling and configured
metadata limit, and for a private call that ceiling comes first. Each participant's
commitment, ledger entry, join nullifier and departure reservation take about 770 JSON
bytes with an Ed25519 account, so a private call fills at about 1,350 live participants,
or about 200 with ML-DSA accounts, whose literals are far longer. Rejoining and recorded
usage lower that further. A join past that point is rejected with "Kaigi call record is
full". History is never evicted to permit proof replay.

Private admission reserves one nullifier for every live departure and one for
host end. Every active record reserves 256 JSON bytes for end and an additional
256 per active private participant. All record updates preserve those reservations.
Departure or end releases its reservation. The budget covers the bounded scalar
nullifier, sequence growth and end timestamp/status.

Active public rooms also reserve space for all potential ban entries. A compact
entry costs at most 91 bytes including its separator. Removing a transparent seat
frees its quoted I105 account literal. A private eviction frees the 256-byte
departure reservation, writes no nullifier and removes a commitment. If the host
has no metadata map, the first ban also needs the quoted host key and three bytes
for the colon and braces. The first entry's unused separator covers a possible
outer map comma. The reserve sums each seat's uncovered cost and the part of the
first map insertion that even the smallest released seat cannot cover. A large
account still in the room cannot subsidize removal of a smaller account.

Usage duration, billed gas and segment totals use checked arithmetic. Governance
must consider retained active state when changing storage limits.

Each host report increments cumulative duration by at least one millisecond.
The total cannot exceed the time from creation to the executing block. The
current and undo snapshots check elapsed time at their own ledger tips, and
ended calls retain the earlier end bound. The only accepted total charge is
`ceil(total_duration_ms × gas_rate_per_minute / 60000)`, computed with a
128-bit intermediate. The instruction supplies the difference from the previous
total. A zero rate admits only zero charges. Restored totals obey the same rule.
Verification gas accounts for the proof and the authorization or usage circuit's
public rows on create, join, leave, end and usage. Execution fees are separate
from these host-reported amounts.

The Rust SDK supports [pairwise and group media](soranet/kaigi_over_soranet.md#membership-and-media-keys).
It derives a private roster's membership epoch from committed participation
sequences and binds the current signer lineages. Group speakers encrypt each
frame once. Every participant needs the current authenticated roster and
committed clock to detect revocation. The [certified private roster reader](soranet/kaigi_over_soranet.md#certified-private-membership)
verifies the domain and original signer rows at one Global block on a keyed
State network. It requires existing row grants. Transparent rooms and successor
signers still require independent membership evidence. The roster and timing
remain ledger-visible.

The Rust SDK's pairwise `KaigiMediaSession::acknowledge_usage` and `verify_usage_receipt`
support a separate participant acknowledgment of host-published media. Peers
supply independently observed durations and their own cumulative limits. The
signature binds the encrypted channel and peer pair, accepted frame sequence,
current segment, rate, previous totals, duration and resulting total. Both
sides require new frames and an advanced ledger segment before accepting
another receipt. Refresh the trusted snapshot after every accepted report.
This exchange does not make receipts mandatory on chain. A host claim alone
cannot establish delivery. No instruction selects a payee, exchanges gas for
an asset or debits participants. Do not settle on a usage summary alone.

Protected domain metadata holds the authoritative record. A live change still
decodes and re-encodes the entire record. The dependency check copies the prior
owners once and borrows the new owners, saving one account clone per new owner
compared with materializing both sets. A sorted merge checks every affected
index entry, including unchanged owners, and writes only the differences. A
private record validation sorts each of the live commitments and roster once.
Previously it sorted each twice.

The final snapshot validation decodes C call records once each, down from
2C + F full decodes for C records and F feedback rows. Each separate current
and undo index reconstruction also reads C calls instead of C + F. During
each pass the earliest and latest feedback timestamps per reported call
suffice to check every report against creation, expiry and termination.
This temporary map holds at most 500 entries, one per registered relay in the
worst case. The test `restore_decodes_a_call_once_even_with_multiple_reports`
compares Norito's allocation counter with one checked decode per stored row.

Earlier Apple silicon measurements with `cargo bench -p iroha_core --features
bench --bench kaigi` put a transparent join and leave together at about 1.4 ms
with 64 participants, 37 ms with 1,024 and 290 ms with 4,096. These baseline
figures relied on a per-thread memo of validated Ed25519 keys. The first read
on each thread still validates every key. A native authorization proof was
5,306 bytes and took about 24 ms to verify the first time. Proving took
250 ms on a quiet machine and about 850 ms on a heavily loaded one.

## Relay scope and remaining qualification

A manifest contains 3–8 unique ordered relays with positive weights and future
expiry. A relay descriptor has a positive bandwidth class and a suite-tagged HPKE
key: a two-byte little-endian suite identifier followed by the exact public key.
The identifiers are those of `norito::streaming::HpkeSuite`: `0x0001` is
ML-KEM-768 AuthPsk with a 1,184-byte key and `0x0002` is ML-KEM-1024 AuthPsk with a
1,568-byte key. Native admission and restoration reject any other framing, so the
relay fingerprint, which hashes the whole descriptor, also commits to the suite.
`KAIGI_RELAY_HPKE_PUBLIC_KEY_MAX_BYTES_V1` remains the 4-KiB wire bound that SDKs
check locally. V1 bounds registry and allowlist membership at 500 identities;
restoration rejects an over-cap registry. Registration, rotation, health reports
and removal authenticate the relevant active account lineage. Registration
creates or renews a one-hour lease in protected metadata under
`kaigi_relay_lease__`. Repeating the same descriptor at the same block time is
a no-op. A manifest must expire no later than the call and the earliest hop
lease. A host cannot extend an operator's lease. A relay's registered HPKE key cannot rotate
or be removed while a live call's unexpired manifest references it. An expired
manifest stops pinning the descriptor. The historical relay account remains a
dependency until the manifest is replaced, cleared or the call is finalized.
Restore checks route liveness at the authenticated block time for each layer.
Expired routes can retain historical keys. A retired relay cannot receive new
health feedback. Future manifest admission requires active registrations.

A host recovers from a failed relay by reporting its health and rotating the call's
manifest. Both are host-signed, and a replacement manifest is admitted only from
live registered descriptors. Participants learn of the rotation from the call event
stream's `relay_manifest_updated`, then re-read the manifest from the call view.

Nothing consumes the relay keys yet: routing over SoraNet remains disabled and its
trust model undecided, as [kaigi_over_soranet.md](soranet/kaigi_over_soranet.md)
records. Actual three-hop interoperability and transport recovery remain to be
qualified with that work. Circuit
and SDK unit results do not establish relay anonymity, hardware parity, an
external cryptographic audit, pricing/settlement assurance, or four-validator
release readiness. These gates remain open until their concrete evidence is
captured against the same final source and artifacts.
