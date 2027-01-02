# Native application polls v1

Application polls are experimental public-choice, anonymous-credential
polls. Their results have no effect on Parliament, runtime selections,
settlement, custody or contract execution. The proof profile is the candidate
row in `iroha_parliament_ballot_proof`. This feature grants no additional
qualification to any proof profile.

## Selection and storage

The governed addition `iroha.governance.application_polls.v1` rebinds
`iroha.set_key_value`. It retains the wire interface. The signed global
foundation `runtime_sccp_testnets_private_payments_polls_foundation_v1`
selects this owner from genesis alongside the testnet bridges, private
payments, signing keys and signed vault deposits. To prepare that foundation
use `iroha taira seat-parliament` with the operator public key and
`--sccp-testnets --private-payments --application-polls`. With
`--sccp-token-registration` as well it signs
`runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1`, which adds
the [token registration](sccp.md) and selects the same poll owner. Taira uses
`--application-polls=ml-dsa-65` instead, which needs `--sccp-token-registration` and signs
`runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1`. Its poll
owner is `iroha.governance.application_polls_mldsa_threshold.v1`: an account can enroll only
with an ML-DSA-65 key and by its own signed transaction. Genesis needs validators that all vote
with ML-DSA-65, the threshold beacon and the signed XMSS keys of every seat, and every enrollment
and every ballot check the committee of their own epoch. The installer checks
the bound selection and the signed `parliament_ballot_v1` capacity after signing.

Either the application owner or anonymous Parliament makes the global
ballot entrypoint available. They share verifier capacity. Application
polls alone create no Parliament attempts, authorize no Parliament action
and grant no new power over the bridges. A root with the original owner
retains ordinary account metadata semantics. The application instruction
requires the selected unrestricted owner. The compact boards and results
are native durable-state entries under `sc/application_poll_v1/`. Raw IVM
programs cannot access the `sc/` namespace. A contract caller's scope always
has its address digest in the second segment.

A self-directed account metadata write with selector `app_poll_register_v1`
carries a JSON string of exactly 416 lowercase hex digits. The 208 decoded
bytes contain an application deployment digest (32), subject digest (32),
opening and closing times (two unsigned big-endian u64 milliseconds), then
a public credential commitment (128). The first 80 bytes form the descriptor.
Applications must derive and authenticate both digests themselves.

The session is SHA-256 over the UTF-8 bytes of `iroha.app.poll.v1`, the raw
network ID and descriptor, concatenated in order. The first enrollment opens
a board keyed by lowercase session hex. Before opening, at most 100 distinct
account IDs may each register one distinct nonzero commitment. Registration
proves account authorization. Possession of the corresponding secret is
checked at voting time. Account uniqueness cannot guarantee human uniqueness.

## Execution and limits

The wallet must sign one sole, direct enrollment instruction. A contract,
trigger or mixed batch cannot register a credential. The signed custom
parameter `application_poll_stamp_v1` is an integer in 20..=22, initially 22.
A missing or invalid parameter refuses new polls. Each poll freezes its
difficulty at first registration. Later settings affect only new polls.
The installer checks for exactly one such parameter and the specified
runtime and Parliament budget in the signed genesis.

Registration is open to anyone with an account. A person can have multiple
accounts, so these results need not represent a population. An unusable
commitment still occupies its seat. Opening must be within 30 days of
registration, and voting lasts at most 90 days. A day is 86,400,000 ms.
Each signer can occupy at most 16 live or retained seats across all polls,
one per poll. The network has 65,536 such seats. Only a successful enrollment
charges either counter and reserves space for the complete accepted entry
and retained result. Ballots never compete for that space. Each board
occupies one key, bounded at 128 KiB for all 100 seats and entries. There
is one expiry key per board, one counter per active signer and a total.
No path stores the proof body in World.

At most 200 registrations can succeed in any rolling 24 hours of ledger
time, at most four per account. A modulo-200 cursor addresses up to 200
records, each an eight-byte big-endian millisecond timestamp followed by
the 32-byte account digest. A registration checks the next slot and scans
the bounded records for its owner. Slots are reusable at age 86,400,000 ms.
Only a successful registration advances the cursor. Retirement does not
restore the daily quota. One full poll uses half a day, and as few as 50
accounts can exhaust the day. Accounts need not represent distinct people.

Each 24-hour enrollment cohort permits at most 200 accepted frames over
its lifetime, or 200 × 233,455 = 46,691,000 bytes before block overhead.
This is an amortized storage bound for accepted votes. Votes from several
cohorts can arrive on the same day. The limit is never applied to an
already registered voter's ballot.

Every ordinary global block takes up to four due boards from the ordered
expiry index. A board starts with its opening as expiry. It cannot open
with fewer than three seats. The third registration moves that deadline
to seven days after closing. Eligibility uses authenticated parent time to
prevent a timestamp jump from removing a poll open at proposal. The block journal releases
the counters and removes the board and index, inspecting at most 400
accounts. No execution step consults old blocks. A closed session cannot
be reopened since the original opening is in the session hash and past
openings fail enrollment.

The sorted bytewise list of 3–100 commitments is sealed at opening. The poll
ID is SHA-256 over the UTF-8 bytes of `uranai.taira.sealed.v1`, session and
the concatenated list. The 64-byte `BallotScopeV1` contains session followed
by poll ID. Existing Parliament boards always have precedence. Use the
canonical V1 envelope and authorization with the raw scope in place of the
Parliament context for the stamp. In the candidate proof, derive the body
digest from the session and the proposal digest and policy hash from the
poll ID. Derive the credential scope using `uranai/taira/advisory/v1`,
proposal digest, body digest and sealed list digest. Codes 0, 1 and 2
denote first choice, second choice and abstention.

The browser benchmark used the packaged worker's actual Wasm operation 6
in Chrome on an M3 Max, continuing the same public nonce interval at each
16-bit hit. The measured cumulative wall times for 1,246,296, 4,213,634,
16,870,697 and 268,442,046 attempts were 1.139, 3.737, 15.437 and 246.698 s.
Normalizing to the expected work and assuming a phone four times slower
gives the following estimates. These are means, not deadlines. Actual
search lengths vary. The worker stops after 16 times the expected work.

| Bits | Desktop mean | Estimated phone mean |
| --- | ---: | ---: |
| 20 | 0.96 s | 3.8 s |
| 22 | 3.72 s | 14.9 s |
| 24 | 15.35 s | 61.4 s |
| 28 | 246.69 s | 987 s |

On a mixed root, reserve at least half of the worst-case block slots for
Parliament. Application ballots use at most the rounded-down half. Charge
one verification and the envelope size plus 12,864 context bytes to the
shared block budget. Separate pending limits, verification slots, ingress
and negative caches keep application traffic from consuming Parliament's
reserved capacity. Invalid proofs may be remembered only for matching
authorization and roster. Any local refusal remains a local refusal.
For disk planning every included frame, even one rejected at execution,
costs 233,455 bytes before block overhead. A three-reservation block fits
at most 700,365 such bytes. At one block per second that is up to
60,511,536,000 bytes/day plus headers, outputs, certificates and storage
overhead. A 100-vote poll alone contributes 23,345,500 accepted frame bytes.
Old blocks must remain available at an archival public server.

A block is invalid if it carries a ballot whose nullifier its parent already
stores, or if the parent time has reached the closing.
Execution checks the network, scope, profile, frozen stamp threshold and
proof afresh. A valid proof outside the half-open window is rejected
before duplicate checking. A selected poll that is restricted or rebound
between proposal and execution also yields the outside-window rejection
after verification. Truly unknown scopes remain invalid. A missing or
foreign owner disables the application route. Each accepted nullifier
appears once. Append the choice, nullifier, SHA-256 of the complete canonical
envelope, height and input index in execution order and increment one count.
The envelope stays in the committed input. A quiet chain shows closure only
after its next block. A submission right at opening can need another try.
A server restart can lose queued votes. Check for inclusion before retrying.

## Compact result and public verification

The SHA-256 result commitment binds these bytes in order.

1. UTF-8 `iroha.app.poll.result.v1`, session, poll ID.
2. One byte each for stamp bits, seat count, and each of the three counts.
3. For every accepted entry in arrival order, big-endian u64 height,
   big-endian u32 network input position, one choice byte, 32-byte receipt.

Only boards with accepted votes leave a result at
`sc/application_poll_v1/result/<session>`. Its 54-byte header contains the
two times, difficulty, seat count, counts, result commitment and number
of distinct registration blocks. Ascending registration heights followed
by vote heights are delta-coded from zero as unsigned base-128 little-endian
integers, with a similarly encoded input index immediately after each vote
height. The first and last heights are recoverable. Even allowing ten bytes
for every height and five per vote position, the value fits 2,554 bytes
(54 + 25 per enrolled seat). No holder or individual commitment remains.
The original signed history carries all enrollments and votes. The offline
four-seat Taira opening rehearsal admits only its original one-contract
state. It refuses a source with these records. It is separate from normal
snapshot restoration. A new network ID cannot own the old ballots.

POST one canonical Norito frame to `/v1/gov/anonymous-ballots/polls`.
Use `application/x-norito` without wallet credentials. HTTP 202 acknowledges
ingress. The Parliament POST is separate. GET
`/v1/gov/anonymous-ballots/polls/{session}` for the compact state projection.
The JSON envelope contains version, session, height, time_ms and poll. All
binary fields use lowercase hex. A missing board and result give null.
The poll includes opens_ms, closes_ms, stamp_bits, seats, counts and root.
The active record also gives sorted commitments and entries, each
`[height, position, choice, receipt]`. A retired result gives first_height,
last_height and roster_pages instead.

GET `/v1/gov/anonymous-ballots/polls/{session}/pages/{page}` without a
wallet. Pages 0–49 carry up to two consecutive canonical frames and entries.
Pages 50–99 recover the retired roster, up to two distinct registration
blocks at a time. Every page names its session, number and view height.
The server checks authenticated execution and successful output rows.
Independent pools allow 16 state reads and four page reads. The permit
follows the response bytes to transport retirement. At admission an
absolute deadline starts for the response (20 seconds for state, 60 for
a page). Expiry closes that HTTP connection even if the client has made
partial progress. A blocking query retains its permit until it exits.
Successful writes cancel the timer when the last byte owner drops. HTTP 429
means retry later. HTTP 410 identifies unavailable history. No partial
response counts as a successful recount. No endpoint selects by nullifier,
account or receipt.

Fetch all pages sequentially. On a live board use only the exact prefix
covered by the initial tally. Sort the recovered roster and check the full
commitment, every envelope digest, network, scope, ordered position, proof,
nullifier uniqueness and totals. A substitute, missing entry or missing
history fails verification. A browser still needs independently authenticated
state or a validating node to authenticate completeness against a dishonest
server presenting a different self-consistent snapshot.

Enrolled accounts, public choices, block positions and the running tally
are public forever. The experimental proof hides the link from choice to
credential among the enrolled accounts. A unanimous vote by everyone
discloses every choice. The receiving server sees network addresses.
Reusing the same address across enrollment and voting or revealing a
receipt can identify a voter.

## Reproduction

The native and browser interop test uses an isolated signed genesis.
Build the `iroha_core` test program with `runtime,telemetry,iroha-core-tests`
and the following client command from the Uranai checkout. It checks signed
enrollments, three signerless inputs, certified execution, fresh Wasm
verification before and after retirement, and replayed state commitments.

```sh
IROHA_POLL_TEST_BINARY=/absolute/path/to/iroha_core-test \
  npm run test -w @uranai/web -- test/ballot-genesis.test.ts --maxWorkers=1
```
