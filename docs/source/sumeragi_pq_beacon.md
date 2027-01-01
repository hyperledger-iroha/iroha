# Post-quantum epoch selection for public Stock settlement

## Current boundary

The [public profiles](../../specs/kagami_profiles.md) use NPoS.
The [epoch rule](../../specs/sumeragi.md#governed-npos-reconfiguration)
requires a pulse in the penultimate block of each scheduling epoch.
On the deployed public profiles the pulse is a threshold BLS signature. Authenticating a validator
with ML-DSA-65 during key generation changes who can sign the four kinds of
ceremony messages. It leaves the threshold group and pulse unchanged.

| Decision | Current source of authority |
| --- | --- |
| Global candidate admission | Incumbent generation or scheduled target algorithm, validator consent, possession proof and stake |
| Election for E+2 | Eligible primary-lane stake at the committed cut, native voting suite, election seed and canonical peer order |
| Preparation and replacement | Incumbent-certified boundary, complete original credentials, readiness of every target seat and the resulting context |
| Randomness | The installed threshold BLS session, its roster and the committed parent of the pulse slot |
| Strict Stock policy installation | Signed ML-DSA-65 genesis, either fixed native ML-DSA voting or the signed PQ beacon protocol, independent execution and witness rosters |

The [voting upgrade](../../specs/sumeragi.md#10-validator-set-changes-chain-parameters-and-epochs)
preserves the signed genesis and verifies earlier BLS votes under their original authorities.
The supplementary verifier follows the certified transition and keeps its independent key
assignments. A later ML-DSA committee cannot establish a post-quantum trust root retroactively.

The [Taira-only testnet policy](stock_replay.md#taira-testnet-policy)
explicitly trusts the threshold BLS election beacon and the original BLS
certificates through a pinned handoff. Its later ML-DSA-65 voting,
execution and witness quorums do not remove this dependency. Production
keeps the strict policy. Qualifying NPoS for that policy still requires
randomness the wallet can authenticate independently of BLS.

## Signed PQ beacon protocol

The new `PqV1` path is under qualification. It covers the ceremony, the
native certificate reader, the execution voter, the archive and the Stock
wallet. The deployed Taira and Minamoto policies still use threshold BLS.
No change to an archive, local configuration or wallet file changes the
protocol of a signed genesis.

A founding Global NPoS chain selects `PqV1` with exactly one signed
`sumeragi_pq_beacon` custom parameter whose JSON value is `"v1"`.
Use [the constructor](../../crates/iroha_data_model/src/sumeragi_finality/genesis.rs)
when authoring the signed instructions. The genesis signer and voting
committee use ML-DSA-65. The first epoch needs at least four heights.
The authorization hash has a distinct beacon tag. Retention, cancellation
and full replacement must preserve it. An existing BLS history cannot
select this mode through an epoch transition.

### One draw

Let B be the last height of epoch E, with n = 3f+1 validators in canonical
voting order. All challenges are domain separated. The slot binds network,
native instance, complete epoch context, generation, authority, E and B.
It does not vary with leader view, retransmission or QC signer subset.

1. Each recipient signs its ML-KEM-768 key for this slot with its incumbent
   ML-DSA key. Each dealer samples one symmetric bivariate polynomial of
   degree at most f in each variable. A field word contains 48 parallel
   GF(256) elements. Seat i receives the coefficients of F(i+1,Y). The
   dealer signs an ordered upper triangle of SHA3-384 commitments to
   the pairwise evaluations, including the diagonal. The cross-point
   construction draws on [SodsMPC, section VI](https://eprint.iacr.org/2020/1346.pdf#page=9).
   The Sumeragi protocol and its composition require separate review.
2. The [ceremony](../../crates/iroha_core/src/sumeragi/pq_beacon/ceremony.rs)
   encrypts each padded row under ML-KEM-768, labeled HKDF and
   ChaCha20-Poly1305. The binding covers the table, seat and registered
   key. A recipient checks its entire row against all n commitments and
   durably retains the encrypted original before issuing a receipt.
   Secure custody includes separately retained private keys and protection
   against local rollback. An owner that loses them cannot regenerate
   the original by creating another key or another polynomial.
3. At B−2 the native Global header signs a 48-byte commitment to one
   bounded canonical freeze. It selects exactly 2f+1 distinct dealers,
   each with exactly 2f+1 distinct valid receipts. The freeze frame is
   capped at 6 MiB. Receipts establish availability. Only the original
   verified B−2 decision authorizes honest disclosure for that table.
4. At B−1 the proposer reconstructs **all** selected contributions from
   f+1 distinct receipted rows per dealer. The opening frame is capped
   at 512 KiB. The verifier checks all cross-points and interpolates each
   F(0,0). It hashes the contributions in dealer order with the certified
   parent. Independent domains derive E+1 leader and E+2 election seeds.
   The exact 112 control bytes are the 48-byte pulse followed by the two
   32-byte seeds in that order. The choice of opening panel is excluded.
   A withholding dealer has no option to drop its contribution after B−2.
5. The incumbent signs B. Its successor context must use the certified
   leader seed. Any new committee preparation must use the certified
   election seed. B+1 is the first height owned by that successor.
   A missing contribution or pulse provides no alternate election rule.

### Verification and publication

The [portable native verifier](../../crates/iroha_data_model/src/sumeragi_finality.rs)
checks the original certificate, header phase and boundary uses. A certified
claim alone does not prove the draw. The [execution verifier](../../crates/iroha_data_model/src/sumeragi_finality/pq.rs)
requires both original sideframes in order. It checks the freeze before
advancing at B−2, reconstructs at B−1, compares all 112 bytes and releases
the retained table. Different valid panels for the same signed control
produce the same execution vote. Missing, out-of-phase or altered frames
cannot advance a prefix.

[Local publication](../../crates/iroha_core/src/sumeragi/pq_beacon/handoff.rs)
binds the retained table and opening to the original native decisions.
The execution publisher looks first in its bound archive. During
catch-up it can use the original node's private committed evidence.
The verified decision carries the frame and the publisher preserves it as
`archive/beacon-{height:020}.norito`. A missing expected file keeps the
worker waiting. A public mirror has no signing or policy authority.
The [Stock history reader](../../crates/iroha_wallet/src/stock_evidence.rs)
carries one optional public frame on the matching successor. Each page
commits atomically. A failed page leaves the prior approval and verifier
unchanged. [Read-only replay](../../crates/iroha_wallet/src/stock_beacon.rs)
uses the same verifier without wallet access. The wallet must still
authenticate the exact session row, execution keys and independent witness
quorum before approving a payment.

### Measured public evidence

On 18 December 2026 the [largest signed fixture](../../crates/iroha_data_model/src/sumeragi_finality/pq_beacon/tests.rs)
used 31 ML-DSA-65 seats, 21 dealer tables and 441 signed receipts.
The reconstruction panels included seats 0 through 10 and 10 through 20.
Both recovered the same draw. Canonical frame sizes were as follows.

| Public record | Bytes |
| --- | ---: |
| Qualified table at B−2 | 2,546,273 |
| Complete opening at B−1 | 250,153 |
| Signed H2 block in the fixture | 267,783 |
| H2 result preimage | 173,367 |
| H2 CommitQC | 69,723 |
| [PQ rotation result preimage with three full rosters](../../crates/iroha_data_model/src/sumeragi_finality/commitment/decode_budget_tests.rs) | 501,819 |

The last row leaves 22,469 bytes of the 524,288-byte limit. The result
projection encodes the tagged ML-DSA public key as a single byte sequence
and preserves the original possession proof. No extra roster, field or
larger result limit is implied by these measurements.

At activation each target seat signs its exact preparation identity,
network and position with ML-DSA-65. The preparing epoch rejects mixed
readiness and closes admission at B−2. [Election reconstruction](../../crates/iroha_core/src/sumeragi/epoch_election/pq.rs)
checks the original native execution tips at B−2 and B−1. It uses the
earlier view for candidate keys, stake and policy, then checks the later
view for custody, the retained schedule and the parent anchor. A mandatory
penalty may remove the prepared target's custody. In that case the next
epoch retains the incumbents and cancels the preparation. The ranking
still uses B−2. Only a seat missing its signed readiness proof is deferred
from the next draw and marked for renewal. A cancelled attempt with all
signatures does not exclude its entire roster. PQ seats have no threshold
credential prerequisite. The opening block cannot promote an unready target,
voluntarily cross the frozen minimum or rewrite candidate bindings.

### Native execution and replay

The [launcher](../../crates/irohad/src/pq_launcher.rs) attaches a
[local inbox](../../crates/iroha_core/src/sumeragi/pq_beacon/inbox.rs)
before recovery. On a signed `PqV1` genesis, `iroha3d_pq` starts a
[supervised worker](../../crates/iroha_core/src/sumeragi/pq_beacon/live.rs).
It waits for native recovery before participating. It checks the current
Global schedule, local key, applied height and signing status before dealing.
Direct authenticated peer connections carry recipient registrations,
encrypted deliveries, signed custody receipts, qualified tables and public
evidence. Make every incumbent reachable over the native peer network.

The [wire format](../../crates/iroha_core/src/sumeragi/pq_beacon/live/wire.rs)
uses network message 21 on the restricted transaction gossip route.
Canonical packets of at most 64 KiB carry the slot, boundary, object kind,
byte offset, total and body. A request has zero total. Its body is empty
except when requesting a specific freeze by its exact 48-byte control.
A peer can return a checked copy of that proposal even after a view change.
The marker grants no right to release private rows. A response advances a contiguous transfer by at most 48 KiB. Each poll
requests missing data again. A stalled partial transfer expires after
eight seconds. The worker authenticates completed objects independently.
Ciphertexts go only to the registered transport seat. A receipt is counted
once under its signer after verification against the dealer's own table.

Store the entire private `pq-finality/beacon-custody/` directory on
owner-only, rollback-protected storage. The `keys/` child contains raw
ML-KEM secret keys for the dealer and recipient roles. The `deliveries/`
child holds encrypted originals, registrations and pins. Protect backups
as signing material. Keep both children away from public mirrors. A lost
key requires restoration of the original. Restoring a recipient row after
the freeze is independent of the dealer key. Neither a missing file nor
a stale backup is permission to deal again. Software pins detect partial
loss and corruption but cannot detect a rollback of the entire operator.

Private custody holds a bounded number of rounds. `rounds.norito` lists each
round before its first key exists. When State applies a boundary and the worker
starts the next round, it keeps that round and the last finished one. It removes
the keys and deliveries of older listed rounds. The ledger durably raises its
floor before the first removal, and a round at or below the floor never opens
again. An older State beside the same custody therefore cannot deal twice. Back
up the ledger with the keys and deliveries. Losing it loses the floor. A record
that cannot be removed, for example because a backup tool holds a second hard
link, stays listed and is retried at the next round. Rounds that were completed
before the ledger existed are not listed and stay until the operator removes them.

The staged public frames of a removed round leave `pq-finality/beacon-inbox/`
at the same time, provided that the committed archive holds both certified
originals. A frame that cannot be removed delays only its own round, and other files
in that directory are left alone. The archive itself is never pruned.
A restart that replays a finished round checks the certified originals from the
archive and stages no second copy.

The worker publishes the public freeze and opening as canonical
`beacon-{height:020}.norito` files in `pq-finality/beacon-inbox/`.
Each checked alternative is retained by height and control for view changes.
Only the native history cursor can authenticate the decision that selects
the frame in `pq-finality/beacon-committed/`. Keep the originals through
replay. After all incumbent voters retire, a running node can still ask
a connected peer for the locked freeze by its exact control or the opening
for the certified parent. This uses one extra transfer at a time. The
receiver pins both the peer and declared length, discards transfers after
eight seconds without progress and rotates through peers. It checks the original roster, signatures, control and
parent locally. Peers outside the roster cannot request private deliveries
or contribute recipient rows.

After applying B−1, even a non-signing observer drives its local inbox at
B. The inbox checks the native certificate and the exact header control
before archiving the opening. It retries on missing evidence or a busy
State view. This lets the observer finish the B−1 execution archive when
the next client is waiting for that receipt before submitting a B
transaction. It gives the observer no signing role in either committee.

A cold start needs the original public history locally before native recovery.
Offline `--check-replay` reads only committed or exact control-pinned frames
with an isolated Kura copy. It cannot issue signatures or open custody.

The [staging API](../../crates/iroha_core/src/sumeragi/pq_beacon/staging.rs)
is local to each State. It stores one replaceable candidate and one
generation-bound funded election. These are public inputs. Nothing here
owns a dealer key, authorizes release, or replaces the native decision.

1. The local ceremony or a peer supplies the complete candidate.
   `State::stage_pq_freeze` checks it against the next native slot.
   The producer emits its 48-byte marker. A validator checks the exact
   ordered proposal and the table before voting. An unavailable matching
   table is a local retry. An absent or malformed marker is invalid.
2. After authenticating the actual B−2 decision, retain the selected
   table and release only the receipted rows it authorizes. Stage a
   complete verified panel with `State::stage_pq_opening`. The producer
   emits the 112-byte draw. Each validator recomputes all three outputs.
   Both phases run without an installed threshold session or BLS partial.
3. At B, `State::stage_retained_pq_election` reads the B−2 rows
   from the original State undo overlay. Both native tips and the parent
   root must agree. The keyed case needs consecutive authenticated
   publications. The World accumulator case recomputes the full root.
   The overlay is discarded without applying it. A separate path,
   `State::stage_pq_election`, takes an isolated original B−2 replay
   and checks a cold capture against the same parent root. A B−1
   snapshot alone cannot reconstruct the prior publication, so the
   snapshot writer skips that height. The committed checkpoint policy
   can still name it. Startup passes over such a checkpoint and
   restores the next older generation, or replays from genesis if there
   is none above the history boundary. B−1 supplies the
   active prestate, budget and application barrier. Each proposal
   re-admits the same election into its execution pool. Failure to admit a proposal leaves the checked
   election intact. A different State generation requires fresh staging.
4. On cold replay, independently verify and restage the public inputs in
   order. Retain the exact private deliveries for custody recovery. A
   signed control by itself cannot substitute for a missing public frame.

### Funded race check

On 18 December 2026 the [native paid race](../../crates/iroha_core/src/state/keyed_state/game_session_retention/tests/paid.rs)
used four test validators, two three-unit stakes and one-unit fees.
The H4 freeze and H5 opening were 43,000 and 1,437 bytes in that run.
The incumbent quorum retained its committee at H6. A nonparticipant
submitted settlement at H7. Slot zero received six units with no pending
claim. The [operator and Rust wallet](../../crates/iroha_cli/src/stock_operator/tests/funded.rs)
verified six exact transaction receipts. The local JavaScript SDK
independently replayed the same public files through a loopback mirror.
A fresh desktop reader verified the H6 award and the H7 receipt and
checked both slots for an unpaid balance. The SDK and desktop tests each
rejected altered H4 and H5 pages without advancing. The Core recovery
test removes the two temporary proposals and replays from the retained
originals. This run used an in-process ledger and disposable keys.

From the Sora Cars checkout run `npm run test:stock-pq-wallet` with
`IROHA_JS_NATIVE_DIR` set to the verified local-unit directory produced
from the matching Iroha checkout. The command also expects the sibling
`iroha-demo-javascript` desktop checkout. It generates fresh artifacts
for the test and deletes its temporary directories on completion. The
operator supplies the policy SHA-256 before publishing the mirror.

### Rotation and recovery checks

Run `cargo test --locked -p iroha_core --lib -- sumeragi::pq_beacon::`
for the ceremony and funded replacement tests. The rotation test uses
four bonded candidate accounts, four successor readiness signatures,
fresh operator homes and three epochs on a local certified chain. It
checks H12 activation, H13 voting by the new seats, the new committee's
first draw, replay from genesis and reopening both execution signers.
At H18, cancellation suspends all four seats from future draws on both
the running and replayed chain. At H19 one owner pays to renew eligibility
using its peer's ML-DSA signature on the H18 block hash. Only that seat
becomes eligible again. All four bonds remain in escrow.
The retiring publisher waits for a locally authorized assignment at H12.
The incoming publisher also checks a conditional assignment which did
not take effect at H6. See the [operator handoff](sumeragi_pq_archive.md#install-operator-pins-and-run).

On 19 December 2026, `npm run test:stock-pq-network` in Sora Cars
passed on four local daemons with newly provisioned operator homes.
They activated keyed State at H6 and H11, retained authority at H8,
cancelled an unready committee at H16 and agreed on the settled record
and execution root at H17 after a validator restart. All four incumbents
remained in office. A Rust reader checked both draws. The JavaScript
reader authenticated the six receipts from H12 through H17 over a local
mirror. A fresh desktop process reconstructed the six-unit award at H16
and checked settlement and both claim balances at H17. Both readers
rejected altered evidence without advancing. They use the same native
verification implementation with separate cursors and pins. The browser
did not sign the entries in this run.

Use the matching local SDK and desktop checkout as above. Both network
commands build the daemon, test and CLI offline and use the executables
reported by Cargo. They require Python 3.11 or newer for the execution
vote relay. Set `IROHA_STOCK_PYTHON` to its absolute path.

The separate [eight-process rehearsal](../../integration_tests/tests/native_game_sessions/stock/operator/rotation.rs)
passed on 19 December 2026 with `npm run test:stock-pq-rotation`.
Four incoming operators registered bonded candidates at H2–5 and
signed readiness at H9–12. A preapproved incumbent published its H16
vote before the other three installed their paired assignments. The
test authenticated that vote against the final decision. H16 activated
all four replacements. One incoming and one retiring process restarted
before H17. The successor committee produced a freeze and opening at
H22 and H23. All eight archives agreed through H24. That decision cancelled
the exact second preparation from H16 because the earlier signatures did
not cover it. The incumbents continued serving.

The game and desktop readers separately started at H1 with the H17–24
witness policy. The desktop rejected an H17 page when H16 was missing.
This test used a disposable schema pin for history verification only.
It used funded transactions for candidate admission and readiness.
The 19 December tests used separate chains for the race and the replacement.

### Browser race across a handoff

Run `npm run test:stock-pq-browser` in Sora Cars with the same local SDK,
desktop checkout and Python interpreter, plus Playwright Chromium. The
[paid handoff test](../../integration_tests/tests/native_game_sessions/stock/operator/rotation/race.rs)
uses eight processes and twelve-block epochs. All operators approve the
conditional assignments before startup. The separate rotation test above
exercises installation while running.

| Height | Required evidence |
| --- | --- |
| H2–5 | Four accounts register bonded candidates after genesis |
| H6–15 | Four incumbent attestations for each keyed State change, activation at H10 and H15 and the H12 election |
| H16–19 | Four incoming signatures on that exact preparation |
| H20–23 | Browser Open and Join, second driver's paid Join, browser Start and the second freeze and opening |
| H24 | Browser checkpoint and certified transfer of all four seats |
| H25 | Restarted operators follow the new quorum and a fresh witness panel authenticates the unchanged terminal record |
| H26 | An independent payer settles and all eight replicas show the six-unit credit and empty reserve |

The incumbent policy covers H20–24. The successor covers H25–36. Both
readers start from signed genesis and must reproduce the original H24
digest. A missing H24 decision cannot be replaced with a vote from H25.
The publisher opts in to releasing the H25 review with the H26 receipt.
The game fetches both from the public mirror. The desktop also tests
[policy renewal](stock_replay.md#operator-publication), reopens the old
receipt and verifies the relayer's transaction through its read-only
settlement API. Neither lookup changes the renewed H25 position.

On 20 December 2026 (JST) the combined test passed on two fresh networks.
Each run withheld one execution vote endpoint from the relay. All eight archives contained
the certified H23 opening before Chromium submitted H24. One outgoing
and one incoming operator restarted after the transfer. All replicas
then agreed that the winner gained six test XOR, the other driver's
balance was unchanged and custody had no remaining reserve. The desktop
used scripted consent and then a fresh process without a spending key.
The wallet and game use separate readers with the same native verifier.

The disposable network and transaction identifiers distinguish the two runs.

| Network ID in hex | H26 settlement transaction |
| --- | --- |
| `7b1263ead11d3a08cf46abc0a53668f1c422f968f6a1864869823e1b42eee68f` | `890cbc8b393ab3c40139c3255ae0f05f1a2452be9dba7c5a0f4b4f15689b79c3` |
| `6d5cb25e0de9af2e9e08ec106b9fd8c0afadaeaa1f47c3eccb077c0e9e86cf23` | `2738924f5fffa924f0f9ee93c24c4cf1861d517deb6aad6cff75de289936bd1d` |

### Limits of the evidence

The [Lean model](../../formal/lean/Sumeragi/PqBeacon.lean) assumes authenticated
receipts, binding cross-points, degree-bounded interpolation and eventual
delivery of all honest retained rows. At most f seats are faulty in the
fixed committee for the slot. Every admitted dealer therefore has at least
f+1 honest holders. Every admitted set includes honest contributions.
The model addresses conditional recovery and agreement across panels.
It does not establish secrecy against adaptive compromise, secure erasure,
unpredictability under concurrent executions or cryptographic security of
the composition.

The daemon rehearsals ran on one machine using disposable keys.
Operator approvals and the witness policy were provisioned locally.
Before deployment, audit the construction independently. Repeat the
handoff across independent hosts under faulty withholding and partitions.
Exercise cold custody restoration and recovery from the authenticated public
archive, and observe bounded retention over many epochs on real peers. Repeat the paid race on the intended
deployment profile. The tested checkpoint executed before the policy
expired. Recovery of an approval that executes only after its original
witness interval has expired remains unqualified.

## Replacement criteria

A candidate must specify a complete protocol for generating and checking
one output, including its corruption assumptions. A useful research reference
is [Rubato, sections III–V](https://opencryptology.org/2025/1041/versions/20260428T172000Z.pdf).
It combines asynchronous complete secret sharing with an ordering protocol.
The paper assumes eventual delivery between honest nodes. Sumeragi needs
a concrete mapping to its own commit order, bounded recovery and a public
evidence format. The reference alone establishes none of those properties.

1. Bind the protocol and parameters in signed genesis. The exact network,
   incumbent generation, epoch context, roster, session and slot must identify
   the same attempt in the daemon, recovery journal and offline verifier.
   No local switch or mirror response may select the primitive.
2. Freeze the set of contributions and the parent before opening the slot's
   randomness. Show that the result is unique under every permitted order of
   deliveries, missing faulty participants and valid reconstruction subset.
   A hash of whichever votes arrived first can vary by signer subset.
3. Keep transcripts and released outputs separate. A checkpoint must recover
   the original contributions and the original slot after a restart, with no
   repeated disclosure or fresh draw. Define the proof of erasure or limit
   the stated corruption model accordingly.
4. Preserve the scheduling barrier. The pulse at B−1 binds its committed
   parent. The exact incumbent quorum certifies B. Only applying B installs
   the B+1 authority. Use distinct domains for leader scheduling and E+2
   selection. Cover retention, cancellation and complete seat replacement.
   An unavailable pulse cannot create an empty block or authorize a fallback.
5. Carry sufficient public evidence for an independent verifier starting at
   genesis. Derive both seeds again and compare the certified context and
   frozen preparation. Test every proof page boundary and recovery from a
   retained wallet position. Preserve previous approvals on failure.

## Qualification

Three transport limits need rehearsal with actual signed data.

* A 31-seat ceremony has 1,984 identity signatures. At 3,309 bytes per
  signature and two bytes per encoded byte element, these account for
  13,130,112 bytes before the remaining transcript and transaction fields.
  The default 10 MiB transaction budget cannot fit them. Fresh Kagami
  ML-DSA NPoS localnets size the transaction and decompression limits at
  genesis using the configured committee ceiling. The block and signed
  availability bounds stay fixed. At 31 seats the resulting limit is
  16,711,680 bytes, leaving 64 KiB of a 16 MiB block for other framing.
  The [31-seat local test](../../crates/iroha_core/src/beacon/ceremony_tests.rs)
  measured 14,760,594 bytes of public state and 14,909,046 bytes for the
  signed installation with 21 approvals, one ML-DSA-65 payer and an XOR
  Nexus fee limit. The test measures the wire encoding. It neither quotes
  a fee nor executes the transaction. Confirm admission and execution
  under the target chain's signed limits before deployment. The local
  configuration leaves existing chains unchanged.
* Torii reserves the configured finality working set before reading
  committee status. The GET retains no signed request body. The
  seven-phase split includes the actual reservation controls in the
  decode allowance and retains the full reservation through delivery.
  The response cap still applies. The default ordinary query allowance gives only about
  5.5 MB for the pending session. The finality allowance admits a single
  32 MiB canonical source and a response of about 53 MB at the default
  settings. Complete ancestry, decoding, both attachments and output
  encoding must also fit. Check this with the actual status response.
* A 31-seat ML-DSA certificate needs 21 signatures. At 3,599 ordinary
  heights those signatures alone take over 238 MiB. The
  [committee reader](../../crates/iroha_core/src/validator_committee_evidence/pages.rs)
  accepts [ordered pages](../../crates/irohad/BEACON_BOOTSTRAP.md#collect-and-verify-paged-rotation-history)
  from signed genesis. It carries the authenticated schedule, parent and
  authority across page boundaries under cumulative byte, count and
  allocation limits. The [phase cursor](../../crates/iroha_core/src/sumeragi/native_journal/pages.rs)
  verifies every successor since the selection observation, including on
  restart. Each journal and the evidence containing the last journal must
  still fit 64 MiB. The default 65,536-block cumulative limit includes all phases.
  For longer histories supply an explicit cumulative block budget while
  retaining the 65,536-block maximum for each page.
  Qualify the actual 31-seat status, phase bundles, recovery time and
  allocation budgets before deployment.

The [local history test](../../crates/iroha_core/src/sumeragi/native_journal/tests/page_tests.rs)
executed 86 signed 768 KiB log transactions after ML-DSA genesis with
four fixed validators. The verifier authenticated 87 heights in 22 pages
of at most four blocks and 4 MiB each. The run on 17 December 2026 used
75,663,477 canonical journal bytes and charged 972,004,468 cumulative
Norito decode bytes. The latter counts allocation requests across the
walk. Peak resident memory and a full NPoS rotation require separate
measurements. The [selection and custody tests](../../crates/iroha_core/src/validator_committee_evidence/tests/paged.rs)
use an incumbent-certified NPoS fixture with the current BLS beacon.

```sh
cargo test --locked -p iroha_core --lib -- validator_committee_evidence::tests::paged:: sumeragi::native_journal::tests::page_tests:: --include-ignored
```

Exercise 4, 7 and 31 seats at minimum. Measure full wire frames including
canonical byte framing, memory at the original allocation owner, worst-case
transport and verification time, and the on-chain cost of installation.
Run with delayed messages, partitions, restart after each phase, exhausted
allocation budgets and up to f missing seats. Include a successful handoff
and cancellation. Repeat with independently provisioned publishers.

A release rehearsal must use the public profile's actual genesis and
authority change mechanism. It must cover a browser entry, the final
checkpoint, a fee payer outside the race, direct settlement and deferred
claims. Require agreement between native Core, the independent history reader
and the signed wallet before supporting that profile.

The integration points are the [pulse producer](../../crates/iroha_core/src/sumeragi/epoch_beacon.rs),
[epoch selection](../../crates/iroha_core/src/sumeragi/epoch_election.rs),
[offline verifier](../../crates/iroha_data_model/src/sumeragi_finality/beacon.rs),
[history verification](../../crates/iroha_data_model/src/sumeragi_finality.rs)
and [Stock eligibility](../../crates/iroha_data_model/src/sumeragi_finality/pq.rs).
