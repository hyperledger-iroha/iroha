# Stock public replay and wallet verification

This first-release candidate adds a state-dependent Stock adapter to the
native game catalog. It supports free play and equal fungible stakes in
the ledger's fee asset. An independent relayer with a single-key
ML-DSA-65 account can advance a dispute, publish evidence or pay the fee to
settle. No validator secret, roster seat or special settlement permission is
needed to build the proposal. Normal transaction admission still applies.

## How a session becomes replayable

The [profile descriptor](../../crates/iroha_data_model/src/game/stock_profile_v1.txt)
pins the inputs to the native replay rules. The model and JavaScript SDK use
the first 32 bytes of SHA3-384 of that file with Iroha's low marker bit set
in the final byte. Run `python3 scripts/check_stock_replay_profile.py` to
detect drift. Only use `--write` when deliberately reviewing a new release.
A profile identifier is a commitment to code. It cannot establish that a
particular session or payout is valid.

### Entry and exit

For a positive stake, [Open and Join](../../crates/iroha_core/src/smartcontracts/isi/game.rs)
require the globally scoped asset from the original committed root fee
policy and the equal-winners-or-refund payout rule. Each driver signs the
session terms. Before a debit, Join validates the prospective roster, the
separate ML-DSA-65 controllers and gameplay keys, the manifest, the custody
address and the outstanding pool. Stock excludes resources and item wagers.

The exact compiled Stock adapter checks execution against the selected
ledger record. Its generic standalone proof flag stays false. Other
profiles still require qualification before accepting funds. Settlement,
expiry and claims use the original session asset and liability. They do
not repeat the fee-asset entry check. Transaction fees still follow the
active network policy.

A successful transfer during settlement empties the corresponding claim.
A deferred award remains backed in custody. Check the remaining liability
before requesting a separate claim. The wallet approves the full remaining
amount for the original slot owner only.

### Replay rules

The application ID uses the same derivation over the UTF-8 bytes of
`sora-cars/iroha/stock/v1`. The manifest selects one canonical track, two to
eight permanent slots, six ticks per batch and 8,100 ticks at most. The
participant data is a single cosmetic index from zero through five. Each
account and its distinct gameplay key must use ML-DSA-65. An invitation also
uses ML-DSA-65. This profile has no NFT or equipment path.

The [governed Stock addition](../../specs/runtime_upgrades.md#release-additions)
activates only at the session migration cutover. The installed
`CommitGameCheckpointV1` keeps the two-field `SignedGameCheckpointV1`.
`CommitStockCheckpointV1` carries `SignedStockCheckpointV1` with a required
`replay` byte vector. Migrated ordinary checkpoints and Stock genesis
carry an empty vector. A Stock certificate publishes one control byte per tick per slot,
in chronological order, then ascending slot order. Only the low six bits
are used. Removed slots have zero controls. Each original driver signs the
48-byte digest from [stock_checkpoint_message_v1](../../crates/iroha_data_model/src/game/stock.rs).
It commits the network, manifest, admission, checkpoint and full input prefix.
The validator checks the previous prefix, forced batches, transcript and
integer state before installing a certificate. A certified pending frontier
must be resolved, unless a certificate for a later tick replaces it. The
forced path remains usable without a new certificate.

### Disputes

Any driver can open a dispute while a race is in progress. The ledger then
allows at least 30 blocks and 180 seconds to publish a certificate. Each
forced commitment or reveal has at least 15 blocks and 90 seconds. A driver
who misses a forced step is removed.

A phase ends only when both limits have passed. Block timestamps measure the
time, and block validation refuses a timestamp before the parent plus the
block cadence or beyond the permitted clock drift. A rival can pay for extra
blocks but cannot shorten the time in which another driver approves a
transaction. A phase still ends early when every active driver has answered.
`deadline_ms` in `ReplayGameSessionV1` holds the time limit. It is zero in the
lobby and in live play. `GET /v1/games/capabilities` reports the windows as
`input_window_blocks`, `input_window_ms`, `checkpoint_window_blocks` and
`checkpoint_window_ms`. Those fields are hints. The profile ID fixes the rule.

A certificate that every original driver signed for the current epoch and a
later tick is accepted in every open phase, including `ForcedCommit` and
`ForcedReveal`. It clears the unresolved controls. Play resumes, or the race
is sealed when the certificate is terminal. The certificate must reach the
ledger before the forced batch resolves. A resolved batch starts a new epoch
and older signatures no longer apply.

A certificate can also carry the commitments that every driver signed for the
next batch. An expired selection window then leads directly to the reveal of
exactly those controls. No driver can choose others after seeing a rival's.
Clients must keep the matching openings until the batch is resolved. The native
wallet check authenticates such pending controls before it reviews any step.

Clients must therefore exchange signed checkpoints during the race, keep the
newest complete one and watch the session until settlement. A client that only
signs the final state can lose to a rival who opens a dispute early. A driver's
exposure is limited to the ticks after the newest complete certificate.

These rules keep a decided result fixed:

* No batch, removal or certificate is accepted once the race is terminal.
* A removed car that already finished keeps its finishing result. It no longer
  counts as an active driver.
* A repeated certificate, commitment or reveal is refused. It cannot change the
  session revision that a prepared settlement or a wallet receipt names.

The batch that finishes the race also ends the dispute. The ledger drives the six
new ticks as soon as a batch resolves, so nobody pays for a step after the result
is fixed. Any other batch leads directly to the next one. A single active driver
who refuses to sign progress can therefore force every remaining batch. A race
has at most 1,350 batches, each with one commitment and one reveal, so one
challenge can demand up to 2,700 steps. An opponent who misses one is removed.
Each step costs a fee and the 8,100 tick limit bounds the delay. If the
opponent answers every step, the replayed controls still decide the result.

The ledger accepts a forced step from any single-key ML-DSA-65 account when the
driver's gameplay key signed it, so a client can answer without the staking
account. No client does this yet. Treat it as a release gate for paid races
between strangers.

Two or more active drivers who cooperate can delay settlement in the same way
by playing the remaining forced batches. A driver who holds complete
certificates that a rival lacks can delay in the same way, because each one
resumes play for up to 300 blocks. A client should stop signing further ticks
until it holds the previous complete certificate.

### Restrictions during a race

Stakes in custody and unpaid claims are
[live obligations](../../specs/live_runtime_upgrades.md). Governance can close
admission to new races. It cannot disable or replace the operations that an
admitted race needs to reach its result, or the claim that pays it, while such
stakes or claims exist.

Stock uses `SettleStockSessionV1` under the same governed owner. The ordinary
settlement instruction keeps its original verification charge and cannot settle a
Stock session.

### One replay per race

The ledger replays each part of a race once, when that part arrives:

1. Start stores the grid in `simulation_state` of `ReplayGameSessionV1`.
2. A certificate is replayed from the grid with every retained batch and removal.
   All signatures are checked. The state that this replay reaches is stored in the
   same transition as the certificate.
3. A resolved batch drives the stored state by six ticks and stores the result.

`simulation_state` is the canonical encoding of the race state after every accepted
tick. No transaction can supply it. At settlement the
[adapter](../../crates/iroha_core_privacy/src/execution_proofs/stock.rs) reads that
state, derives the winners from it and checks the complete public statement, the
source digest and the declared result. It does not replay the race or check the
signatures again, because the same validators already did both under consensus.

Every reader outside consensus replays the complete history instead. A restart
validates each retained row from the grid, including its signatures and its
`simulation_state`. The wallet, the SDK and the witness publisher call
`verify_stock_settlement_v1`, which rechecks the certificate, genesis, original
admission, anchors and every batch and removal. A record with any other state
fails all of these checks.

Removals at a six-tick boundary count for that boundary unless the race is already
terminal there. The first terminal state fixes the result.

The envelope payload is the four ASCII bytes `SCP1` followed by SHA3-384 of
`sora-cars/iroha/stock/source/v1`, one NUL byte and the exact bare canonical
Norito encoding of the full pre-settlement record. The 52 bytes alone cannot
prove execution. The generic standalone verification entry point refuses
this profile. The native settlement handler recomputes the selected source,
statement and outcome before it can record success or change custody.
Unpaid amounts remain backed by session custody, with remainder units
assigned to winning slots in ascending order. A claim is a separate
transaction.

## Independent wallet workflow

A builder may use the public Torii session text and the
[offline preparation recipe](../../javascript/iroha_js/recipes/stock_relayer.mjs).
That response is candidate data. The wallet must choose its own network,
source, session, fee asset and limits. The JS native bridge takes bounded
canonical archives and returns the replayed outcome and exact awards.
See the [wallet SDK](../../javascript/iroha_js/README.md#stock-settlement)
and the [native wallet](../../crates/iroha_wallet/src/stock.rs).

1. Initialize `SumeragiPqVerifierV1` with the independently authenticated
   signed genesis, NetworkId, chain label, ordered ML-DSA-65 validators with
   proofs of possession and an independent ML-DSA-65 key per validator.
   Authenticate the original genesis result and every successor. A native
   checkpoint cannot initialize this verifier. Each successor needs a
   native commit certificate and exactly `n − f` distinct ML-DSA votes in
   increasing slot order. Match the locally selected height interval,
   State schema and separate Stock witness key assignments.
2. Use `StockTrustV1::prepare` to check the verified tip, current
   committee, locally selected commitment scheme and exact session row.
   The baseline World accumulator requires a complete authenticated
   snapshot. Keyed State uses one membership witness at the bare Norito
   session key in `world.replay_game_sessions`. A mirror cannot choose the scheme. It derives a proposal
   from a terminal race or replays a settled race and checks its receipt,
   original awards and unpaid liability. Both validator and wallet perform
   this step locally.
3. A validator calls `publish_witness(slot, &key)` only on its own executed,
   finalized state. A dedicated ML-DSA-65 key signs a 48-byte digest of the
   native core and result hashes, height, full source and ordered key pairs.
   A request cannot select the signing message. The canonical Norito
   response contains the `SCWR` domain, version 1, digest, slot and signature.
   It can be copied unchanged by any mirror. Limit each read to
   `StockWitnessCollectorV1::MAX_RESPONSE_BYTES` (4,096 bytes).
4. Call `collect_witnesses()` on the wallet's own prepared read. Use
   `accept(&bytes)` for each response. Invalid or repeated responses leave
   the collection unchanged. When `remaining()` is zero, `finish()` selects
   the lowest available slots and verifies exactly `n − f` independent
   signatures in increasing order. The committee has `3f + 1` members with
   `1 ≤ f ≤ 10`. Refresh the tip and recheck freshness on every read.
5. Select the local wallet, revision, operation, session, XOR asset,
   creation time, TTL and exact Nexus fee in a `StockOrderV1`. A claim also
   pins the original owner, slot and full remaining balance. The
   [native wallet signer](../../crates/iroha_wallet/src/stock_signing.rs)
   reconstructs one instruction from replay. `WalletStore::approve_stock`
   requires the exact requested bytes and explicit confirmation of the
   displayed payload digest. It rechecks the selected account, authenticated
   state and lifetime before releasing a signature. The wallet must own
   both callbacks, consume a pending request once and cancel on disconnect.
   The JavaScript wallet uses `settlement_source()` or `claim_source()`
   and independently checks the corresponding transaction and receipt.
6. Retain the approved entrypoint hash and authenticated source. The hash
   identifies the transaction intent and excludes signature bytes. At the
   execution height authenticate the new row and call `verify_settlement`
   or `verify_claim` with the committed transaction. Both verify the
   signature, successful execution and the appropriate state transition.
   An award can remain unpaid after settlement. The claim instruction binds
   session, slot, amount and destination. Its source revision is a local
   freshness check. Other owners may receive payments in the same block.

## Paid browser entry

The current profile is
`e1a2d6fc425af6453a9f8c0e99b7e9375d71b13ee64ebce2f4c8743f01122f2b`.
Every registered gameplay key must differ from every spending key in the
room, including those belonging to other players. The browser checks
`/v1/games/capabilities` for the Connect frame and session buffer limits
before Open or Join. An eight-player checkpoint with all 8,100 ticks
measured 118,826 bytes in its encrypted sign request. The default frame
cap is 192 KiB. These local limits advertise capacity only.

Each Connect prompt binds exactly one direct operation, the ML-DSA-65
authority, the network, an authority-paid Nexus fee cap, a short lifetime
and empty metadata. Opening a public race pays the fee and registers the
terms. Join deposits the exact approved stake. Before signing Join, the
wallet verifies the witnessed lobby, separate gameplay key fingerprint,
car, admission window, manifest and XOR definition. Start is available
when the room is full or its join deadline has passed with enough
entrants. A cooperative checkpoint must replay the entire history with
every ordered gameplay signature. The wallet independently checks the
successor state at execution. See the [entry verifier](../../crates/iroha_wallet/src/stock_entry.rs)
and [four-peer exchange](../../integration_tests/tests/native_game_sessions/stock/entry.rs).

## Native validator keys

Use an ML-DSA-65 genesis authority and a separate, entirely ML-DSA-65
Global validator roster. See the [Kagami network commands](../../crates/iroha_kagami/README.md).
For a disposable network select `kagami localnet generate --validator-algorithm ml-dsa`.
For independent operators select `kagami node init --validator-algorithm ml-dsa`
at each host and collect the public enrollment files for `kagami network create`.
Make sure the genesis authority key remains separate from the validators
and the funded client. These commands configure native voting. The
execution signers, witness keys and wallet pins still need independent
provisioning.

For direct integration, build the initial Global roster from ML-DSA-65 keys. Generate each proof with `iroha_crypto::consensus_pop_prove`
and pin the canonical sorted keys and their proofs in genesis and the
local validator configuration. Keep separate validator, online transport,
execution-certificate and State-witness keys. The signer uses deterministic
ML-DSA for replay-stable consensus statements, with separate signing
contexts for votes and proofs of possession. Only the allowed consensus
and availability preimages can be signed through this API.

A native certificate contains one 3,309-byte signature per selected signer
in ascending committee order. The verifier checks the signer bitmap,
quorum, suite and exact message for each signature, including each
signer's own high-QC view in a timeout certificate. The hard committee
limit is 31. These wire and resource limits require a coordinated network
start. The strict wallet policy rejects a BLS-native prefix even if it has
additional ML-DSA execution votes. The permissioned Global profile used
here has no election beacon. For an NPoS root the strict wallet requires
the [signed PQ beacon](sumeragi_pq_beacon.md) and verifies the public
commitments, custody receipts and openings against the corresponding
native decisions. The wallet, witness signer and cold publisher check the
authenticated profile before the first boundary. Public evidence retention
and generic ML-DSA execution verification remain available independently.

### Taira testnet policy

The tagged `TairaStockFinalityPolicyV1` is an explicit testnet exception.
The Rust wallet binds the local order to `StockTrustProfileV1::Strict`
or `StockTrustProfileV1::TairaTestnet` on every approval read. Offline
desktop staging defaults to strict finality. The original Taira test
network requires `--finality taira-bls-testnet`. The wallet and Sora Cars
requester both check this independent local choice before paid actions.
Only network `hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774`
and chain `fc56984b-2be7-431d-840e-21514d1883f0` qualify. The JavaScript
host additionally requires prefix 369. Install the policy independently
of the proof source. The strict V1 frame and its verification rules are
unchanged. Neither network metadata nor evidence can select an exception.

1. Verify the original signed NPoS genesis and initial BLS-normal roster.
   Preserve the original BLS election beacon. Authenticate every native
   successor through the last BLS height H, with no execution keys or
   votes in those history entries. The testnet policy separately pins the
   foundation checkpoint, the last archived block A and the first current
   block A+1. Use the archive reader only through A. Verify complete current
   bodies starting at A+1, including any remaining BLS decisions through H.
2. Provision H, its original result digest and the ordered H+1 execution
   keys independently. The native decision at H must activate the exact
   prepared ML-DSA-65 generation. Match its ordered voting keys against
   the provisioned roster. A cancelled or missed activation cannot seed
   the new execution quorum.
3. Verify both ML-DSA-65 quorums at H+1 and every later height, including
   every subsequent key handoff. The Stock interval starts after H.
   Require keyed State membership and the independent witness quorum for
   each race row. Never accept a historical position as a race receipt.

The cold publisher, witness signer and incremental reader use the same
checks. A policy file cannot replace the validator upgrade, the separate
keyed State qualification or ledger continuity checks. No public activation
height or result is embedded in this software.

#### Check the original Taira archive

The reader pins the exact signed genesis, checks the index-zero signer,
recomputes the initial configuration fingerprint and follows the native
epoch schedule. For a merged lane block it recovers the original proposal
from the certified routing data before checking the payload and availability.
Every successor needs an authenticated parent and full commit quorum.

Supply the independently authenticated `taira-encoding.norito` to
`iroha-stock taira-policy --encoding-boundary` for independent replay by
validators and wallets. See the
[recovery prerequisites](sumeragi_pq_archive.md#recovery-prerequisites).

The last block with the predecessor encoding can be much earlier than H.
Supply unchanged current proofs for the intervening decisions. Height H
itself requires a fully decoded current block, an explicit preparation and
the pinned activation result. No historical body can supply a Stock receipt.

A proof archive does not restore account state. Verify the original signed
snapshot, complete account mapping, application authority and asset reconciliation,
candidate state root, successor and rollback copy before a switch.

Each application owner reconciles the restored balances, controllers, aliases
and wallet entries against the independently verified donor state. Read the
candidate back before accepting writes. Staged rows cannot serve as read-back.

### Reconstruct the two closed Taira Parliament decisions

Run the [historical verifier](../../scripts/taira_parliament_archive/README.md)
with `--emit-proposals` on the original finality frames and the three private
lookup responses. Run the [TON suffix check](../../scripts/taira_sccp_suffix/README.md)
on the original blocks from 21,669 through 22,412. Retain the signed finality
evidence.

Then check the original signed decisions through 22,415.

```sh
python3.11 -IB scripts/taira_parliament_archive/check_successor.py \
  --rustc "$RUSTC" --debug "$RETAINED_DEBUG" --history "$TIP_ARCHIVE" \
  --parent "$ORIGINAL_22412" --head "$ORIGINAL_22413" \
  --following "$ORIGINAL_22414" --following "$ORIGINAL_22415" --test
```

The signed parent at 22,414 commits to the published World at 22,413.
Use that root when comparing a restored backup at 22,413. Keep the directory
of original signed proofs separate from the converted archive.

Keep the archived three-field purpose out of current governance dispatch.
The replay checks two enacted outcomes. It cannot qualify the original
purpose policy, TON V2 consensus rules, a successor World, a voting handoff
or a payment. Remove these offline readers after adoption.

See [account cutover](../../specs/account_id_commitment.md#92-owner-decision-and-taira)
and [running network adoption](../../specs/live_runtime_upgrades.md#13-adopting-a-running-network).

### Validator identity and epoch randomness

Global staking and ordinary rotations follow the authenticated voting
suite. A governed NPoS voting upgrade may admit ML-DSA-65 candidates
under BLS-normal incumbents for one future election. The selecting
boundary freezes the new suite. Activation requires the exact prepared
committee and every seat's readiness. Historical votes retain their
original algorithm. The election counts compatible candidates before
choosing the largest eligible `3f + 1` committee.
A new signed Global PQ root selects the [separate beacon protocol](sumeragi_pq_beacon.md).
It requires the original dealer tables, receipts and opening panels.
The [funded PQ check](sumeragi_pq_beacon.md#funded-race-check) crosses a
native NPoS retention boundary and verifies the six receipts in Rust
and the JavaScript SDK. The desktop independently derives the winner
and checks the final liability. A [four-daemon rehearsal](sumeragi_pq_beacon.md#rotation-and-recovery-checks)
also verified two public draws, cancellation of an unready committee,
recovery and paid settlement at H17. The following installation limits
apply to the deployed threshold profiles.

The threshold key ceremony checks signatures on recipient keys, dealer commitments,
encrypted shares and acceptances against the corresponding validator.
An ML-DSA identity can authenticate those messages. The threshold keys
and the pulse that determines the next epoch still use BLS. A voting
handoff alone therefore cannot qualify a public chain for Stock. See
[validator set changes](../../specs/sumeragi.md#10-validator-set-changes-chain-parameters-and-epochs)
and the [PQ beacon criteria](sumeragi_pq_beacon.md) for the remaining work.

The largest ceremony signs 31 recipient keys, 31 commitments, 961 encrypted
shares and 961 acceptances. For an ML-DSA committee, Core allows these
1,984 signatures and 31 keys with their canonical Norito byte framing
in addition to the 4 MiB transcript budget.
A small incumbent can authorize a larger target. The signed transaction
and block limits must still fit the entire encoded installation, including
its authorization certificate and fees.

During rotation the signer can carry active and pending sessions together.
The credential byte ceiling covers two maximum public states. The separate
64-session limit still applies. Each host keeps its own credential. The
coordinator collects public bindings from all seats. The daemon and reset
controller account separately for the structured transcript and canonical
public-state bytes in the completed JSON bundle. These local file limits
do not increase the chain's transaction or block limits.

The Sumeragi key policy permits `bls_normal` and `ml-dsa` across deployments.
Each running committee selects a single suite. A Stock node uses ML-DSA-65
for both the node identity and the authenticated roster. Build the node and
wallet from the same reviewed sources. The external SCCP V1 certificate
format requires BLS. The separate atomic private settlement protocol signs in
its committee's suite, so an ML-DSA node certifies settlements with ML-DSA-65
([committee signature suites](../../specs/private_settlement.md#committee-signature-suites)).
Neither protocol participates in Stock entry, public replay or payout.

## Queue admission during keyed publication

A validator publishing a keyed decision can hold the transaction index
writer while it needs the lane admission lock to retire fee reservations.
The queue takes that same lock before reading the committed State. Keeping
it during a read retry can stall a validator even after the rest of the
committee applied the block. A missing execution vote and a busy Torii
response can be symptoms of that local stall.

Outbound gossip, routing, inbound gossip and batched admission use
`State::with_lane_admission_view`. Each busy attempt releases the lane lock
before retrying. Only a complete stable view may run the queue operation.
The same lock stays held through routing, admission and fee reservation.
A retry cannot duplicate a push or release fees ahead of State publication.

Run `cargo test --locked -p iroha_core --lib queue_admission_view_tests`
to force a busy read and check the release directly. The
[contention tests](../../crates/iroha_core/src/state/queue_admission_view_tests.rs)
also check that the admission callback still runs with the lock held.
The daemon rehearsal below checks progress with real signed votes.

## Sumeragi execution certificates

The [PQ verifier](../../crates/iroha_data_model/src/sumeragi_finality/pq.rs)
uses a SHA3-384 chain over the network, original genesis, native instance,
parent digest, height, consensus header, result preimage, full executed
block and ordered key assignments. Local proof witnesses for the same
native decision can differ. The native verifier checks those independently.
An epoch boundary requires the incumbent quorum to authorize the next
complete assignment. A read at that boundary still checks the incumbent
keys. The next height uses the new keys.

When the [wallet reader](../../crates/iroha_wallet/src/stock_evidence.rs)
imports a policy, it extracts the signing key from the signed genesis.
The genesis signer, native validators, execution signers and pinned State
witnesses must have separate keys. The reader checks the announced keys
again at each authenticated handoff, even if it is the last decision on
the page. Older committees can differ from the pinned Stock roster.
Every decision within the policy interval must match its exact native
order. A failed check discards the entire page and preserves the prior
position. Operators must still keep the corresponding key material and
custody systems independent.

The native SDK history reader exposes `firstHeight` and `lastHeight` as
decimal strings from the verified local policy. Wallets can authenticate
a receipt at `lastHeight`. A new payment requires a later execution block
inside that interval. The Rust signer checks this at each read, including
the final refresh. A new Rust approval also requires a certified block time
no more than 60 seconds old or 5 seconds ahead of the local clock. The
signer rechecks the clock immediately before confirmation, signing and
signature release. Historical receipt verification has no such age limit.
The desktop and standalone requester repeat the height check
for archived and paged observations. Open has no previous row, so the
desktop first verifies the local policy and checks whether the requested
join deadline leaves any possible execution height. This check makes no
claim about the current network tip.

The [validator signer](../../crates/iroha_core/src/sumeragi/finality/pq.rs)
selects the immediate successor from the validator's own durable executed
chain. It matches the local validator identity, independent ML-DSA key and slot and durably
reserves the exact height and digest before releasing a vote. Use
`PqFinalitySignerV1::create` only with a new key and a fresh private
directory. Resume with `open` on the same directory. If a signer loses
the latest state, retire the key. An old filesystem image or two copies
of one key can defeat local anti-equivocation. Protect custody and the
latest durable state independently of the proof publisher.

The [vote archive](sumeragi_pq_archive.md) provides bounded, durable local
publication and replay from replicated vote files. The launcher attaches
`PqFinalityRuntimeV1` through
`irohad::run_with_sumeragi_pq_finality`. Only a validator using authenticated
recovery may select this launcher. The ordinary runtime provider registry
rejects an unrequested publication service. The supervised worker
waits for successful authenticated recovery and checks revocation before
each step. Its custody provider reopens the locked signer and installs a
genesis-only verifier and a local epoch plan. Keep the private key out of
node configuration, archives and transport. The public transport supplies
at most 31 vote frames per poll. Each is bounded at 4,096 bytes. Untrusted
votes cannot supply the block, branch, committee or initial policy.

The worker checks the durable local decision, collects the ordered quorum,
and calls the deployment's publication sink outside the State view. The
sink must acknowledge only durable acceptance and handle identical retries.
Keep every original proof, signed vote frame and authenticated handoff
available for recovery. A restart replays earlier heights from archived
public votes. It can retry the last signing intent but cannot sign an older
one. Expose the original proof, next assignment and exact quorum from a
finalized step to evidence builders. A local vote alone has no finality.
The standalone daemon does not synthesize a key or a mirror when a
deployment launcher has not provided this dependency.

### Public history and wallet receipts

Provision the [portable wallet reader](../../crates/iroha_wallet/src/stock_evidence.rs)
with the canonical Norito `StockFinalityPolicyV1` (at most 34 MiB), network
and wallet-local prior position. A mirror supplies **only evidence**. Publish
canonical frames from the original decisions and exact witnessed row.

| GET path under `/v1/stock/<network>/` | Response |
| --- | --- |
| `history/<first>.norito?through=<target>` | `application/x-norito` containing one `StockHistoryPageV1` starting at `first` |
| `<session>.norito` | `StockObservationV1` at the selected finalized height |
| `<session>/transactions/<hash>.norito` | `StockObservationV1` at the successful execution height |

Network, session and transaction path components are the lowercase
hexadecimal bytes of their IDs. Use HTTPS, status 200, identity encoding
and a 64 MiB limit **per response**. Observations use
`application/vnd.iroha.stock-observation.v1+norito` with exactly one
`X-Iroha-Stock-Height` header. Heights are canonical decimal u64 values.
An observation height is at least two. The header only selects a download
range. Publish all history through that height before the observation.
Preserve the historical transaction response after the session advances.

1. Start `StockHistoryV1::new` from the pinned genesis. Fetch from
   `reader.height() + 1`, initially one, until reaching the requested tip.
   Emit 1–256 decisions per page with `StockHistoryPageV1::encode_frame`.
   Include genesis only at height one. A page may stop early and must never
   overshoot the requested target. Each successor carries the original
   proof, ordered execution votes and any boundary key assignment.
2. `advance` verifies a whole page before committing progress. The verifier
   reproduces the prior digest at its exact height even when that height
   falls inside a page. It keeps bounded state between calls. Genesis alone
   cannot authenticate a session. A failed page does not change the reader.
3. Encode the selected session, membership proof and witness quorum with
   `StockObservationV1::encode_frame`. Call `review` at the target, enforce
   approval freshness and persist the authenticated position before use.
   Retain that reader privately for the pending payment. Advance a clone
   through execution and call `receipt` with the locally computed transaction
   hash. This checks the exact successful entrypoint and its state transition
   against the retained approval. Opening uses a fresh reader without a
   review and must advance beyond the last accepted position.
4. Share only verified progress with the same policy, network and durable
   position. Call `clear_review` on a clone first. Retry a failed read from
   the unchanged parent. After restart replay from genesis, including the
   durable position check. Neither a saved digest nor a mirror checkpoint
   can initialize a trusted prefix.

For an offline archive, `StockFinalityPolicyV1::read` and `verify_receipt`
accept self-contained `StockEvidenceV1` frames up to 64 MiB each. They use
the same verification rules. Archive responses use `application/x-norito`
without a height header. Keep one representation for a complete operation.

## Operator publication

The [offline operator](../../crates/iroha_cli/README.md#offline-stock-operator)
separates three roles. The deployment authority authenticates the original
framed genesis, its exact SHA-256, chain, network ID, genesis authority and
full native roster. Each validator contributes its two independently
authenticated public enrollments. Assignment follows native consensus
order, irrespective of file order. Strict commissioning requires disjoint
ML-DSA-65 genesis, native, execution and witness keys, a selected nonzero
keyed schema digest and explicit eligible heights. The operator pins either
a Global fixed committee or a Global NPoS root with the signed PQ beacon.
See [execution custody and replication](sumeragi_pq_archive.md) and
[scoped proof retention](game_session_proof_retention.md).

For a new Global root, `iroha-stock genesis-plan` computes the two ordered
keyed State changes for this release. Review the two independent qualification
digests, requested heights, runtime notice policy and derived schema before
signing genesis. The signed plan schedules both changes. Each still requires
ordinary activation and support from every member of the committee at the
effective height. After any membership change, obtain fresh support bound
to the new committee. Observe
both activated records and the expected keyed schema before opening paid
sessions. Do not treat the planned height as evidence that cutover succeeded.
A chain with a provenance policy requiring network-bound endorsements needs
the ordinary post-genesis governance path. Existing networks cannot adopt
this plan through a later parameter update.

For a fresh Taira Cars root use `seat-parliament --application-polls=ml-dsa-65`
with the SCCP operator, `--sccp-testnets --private-payments --sccp-token-registration`
and a signed XMSS roster. The separate ML-DSA-65 genesis key cannot occupy a seat.
Use `iroha-stock genesis-plan --taira-foundation --pq-beacon` with
`--kernel-height`, `--cutover-height`, `--kernel-qualification`,
`--cutover-qualification`, three `--stock-heights`, three `--stock-qualifications`,
`--stock-retire-height`, `--stock-retire-qualification` and `--output`.
Each qualification identifies reviewed evidence for its own successor.
Include both generated parameters exactly once without reformatting their payloads.
The signed `runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1` and runtime notice
must precede the plan. The founding rates in XOR are zero base, zero per byte,
0.0001 per instruction and 0.000000005 per gas unit. These rates apply to all
transactions. Before signing, check the original custom parameters object from
the unique fee assignment with `iroha-stock check-taira-fees --custom PATH`.
Repeat the check if the live policy changes. The release procedure checks fees
independently from the consensus rules for scheduling an upgrade.

The plan starts at the actual signed selection and its published definitions.
It preserves the SCCP verifiers, private payments, application ballots, vault
deposits and token registration. Check all six records after founding. For
each change request `iroha runtime upgrade attest --id HEX` through each
validator. Check the full committee's attestations, notice and migration
progress before each activation. A lapsed record cannot be activated by late
support. The fifth step selects Stock while the old session migration still
depends on its original services profile. The sixth retires that migration
and the drained table. Even with an empty source, reserve at least one
intervening block for the drain. Wait for `Complete` before any validator
supports cutover, then for `Drained` before any validator supports retirement.
Planned heights alone are insufficient. If a late cutover and a fully supported
retirement are due together, retirement lapses permanently before the drain runs.
On a quiet network the operator must provide ordinary work for those blocks.

Do not schedule a Parliament services change until all six steps are active
and the migration is retired. Check the deployed selection against the
retirement successor in `stock.retire.selection` and verify the resulting
schema against `schema.hex`. A later Parliament activation changes the schema
again. Verify the new schema in witness and wallet policies before opening
races. Keep paid races closed through all activation and proof checks.

For the fixed profile this founding recipe requires four seats. To qualify
a new PQ NPoS deployment with 4 to 31 seats of the form `3f+1`, use
`iroha-stock genesis-plan --pq-beacon` with the baseline height and qualification
arguments. The retirement options belong only to `--taira-foundation`.
Merge both entries from `genesis-custom.json` into the signed
parameters. Independently pin this profile with `iroha-stock policy --pq-beacon`.
An NPoS root with an installed threshold beacon cannot pass this check.
Successful policy creation establishes offline pins only. See the
[rotation and recovery checks](sumeragi_pq_beacon.md#rotation-and-recovery-checks) before operating a network.

A strict PQ policy follows committee changes on its own. Its enrollments pin the
genesis committee. Each elected seat signs an acknowledgement that carries its
execution key and Stock witness key with a possession proof for each. The
certified boundary block installs exactly those keys. Omit `--last`, distribute
one `policy.norito` with its authenticated digest, and keep both unchanged.

A reader that was offline replays every missed decision in order and checks each
boundary under the incumbents before it trusts the successors. The mirror
supplies bytes only. It cannot name a key, skip a boundary or select a policy.
The incumbents witness the boundary height B. The successors witness from B+1.

An approval can execute after its committee has retired. Keep the original
approval evidence and its position. `verify_receipt` replays from that position
through the execution height, checks each change of authority in between and
requires the exact approved transaction. It never moves the wallet's active
position backwards.

Keep the [historical Taira transition](../../specs/runtime/taira_keyed_state_v1.md)
separate. The [account ID cutover](../../specs/account_id_commitment.md#92-owner-decision-and-taira)
grants no authority to replace an occupied network on confirmed
incompatibility. The deployment stops and all four stores stay in place. A
distinct network needs a separately authorized genesis that preserves the
complete current State. Original transactions remain evidence under their
prior NetworkId. The [release catalog](../../specs/runtime_baseline_catalog.json)
added `world.account_controllers` and changed `iroha.baseline` and `abi.v1`,
moving the baseline selection from `56c23286…` to `618f1b7d…`. Core derives
the repair, Time and Ironwood selections from that baseline. The 15 December
checks consequently reconstructed `4af02819…` for the reviewed predecessor
`fa2c1273…` and `e3e30b21…` for the adoption successor `fd536059…`.
Both mismatches reproduced with the 14 December test binary.

Keep the historical pins unchanged. Verify the predecessor with its
original definitions. Continuing that network requires a governed successor
for every affected definition and a complete restore with independent read-back.
The disposable Stock network cannot qualify this transition.

The witness process needs only its separate key and local public exports.
It replays the signed prefix through the requested block, checks its own
execution signature, checks the single requested game row at that exact
height and header, and replays the Stock read before signing the wallet
witness message. If the archived quorum omits this validator, its standalone
vote has to verify under its own slot on the same successor. Use `--row` for
a canonical one-session Torii response captured at that same execution.
A later proof cannot recover a missed receipt. If no replica retained the
original, [offline replay](game_session_proof_retention.md#recover-a-missed-proof-by-replay)
can recover the exact row when a complete source is available.
Only public SCP1 observations
on keyed State qualify. A World snapshot is never an input to this publisher.

Anyone with the public originals can operate the assembler. It verifies
each decision, writes a one-decision `history-H.stock` page per height,
and checks distinct witness responses before publishing
`current-SESSION.stock`. Unavailable, malformed or duplicate responses
cannot fill a quorum. An immutable local `observation-SESSION-H.stock`
supports subsequent receipt verification. The `receipt` operation verifies
both the execution and the reviewed transition with the wallet reader
before creating `receipt-SESSION-TX.stock`. Only Open starts without a prior
observation. Cold receipt replay reads only immutable history and observations
from one retained network directory. It can run concurrently with a live
publisher. Writers take the separate `stock-receipt.lock` only to publish
the transaction-addressed result. Retry a busy receipt writer or incomplete
prefix with the same inputs. Never substitute the mutable current observation.
File content is a big-endian eight-byte height followed by
one canonical Norito frame. Only the frame belongs in the HTTP body.
A late backfill cannot move the current file backwards. The publisher waits
for the first authenticated successor before writing the genesis page.
On a change of replicas it replays from the same pins. If two pages have
different bytes, the publisher verifies both from the same parent and
preserves the original only when the full lineage digests agree. A malformed
page or conflicting lineage stops publication. Keep the archive
and witness replicas separate from the web root, and serve only the
specified history, current and receipt routes. Never serve the lock files,
the local observation inventory or a directory listing.

### Separate decision and vote sources

For `history`, `witness`, `publish` and `stream`, use the optional
`--decision-export DIR` to read public PQ decisions from `DIR/archive/`.
Always point `--export` to the local export root. It supplies the genesis
proof, any migration-era native proofs, this validator's own votes and
the local session rows. The separate `--rows` option for a stream still
selects staged session proofs.

For example, a replica enrolled with `--omit-decision-export` can use a
locally staged read-only copy of the public decisions from a full seat.

```sh
iroha-stock stream --policy "$POLICY" --export "$LOCAL_EXPORT" \
  --decision-export "$FULL_EXPORT" witness --home "$WITNESS_HOME"
```

The supplied source must cover every PQ height from the first successor
through the requested tip. A missing or invalid decision stops replay.
An omitted witness vote must be verified from the witness's local export.
No shared vote can stand in for it. Without the additional option the
reader uses the local archive for all records. Commissioning a later
interval still requires a complete `--handoff-export`. Preserve independent
backups of the full history and copy only public data between operators.

### Repeated publication

For repeated publication, supervise `iroha-stock stream --policy FILE
--export DIRECTORY witness --home HOME` or the corresponding
`publish --mirror ROOT --responses R0 --responses R1 ...` role.
Send one local selection per line, consisting of a decimal height,
one space, the lowercase session hex and a newline. Submit heights in
nondecreasing order. Wait for `published H SESSION` or `refused H SESSION`
before continuing. A refused row can be retried at the same height after
replication. A missing or invalid decision stops the stream. Restart from
the same independently provisioned policy. An earlier height requires a
separate cold replay. A live stream retains its verified tip in memory
and authenticates only the intervening decisions. Start a new stream
after any policy or key change. Operators still need to transport originals,
schedule selections and publish fresh proofs when the chain advances.

For an unchanged session, a public reader can fetch the scoped proof from
`GET /v1/games/sessions/{session_id}/proof` using `Accept: application/x-norito`.
This works at the current certified tip without a per-session subscription.
An idle chain still needs a new execution for a fresh observation. Keep
the fetcher outside validator custody and the witness process offline.

To reuse the authenticated prefix for these proofs, pass `--rows DIRECTORY`
before the stream role. Supply the original response as a bounded, complete
regular file named `session-<session>-<height>.norito` with 64 lowercase
session hex digits and a zero-padded 20-digit decimal height. See
[operator usage](../../crates/iroha_cli/README.md#offline-stock-operator).
The stream reads only that directory for rows. Each selection must match
the signed decision, including its block hash, schema, key and execution
root. A missing or mismatched response yields `refused` for that selection.
A moving tip may require a new read. The witness quorum and fee payer
requirements stay the same.

## Release limits

Stock consumers require the native ML-DSA decision and execution
certificate. Nodes have to run the dedicated signer against their own State and publish votes and
State witnesses. The verifier does not register validator keys, change
live genesis or start a publication service. Network reset, key rotation,
custody and independent publication need deployment review.

Paged verification removes the aggregate 64 MiB history ceiling. Each
decision and each observation still has to fit its own frame. Cold replay
requires access to every original decision and work proportional to chain
length. Size retention, publication bandwidth and client catch-up budgets
for the target network. Publishing a baseline World snapshot requires separate authorization.
A keyed deployment can serve one public session proof without exposing an
arbitrary State selector. Neither a raw game record nor a single Torii
attestation can satisfy the wallet.

The [gas schedule](../../crates/iroha_core/src/gas.rs) charges each step by its
own work:

* A certificate pays for its signatures and for the slot-ticks that it replays.
* Settlement pays for the drivers, ticks and awards of the declared result. The
  ledger compares that result with its own state before it hashes the record, and
  refuses a record that is longer than the declared race.
* A commitment or reveal pays for the record at its declared tick. A challenge, an
  expired step and a claim name no tick, so they pay for the longest record.

The weights use 180 gas per native Transfer. Three optimised runs on an M1
Ultra gave a median of 91.8 microseconds for the fastest undisturbed
transfer in each run, or 1.96 gas per microsecond. Each step ran
61 times alongside a transfer. The measured column uses the median of the
three fastest step times, one from each run, priced at that run's transfer
rate. It includes an estimate for hashing the stored race row at the end of
the block for long checkpoints, disputes and settlement. Lobby work and
short checkpoints exclude the row hash. Join omits the stake transfer on
both sides. Settlement includes the actual payout on both sides.

| Step | Drivers | Measured gas | Scheduled gas |
| --- | ---: | ---: | ---: |
| Join the last seat | 8 | 543 | 584 |
| Start a full lobby | 8 | 219 | 459 |
| Finish at 5,364 ticks | 2 | 1,987 | 2,082 |
| Finish at 8,100 ticks | 8 | 9,927 | 11,488 |
| Settle at 5,364 ticks with one winner | 2 | 557 | 1,253 |
| Settle after a disputed final batch | 2 | 1,247 | 1,252 |
| Commit after a long certificate | 2 | 136 | 4,156 |
| Commit after a long dispute | 8 | 5,337 | 5,980 |
| Settle after 8,100 ticks entirely on chain | 2 | 3,906 | 1,888 |
| Settle after 8,100 ticks entirely on chain | 8 | 10,475 | 6,228 |

The calibration chooses the cheapest measured two-driver race among the
tested integer weights that cover the measured steps except for the last
two rows. No extra multiplier is applied. The schedule cannot exactly price
every case. A dispute step omits the roster size and can overcharge a short
dispute. A settlement names the outcome and tick count but omits the number
of forced batches. The same charge covers a short disputed ending but falls
short of the separate settlement work when every batch ran on chain.
A fully forced race also pays for each preceding commit and reveal.

For the 5,364-tick example, settlement costs 1,253 gas. The six
instructions together cost about 5,649 gas. This estimate adds one
transfer per join and the payout checks for a two-seat lobby. The encoded
length of a paid opening may vary. It excludes first-time account setup.
Network policy sets the price per gas.

Rerun the ignored release tests `stock_instruction_timings` in `iroha_core`
and `stock_work_timings` in `iroha_core_privacy` on the target validators.

The [formal coverage notes](stock_replay_formal.md) describe the limits
of model-level checks. Deployment checks include funded custody, direct
awards and deferred withdrawal on four validators, an independent wallet
build, signed native artifacts and a matching application release.

## Local checks

After installing the JavaScript SDK dependencies, run the following from the
Iroha workspace. The last command builds the native test module and a public
fixture in this checkout. It checks the raw session response, the checkpoint
digest, proposal and receipt, then exercises settlement and claim signing
with a disposable fixture key. A second test creates a temporary native
wallet, signs both operations, checks them against successive certified
fixture blocks, then passes the public signatures to the JavaScript SDK
for byte-for-byte comparison. The installed binding and external accounts
remain untouched. `STOCK_REPLAY_TARGET_DIR` and `STOCK_HOST_TARGET_DIR`
optionally select separate Cargo caches for replay and host/wallet builds.

```sh
python3 -B scripts/check_stock_replay_profile.py
cargo test --locked -p iroha_data_model --lib sumeragi_finality::pq
cargo test --locked -p iroha_core --lib sumeragi::finality::pq
cargo test --locked -p iroha_torii --lib game_session_proof
cargo test --locked -p iroha_data_model --lib stock_
cargo test --locked -p iroha_core_privacy --lib execution_proofs::stock::
cargo test --locked -p iroha_core --lib stock_
cargo test --locked -p iroha_wallet --lib stock
node javascript/iroha_js/test/helpers/runStockNativeIntegration.mjs
```

The wallet unit test uses real fixture quorum signatures on synthetic
execution results. To exercise a cumulative history larger than the archive
limit, run the separate diagnostic. It signs and verifies 64 additional
decisions carrying at least one MiB of synthetic transaction data each.
It authenticates the last observation against the independently computed
lineage digest.

```sh
cargo test --locked -p iroha_wallet --lib stock_history_accepts_more_than_one_archive_of_consecutive_public_pages -- --ignored
```

The four-validator tests below exercise native execution.

## Four-validator development network

The [Stock network test](../../integration_tests/tests/native_game_sessions/stock.rs)
starts four local validators, registers two drivers and a separate relayer,
and uses distinct ML-DSA-65 gameplay keys. It publishes all 8,100 ticks,
restarts a validator and derives the settlement from its retained session.
All four peers must agree on the signed transaction, successful execution,
relayer fee, exact game record and receipt. Startup skips fail this gate.

Each driver deposits 3 test XOR. In the native direct case, the [balance check](../../integration_tests/tests/native_game_sessions/stock/custody.rs)
uses the same certified World as the session read at heights 6 and 7.
It subtracts the five driver fees and one relayer fee from the respective
genesis balances using committed Nexus receipts. It requires 6 XOR in
custody before settlement, the full 6 XOR credited to slot zero afterwards,
zero remaining liability and no remaining reserve asset row. The relayer
pays only the fee. The wallet must report no amount left to claim.

The native deferred case starts with incoming transfers to the winner disabled.
Only a fourth account has a narrowly scoped grant to restore receiving.
The award must settle at height 7 with all 6 XOR in custody. Restoring
receiving at height 8 cannot change the award or spend the reserve. A
new fee quote and wallet approval authorize the [relayed claim](../../integration_tests/tests/native_game_sessions/stock/claim.rs)
for all 6 XOR at height 9. The verifier checks the second receipt and
rejects another claim against the empty balance. Each of the four accounts
must reconcile against actual fees.

```sh
VERGEN_GIT_SHA=local-fast-build cargo build --locked -p integration_tests --example stock_pq_validator
export TEST_NETWORK_BIN_IROHAD="${CARGO_TARGET_DIR:-$PWD/target}/debug/examples/stock_pq_validator"
export IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 IROHA_TEST_SKIP_BUILD=1
cargo test --locked -p integration_tests --test core_api \
  native_game_sessions::stock_gate::ml_dsa_stock_relayer_ \
  -- --ignored --nocapture --test-threads=1
```

Use a development build without any sealed release marker and an absolute
Cargo target directory. The [test launcher](../../integration_tests/examples/stock_pq_validator.rs)
requires the sample four-validator genesis. Each process generates two
independent random seeds and creates its own durable signing record.
The [enrollment code](../../integration_tests/examples/stock_pq_validator/keys.rs)
publishes only the two public keys to the harness. An existing enrollment
requires the original validator, network, seeds and signing record.
Never install this development launcher on a deployed network.

Each daemon runs its own supervised publisher and durable signer. The peers
exchange votes through separate local directories. At every successor the
test verifies all four archives against the native block streams, including
the publisher's own slot in each quorum. The wallet consumes the quorum from
the validator selected for restart. Removing the service or its signing
state prevents the test from passing.

Each daemon also creates a separate random [Stock witness key](../../integration_tests/examples/stock_pq_validator/witness.rs)
and retains it across restart. The harness pins only the public keys in
native validator order. An observer with `CanReadCertifiedOriginals` obtains
three challenged World cuts, one per witness. Each process checks its own
archive from genesis, checks its own signature in each decision, verifies
the requested row and replays the race before signing. Private local files
carry the test requests. The wallet verifies all three replies.

The desktop variant runs from the sibling wallet checkout. See
`iroha-demo-javascript/docs/stock-finality.md` for its exact command.
The desktop generates its own relayer key. A [separate quote signature](../../integration_tests/tests/native_game_sessions/stock/quote.rs)
authorizes a first loopback Torii fee request for the proposal. After
consent the wallet authenticates its own fresh request. It compares the
transaction rebuilt with the returned intent against the original reviewed
bytes. Both readers check execution of the signed transaction. The desktop receives
a one-decision page at each height and a separate witnessed row directly
from the Rust fixture. Rust also assembles an independent small archive
for comparison. The desktop test checks which heights were fetched across
review, refresh and execution.

In the desktop settlement and claim gates a separate unprivileged test
account pays for a log transaction at height 7 after restart. This models
unrelated chain activity and leaves the original terminal row unchanged.
The wallet must authenticate the new decision and a fresh observation.
It checks execution at height 8, then heights 9 and 10 for the deferred
case. The observer reconciles the extra account and exact fee as well.
Neither the browser nor the wallet automatically buys a newer block.
On an idle chain clients wait for a recent decision before approval.

For a deferred award the desktop repeats the flow with a separate pairing,
fresh quotes and another approval. Only the original owner's full amount is
eligible. The harness checks the wallet's persisted position through both
operations. Challenge reads run concurrently across witnesses. Stale
approval evidence still fails the wallet's 60-second check. A previously
submitted transaction can be checked against archival execution evidence.

The native committee is permissioned. Settlement
submission is open to a nonparticipant who can pay fees. Drivers and the
wallet have no permission to query certified originals. All processes
share one local OS user. The harness uses disposable balances and scripted
consent. Production custody and public mirror availability need separate
checks.

### Commissioned publication checks on 15 December 2026

The baseline and in-process checks isolate the history and publication steps.
The combined network check below exercises both on the same chain.

- The [daemon gate](../../integration_tests/tests/native_game_sessions/stock/operator.rs)
  commissioned four `iroha3d_pq` processes and four independent witness
  homes with `iroha-stock`. The harness copied only public votes between
  validator archives. Two paid drivers reached a checkpoint at height six.
  After the fourth node restarted, a separate funded account settled at
  height seven with no unpaid liability. Each archive verified from the
  signed genesis to the same execution digest. The publisher switched
  replicas between checkpoint and settlement. A cold wallet reader accepted
  the public history pages. This network used baseline State and exported
  no Stock observations.
- The [funded keyed fixture](../../crates/iroha_core/src/state/keyed_state/game_session_retention/tests/paid.rs)
  used one in-process Core executor with four ML-DSA validators. Two drivers
  paid 3 test XOR each. The unrelated payer settled the Sakura race at
  tick 2,520. Six successful transactions each burned 1 test XOR in fees.
  The automatic exporter retained the exact keyed session at heights 2–7.
  A separate [operator test](../../crates/iroha_cli/src/stock_operator/tests/funded.rs)
  commissioned disposable execution and witness keys, verified the original
  decisions, assembled all six receipts and checked zero remaining liability.
  The Sora Cars loopback server delivered those receipts to the native
  JavaScript SDK, which verified each and rejected a substituted transaction
  hash at every height. This test uses test-only keyed State initialization.
  Public deployment still requires governed activation.

The current daemon check uses the [public vote relay](sumeragi_pq_archive.md#relay-public-votes-between-hosts)
on loopback. Three validators serve votes. The fourth validator still votes
locally while its vote endpoint stays offline. All four validators
must construct their own decisions. The test
checks the received frames against the originals. Use Python 3.12 on PATH
or set `IROHA_STOCK_PYTHON` to an absolute Python 3.11+ executable.
The offline replay uses the peer startup timeout, capped at 30 minutes.
The daemon test keeps its overall 30-minute deadline. No wallet freshness
or signing deadline depends on the startup setting.

To repeat the daemon check, build `iroha3d_pq` and `iroha-stock`, set
`TEST_NETWORK_BIN_IROHAD` and `IROHA_STOCK_CLI` to their absolute paths,
and run the ignored test explicitly. Use isolated development artifacts
and the same test network safeguards as the other local checks.

```sh
IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SKIP_BUILD=1 \
  cargo test --locked --offline -p integration_tests --test core_api \
  commissioned_pq_validators_settle_and_export_verified_history -- --ignored
```

For the keyed check run `npm run test:stock-keyed-native` in the sibling
Sora Cars checkout with the original verified local SDK artifact.
The script requests the two ignored Rust handoffs in a fresh directory
under `target` and removes the public files after the native checks.

The [combined gate](../../integration_tests/tests/native_game_sessions/stock/operator/keyed.rs)
passed on a fresh local network with two short notice windows and disposable
qualification digests. All four nodes signed support for each change.
The kernel activated at height 6 and the keyed profile at height 11.
It requires the validators to attest both successors, then checks a paid race
at heights 12–17. A stopped node must reproduce the exact height-15 row
through replay to height 16. Three independent witnesses must sign each read,
including one from the restarted node. Run
`npm run test:stock-keyed-network` in Sora Cars with the locally built
daemons and native SDK. The command verifies the six resulting receipts
through a loopback server. The native SDK verified Open, two Joins, Start,
Checkpoint and Settle and refused a substituted hash at every height.

The [commissioned desktop run](../../integration_tests/tests/native_game_sessions/stock/operator/keyed/desktop.rs)
used an independent ML-DSA fee payer. After restart, an ordinary transaction
advanced the chain to height 17 without touching the terminal race. A reader
fetched the scoped proof from the restarted validator over public Torii
without an account, observer credentials or per-session subscription.
Three witnesses independently verified that response against their own
signed execution archives. The desktop verified the paged history through
height 17 and signed an exact settlement. Rust checked the signed bytes, fee and
authenticated execution at height 18. Slot zero received 6 test XOR.
Liability was zero. The desktop subsequently recovered the receipt from
its local approval.

The [paid browser run](../../integration_tests/tests/native_game_sessions/stock/entry.rs)
used a separate commissioned network. Chromium submitted the wallet-approved
Open, Join, Start and Checkpoint through Torii at heights 12, 13, 15 and
16. A second driver joined at 14 using a native client. The wallet recovered
the checkpoint receipt from the saved unsigned payload and public evidence.
An independent native fee payer settled at 17 after a validator restart.
All four replicas agreed on the settled record with zero liability.

### Commissioned claim on 17 December 2026

The desktop fee payer settled a funded race with slot zero temporarily
unable to receive. The four local validators showed six test XOR in
custody at height 18. The fourth restarted a second time while the full
award was still owed. Only the issuer delegate could restore incoming
transfers. Its action at 19 left the award intact. The desktop then
approved a separate [claim](../../integration_tests/tests/native_game_sessions/stock/operator/keyed/desktop.rs)
to the original winner. At height 20 all four validators agreed on the
payment and zero liability. A fresh wallet recovered the claim without
the spending key.

The [balance checks](../../integration_tests/tests/native_game_sessions/stock/operator/keyed/payout.rs)
read each validator separately at checkpoint, before and after the
second restart and after payment. Only slot zero gained six test XOR.
The reserve disappeared and slot one's balance stayed unchanged. These
queries serve as independent test assertions. The wallet used only the
scoped session proof, authenticated history and witness responses.

The combined test also passed on three separate local networks.
The direct desktop transfer paid six test XOR at 18. Chromium posted
the checkpoint at 16 and a nonparticipant settled at 17 after restart.
The independent SDK reader verified all six receipts through the mirror
and rejected a substituted transaction hash for each.

Run `npm run test:stock-commissioned` in Sora Cars with the sibling
wallet checkout, Chromium, both local binaries and a verified SDK
artifact. The four independent deployments use test keys and loopback
services. Each has a fixed ML-DSA-65 committee. The runs do not qualify
public NPoS elections or the threshold beacon.

### Commissioned reruns on 16 December 2026

The same three commissioned paths passed with the queue contention fix
and the wallet's independent key checks. On each network all four nodes
participated in consensus. The HTTP relay served votes from three of them.
Every node had to verify its own decision chain. The three selected Stock
witness processes each authenticated their own archive in parallel.

* The mirror run reached the same height-17 block on all four nodes
  after restart. The SDK verified each of the six paid transactions from
  the mirror and rejected a substituted transaction hash for every one.
* Chromium used the quoted creation time and a live wall clock. A new
  wallet process verified the saved checkpoint approval at 16. An
  unrelated payer settled at 17. First-install staging accepted the
  identical policy, network and asset, and refused to overwrite it.
* The desktop paid the settlement fee at 18. Slot zero received all
  6 test XOR with no debt left. A new wallet process verified the saved
  approval against the same transaction and decision digest.

The two wallet runs used the test XOR asset and prefix 369, a disposable
signed genesis and the unchanged wallet asset rules. Each fresh process
had no signing key. It rejected a conflicting pin and a damaged receipt
before accepting the original history. A separate synthetic reader test
authenticated more than 64 MiB in bounded pages through height 66.

A separate deferred-delivery rehearsal with the baseline example validators
used the same prefix as the test asset from the start of genesis instruction
construction. The permission grant embeds an account literal at construction.
The desktop verified a 6 test XOR liability at 8, a restoration of receiving at
9 and a separate full payout to the original owner at 10. This exercises a
separate approval and settlement lineage from the commissioned direct payments.

The commissioned runs used loopback networking, disposable keys and
scripted consent under one OS user. They exercised the published proofs
without giving the browser or wallet an observer's State snapshot. They
cannot assign production trust or qualify a release. Both public
[Kagami profiles](../../specs/kagami_profiles.md) require NPoS. The
fixed committee commissioned by this gate does not implement a PQ
replacement for the public threshold beacon. Reusing a display prefix
or a public chain identifier cannot bridge that gap.

### Paged verification on 15 December 2026

These independent local four-validator networks used ML-DSA-65 genesis,
native votes, execution certificates and Stock witnesses. The desktop
read one original decision per page. Its deferred test verified the first
seven decisions before pairing, left the durable position unchanged and
opened no signing key for this read. It then obtained a new observation
at approval and fetched only heights 8–10 across both receipts. The
direct test paired without pre-sync. Every case checked claim availability
against the outstanding reserve.

| Local operation | Height | Test XOR | Transaction hash |
| --- | ---: | --- | --- |
| Native direct credit | 7 | 6 paid, zero due | `d8df518273be64a12a42035603a422b97fd36fc85520b6dd1cb4a66bac9c4425` |
| Native deferred settlement | 7 | 6 reserved | `911e9ccf47acab235a0fc934fc1b8ae2676bae8057c84f4556ea2548d3d7f209` |
| Native claim | 9 | 6 paid, zero due | `af06f13f9f563c20e1acea0196505243ebe118042ee4737f5ca3e76510a02109` |
| Desktop direct credit | 8 | 6 paid, zero due | `3228a12b9c7764fa93d5083f2c5cf688f74df308eba6eaae71410fe682e6a23f` |
| Desktop deferred settlement | 8 | 6 reserved | `749dd5b817bd6ee8253abad29f65b0d735413deda5b2bcef29811cdf59eb6c57` |
| Desktop claim | 10 | 6 paid, zero due | `072db19ac8c8fecbe676afb0ae909a9cc00a4c8834e6f6e40b8fc11207587db7` |

The separate large-history diagnostic authenticated a witnessed row
at height 66 after more than 64 MiB of cumulative signed inputs. It used
synthetic execution results. The four-validator runs used real local
execution, synthetic balances, temporary key storage and scripted consent.
These checks do not qualify target throughput or authorize public exports.

### Funded native ML-DSA-65 checks on 14 December 2026

Each of two local networks used a separate ML-DSA-65 genesis authority
and four native ML-DSA-65 validators. Each validator had its own
execution archive and a separate Stock witness key. The gate restarted
a peer after the terminal checkpoint at height 6. Recovery reads the
original signed availability table, including its 3,309-byte signatures,
and verifies the original scheduled author.
All four validators agreed at the same authenticated height.

| Rust wallet test | Result | Signed transaction |
| --- | --- | --- |
| Direct settlement, height 7 | Slot zero received the full 6 test XOR and custody cleared | `e36c1b21975ca27919a7aa8e10e4209f7828eaa5ad97bdf6e1b5e7b36b274a43` |
| Deferred settlement, height 7 | Slot zero could not receive funds. All 6 test XOR remained in custody | `ebcff8c3570de3ad801486fc1483642c6dc50b695181022c6fed5e684ee23959` |
| Separate claim, height 9 | The original owner received all 6 test XOR and outstanding liability cleared | `a017ac750f4f051af48af27e3a7983f041af136ba91d5bc4dca0dba94e83fc35` |

The two tests took 97.15 and 116.03 seconds in an unoptimized local
build. These timings include network startup and shutdown. They cannot
establish a block execution price or a production throughput guarantee.

Three separate desktop wallet runs used the same four-peer configuration
and a dedicated ML-DSA-65 genesis signer. The game discovered the open
session through Torii. With `STOCK_WALLET_CARS=1` the desktop test sets
`STOCK_TEST_BROWSER_POST=1` for the Rust observer. Chromium and the wallet
used the local Torii Connect relay. Only Chromium posted the four approved
transactions. Rust compared each signed transaction byte for byte and
waited for its local application before checking the finality proof.
An independent relayer settled the pool. Two more runs checked direct
and deferred delivery through wallet receipts after restart. All three
runs used scripted consent and a local evidence exchange.

### Earlier funded results on 14 December 2026 (BLS-native test networks)

All four independent networks used replay profile
`a171df9ab8d15a753041f16f5cdb0865176eb4065718c69b15b0e824bb92b5a9`.
Each passed the mandatory restart and the reader checks above. Slot zero
received the full 6 test XOR at height 7 for direct delivery and at
height 9 for deferred delivery. In both deferred runs the authenticated
balance in custody stayed at 6 through heights 7 and 8. All four runs
ended with zero outstanding liability.

| Wallet | Delivery | Seconds | Settlement transaction at height 7 | Claim transaction at height 9 |
| --- | --- | ---: | --- | --- |
| Rust | Direct | 89.66 | `0da06b2b5a8014b20671d9cad6215591ec67a55471e0da2d3cd4c5a9c653d54b` | None needed |
| Rust | Deferred | 137.25 | `e7575ee518d90161fcac84ea85ae4f9632cac9cf56ab06439ac73a3a90b9ea35` | `0a687e76347830d6cc7f75410197e1f419088330e09fc0acd91341f906a14747` |
| Desktop | Direct | 158.71 | `edf824eb6081e725b95469c843ce4104ce96f65d030cbdee6762b861dc1fb239` | None needed |
| Desktop | Deferred | 134.30 | `19d47a667bc02e239a25685f82e5fcf6d37601bfac1293e254b32a9cada1c05f` | `f8e9b33ec6c4c05caa2ba7bb4abeb694ec0d220d7d9742327b9dcf95f7aff66b` |

| Authenticated evidence | Value |
| --- | --- |
| Rust direct replay receipt | `ffe00b1338cd8b6f979dfdb97fcc20e4b1f6902efeedff5ed3f9c09486a2854b` |
| Rust deferred replay receipt | `5e8b90d2cd94d22fc5c9ac0572bbd409f57fcc84dfdaa9b6ee207fb138081e05` |
| Rust claim lineage at height 9 | `dd22763158093197002e6e6785afc306d53143e41406031cb55b760c36f069db2be2c5f11e8b9e336e90df1513a00ce4` |
| Desktop direct lineage at height 7 | `9153051bba6ae97b7963642ce84b3180c07abc4fd87fd70e661646ead405285ad6c218095f3fceac38b63c2da0f70bd5` |
| Desktop deferred lineage at height 7 | `e6b5dfad2ffcca4b205b1fa58fffc2e9c6ef7fc0a1abab0ec742f82f1463c8ae86beeafed8f47f3687c90527d0093f66` |
| Desktop claim lineage at height 9 | `0797890877ae315ed8a8196d7b05acf43e16a3a93e1ba592bb10713e84e3ff0cee248ff17749bacbad54b16875665282` |

Earlier runs under heavy host load timed out during state acquisition or
rejected stale evidence before signing. The final runs overlapped the
independent challenge reads and retained the wallet's freshness checks.
These elapsed times include setup and shutdown on shared hardware.

### Earlier zero-stake runs on 14 December 2026

The Rust wallet run finished in 113.90 seconds. Four daemon processes
independently published ML-DSA-65 quorums at each height from 2 through 7.
After the fourth peer restarted at height 6 it reopened both its durable
signing intent and its separate Stock witness key. It contributed to both
quorums. Three validators authenticated the session on every wallet read.
The portable receipt verifier reproduced the ledger verifier's final
session and position.

| Rust wallet evidence | Value |
| --- | --- |
| Height 6 post-state root | `b77a8f0d1a662e3dd79a029b953efbb454f0ad700117971d156cf5bf5476e5f1` |
| Height 7 post-state root | `1eec5cf168dd16bbcac84fcd3d60c58bc309614b84f0f9639da8ede7aa461c3b` |
| Transaction | `92cfdddc3aca7fd1575eb89238fda81585834cef811733f20c00e64c1976dfb5` |
| Execution verification receipt | `a1f0d5c2b6c3104ea54ae06c016f1113a7d5ad9d38894f350d0e1864f382ef85` |

The desktop run finished in 123.92 seconds on a separate test network.
The wallet derived a fresh relayer key from a disposable 24-word phrase.
It reopened its vault for pairing, a second independent Torii quote and
the settlement signature. An in-memory provider simulated OS key storage.
The browser SDK and desktop wallet paired over ML-KEM and exchanged
encrypted Connect frames through an in-memory socket. Rust and the
browser assembled identical signed transaction bytes. The wallet checked
execution after session close and refused a second use of the receipt
ticket. Consent and mirror responses were supplied by the test. The
graphical prompt, public relay and funded withdrawal were outside this run.

| Desktop wallet evidence | Value |
| --- | --- |
| Height 7 transaction | `eec8b816dd9237faa43eb711a47317d4e2f7f1b779933c38e93ec9ab634beefd` |
| Height 7 SHA3-384 lineage digest | `4b2c06f4d26577e81a10303bc6ca252acc8428927221a7c0f65bd230e39b73319387518de6c73c7ef1cbad390c103c4e` |

### Local result on 13 December 2026

This earlier run predates the PQ co-signature and wallet gate. The debug build completed the four-peer test in 102.90 seconds, including
startup, restart and shutdown. At height 6 all peers retained revision 5
and the same authenticated state root across restart. At height 7 the
nonparticipant's ML-DSA-65 transaction paid a nonzero fee and all peers
reported revision 6 as settled. The dispute root stayed unchanged.

| Evidence from this run | Value |
| --- | --- |
| Replay profile | `5db1cf7c1bb70fa919f9da7afaabe6a8a48d0d2dbf960d7500179a326fd8491b` |
| Height 6 post-state root | `758d1df9b8998a5b2370bcb132e691cb77ad6893c396662f2b9b1afb6fee1121` |
| Height 7 post-state root | `325baa0caa45421e0321fd1767eeaad69219b954a9f253b8a6cc6e12b678c1f7` |
| Transaction | `b0f5713aca310a891011babe464370cff15d83db1c68eea1ea14231447286e5f` |
| Execution verification receipt | `921ab140a1b60b1ea6f111c0e17c13430d4e33e816ee0bf76b8e236f12dde1d5` |

These values identify one disposable network. Fresh genesis and transaction
times change the observed hashes. The test compares the authenticated
results across peers within each run.
