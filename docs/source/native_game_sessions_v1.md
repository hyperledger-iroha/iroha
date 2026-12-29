# Native deterministic game sessions V1

Iroha provides an application-independent multiplayer session protocol. Applications choose an immutable compiled execution-proof profile, opaque application parameters, participant and input limits, admission capability, and payout policy. The native lifecycle does not interpret tracks, cars, physics controls, rankings, or application result bytes. The first compiled adapter implements SORA Cars. Stock shares the session lifecycle and custody rules and has its own governed checkpoint and settlement instructions.

Wallets authorize an exact entry stake and a distinct input key. The ordinary profile uses Ed25519. [Stock](stock_replay.md) requires ML-DSA-65 gameplay keys and a single-key ML-DSA-65 transaction authority. Input keys sign only session evidence. An eligible fee-paying account can relay it. Awards remain bound to the original wallet. Only that wallet can authorize a different withdrawal destination. There is no contract owner, administrator settlement signature, spending allowance, mandatory relay or trusted result server.

The ordinary `RaceV1` proof profile remains **unqualified** pending cryptographic, resource, adversarial multiplayer and network review. Zero-stake development sessions may open. Funding and resource admission for this profile require qualification. The separate Stock release permits paid play through native replay after governed activation. Endpoint discovery alone cannot grant this authority.

## Generic interface

Registry wire identifiers use `iroha.instruction.v1::game::`.
Every instruction exposes a public Rust `new` constructor and read-only getters, so clients do not need the model's internal `transparent_api` feature to construct the native payloads. Native JSON uses strict adjacent enum tags: unit variants retain explicit null content (`GameAccessV1::Public` uses `public_key:null`; payout policies, phases and RaceTrackV1 use `value:null`). Canonical Norito bytes are unchanged by the JSON spelling. The shared native/browser fixtures include a real browser-shaped prover request and preserve these fields through JSON and framed Norito roundtrips.

| Instruction | Native effect |
| --- | --- |
| `RegisterExecutionProofProfileV1` | Registers the exact immutable compiled descriptor for a known profile; rejects arbitrary uploaded circuits. |
| `VerifyExecutionProofV1` | Verifies a mathematical execution statement and retains a compact verification receipt. This grants no payout authority. |
| `OpenGameSessionV1` | Creates a unique session with immutable manifest, numeric stake asset and amount, and bounded admission height. |
| `JoinGameSessionV1` | The transaction wallet approves the exact manifest hash, asset definition and stake, then pays precisely that stake and registers a distinct input key and opaque application data. |
| `StakeGameItemV1` | An already-joined wallet explicitly reserves one selected NFT before start under its approved manifest; shares the native NFT custody guards with marketplace offers. |
| `StartGameSessionV1` | Any payer starts a full session, or an expired admission window with the manifest's minimum participant count. Creates the actual adapter-defined genesis checkpoint. |
| `CommitGameCheckpointV1` | Relays the installed two-field `SignedGameCheckpointV1` and optional pending commitment frontier for ordinary sessions. |
| `CommitStockCheckpointV1` | Relays every original participant's signature and bounded replay prefix in `SignedStockCheckpointV1` for Stock sessions on a root that selected this release. |
| `ChallengeGameSessionV1` | Relays a current active participant's signed challenge; opens a fixed checkpoint-selection window. |
| `CommitGameInputsV1` | Relays an exact-slot signed commitment during forced progress. |
| `RevealGameInputsV1` | Publishes opaque bounded input bytes and salt matching a retained commitment. |
| `AdvanceGameDeadlineV1` | Permissionlessly advances an expired consensus-height phase. |
| `SettleGameSessionV1` | Verifies the exact selected history and outcome of an ordinary game, fixes all awards atomically, and attempts immediate payment. Any blocked payment remains fully backed by custody. |
| `SettleStockSessionV1` | Pays from the race state that the ledger computed when each certificate and forced batch arrived, on a root that selected this release. The same atomic award and custody rules apply. |
| `ExpireGameSessionV1` | Fixes exact original-stake refunds for an expired lobby below its minimum participant count, with the same retained claim fallback. |
| `ClaimGamePayoutV1` | Withdraws a positive amount from one outstanding award to the original wallet, or to another existing account authorized by that wallet. |

`GameManifestV1` contains version, application id, proof profile id, opaque application parameters, minimum/maximum participants, batch ticks, maximum ticks, input and participant-data byte limits, access and payout policy. Manifest mutation after opening is impossible. Platform ceilings are 32 participants, 4,096 input/data bytes per participant, 65,536 parameter bytes, 256 ticks per batch, 1,000,000 ticks and 4,096 batches. The product of batch count, participant count and per-input bound cannot exceed 4 MiB of retained raw inputs. Each compiled relation imposes additional constraints.

`GameOutcomeV1` contains terminal tick, ordered winner slots and opaque result bytes. `NoPayout` requires zero stake; `EqualWinnersOrRefund` divides the pool among verified winners and returns original stakes when there are none. The profile verifies application result semantics and their projection to winner slots.

The generic proof statement binds exact NetworkId, session id, manifest hash, roster hash, transcript root, dispute root and outcome hash. A mathematical verification receipt is deliberately separate from permission to settle a funded session.

## Arena deposit and allocation checks

Arena has no registered or qualified execution relation. The installed game instructions and `world.game_sessions` retain their [frozen layouts](../../specs/runtime_baseline_instruction_layouts.tsv) and payout rules. Neither existing payout policy authorizes variable deposits or allocation payments.

The [application payloads](../../crates/iroha_data_model/src/arena.rs) use exact compact Norito in the existing opaque byte fields. The [shared vectors](../../javascript/iroha_js/test/fixtures/arena-v1-codec.json) exercise each payload in Rust and JavaScript.

| Committed field | Compact value | Full encoded limit |
| --- | --- | --- |
| Manifest application parameters | `ArenaTermsV1 { minimum_deposit, parameters }` | 65,536 bytes |
| Admission participant data | `ArenaParticipantV1 { deposit, data }` | 4,096 bytes |
| Terminal result | `ArenaResultV1 { allocations, result }` | 65,536 bytes |

[Core's independent checks](../../crates/iroha_core/src/smartcontracts/isi/game_arena.rs) require the exact wallet-approved debit, a deposit at least equal to the minimum, and the frozen asset scale even for a zero minimum. Cancellation refunds each original slot's deposit. Each terminal `GamePayoutAllocationV1 { slot, amount }` names an original slot in strictly increasing order and awards a positive amount. The awards must exhaust the checked sum of all deposits. Recovery checks every entitlement and the sum of outstanding remainders. These checks alone confer no spending authority.

TODO: Before activation, publish and select new governed definitions for the variable-deposit policy, wallet authorization, asset custody and recovery. Compile and qualify a distinct Arena relation that derives the complete ordered allocations from the authenticated roster, inputs, checkpoints, forced history, removals and terminal state. Bind its exact source inventory and proof descriptor to that selection. Only that relation may produce `VerifiedArenaAwardsV1` after statement and history verification.

## Discovery and authentication

`FindGameSessionById` returns the installed record for ordinary sessions. After cutover, `FindReplayGameSessionById` returns the complete selected row, including any Stock replay. The public list, by-id and proof routes use the selected table throughout staging and cutover.

Public routes are `GET /v1/games/capabilities`, `GET /v1/games/sessions?cursor=<exclusive-hash>` (optional `application_id` and `profile_id` filters) and `GET /v1/games/sessions/{session_id}`. A list scans at most 128 state keys and returns at most 32 public summaries. Capabilities include current consensus height, network id, fee-asset identifier, selected profile descriptors and platform bounds. Session creation resolves the exact profile in the compiled catalog and checks admission. `execution_transport_ready` checks this endpoint's actual Torii body, ledger transaction, Connect frame/buffer and P2P Connect/transaction-gossip caps against the bounded execution corridor. Missing required local services or any undersized cap returns false. This browser readiness check does not qualify a proof, authenticate other validators' transport settings or control consensus. Ordinary Torii JSON remains node evidence until a client authenticates ledger finality.

`GameSessionEventV1` carries session id, revision, phase, selected dispute root and exact per-slot payout claims. Full records retain the manifest, participants, checkpoint, forced history, liability, payout claims and terminal outcome; public summaries expose the outstanding liability and claims too. Invitation sessions are omitted from discovery; their direct ledger records remain publicly verifiable.

### Proving a single session

On a Global chain with the keyed State commitment, `GET /v1/games/sessions/{session_id}/proof` returns the original session at the current certified execution. Use the same hexadecimal session hash as the direct read. The route accepts no query parameters. It follows the same by-id visibility for public and invitation sessions, including any deployment API-token requirement. It requires no account signature or ledger-wide read grant. All other State rows remain subject to their existing permissions.

Use `Accept: application/x-norito` for a canonical `KeyedStateRowsV1` frame or `Accept: application/json` for its JSON representation. Torii applies heavy-query admission, memory and egress limits and returns `Cache-Control: private, no-store`. An unknown session returns 404. An unsupported commitment profile such as LtHash16, a missing original execution, or a changed cut during proof acquisition returns 503. A direct record cannot substitute for an unavailable proof.

The client independently authenticates the block at the returned height and selects its pinned State schema. For PQ settlement the client must first verify the complete PQ finality prefix for that decision. Call `KeyedStateRowsV1::verify` with exactly one `StateKeyV1` whose key is the bare Norito encoding of the requested `Hash` (32 bytes). The execution's authenticated selection determines the table and sole decoder before reading the value.

| Selection | Table | Bare Norito value |
| --- | --- | --- |
| Installed, including migration staging | `world.game_sessions` | `GameSessionRecordV1` |
| Stock replay after cutover, including admission restrictions | `world.replay_game_sessions` | `ReplayGameSessionV1` |

Require a present value and check its network and session id. Stock settlement requires the replay table. The client must separately enforce any freshness or settlement conditions.

Private admission uses `GameAccessV1::Invite(PublicKey)`. The invitation key signs a digest of session id, paying wallet, input key and participant data. The wallet separately signs its stake transaction. A disclosed invitation signature cannot be reused by another wallet or with substituted input authority. Applications may distribute the invitation key in a URL fragment; it has no wallet-spending power.

## Explicit indivisible item stakes

`JoinGameSessionV1` requires `expected_manifest_hash`, `expected_asset_definition` and `expected_stake` in the wallet-signed payload, including a zero stake for free sessions. Native admission compares all three to the immutable session before any balance, liability, roster or index mutation. Endpoint-provided lobby text cannot authorize a larger debit or a different asset. Missing terms reject decoding; the undeployed four-field encoding has no unbounded-debit fallback.

`StakeGameItemV1 {session_id, nft_id, expected_manifest_hash}` authenticates the already-joined slot's wallet, requires the exact approved manifest and open admission window, and permits one NFT per permanent slot. Joining and staking may be instructions in the same canonical wallet transaction. The NFT must belong to that wallet; a domain owner's broader ordinary transfer permission cannot authorize this deposit. The execution profile must be qualified even if the session's fungible stake is zero. No item can be deposited after start, and later entrants can inspect the sorted `item_stakes` in the native session before joining.

The V1 indivisible-item policy is fixed: exactly one proved winner receives all explicitly staked NFTs. Multiple exact winners, no eligible winner, or an unstartable lobby cancellation return each item to its original owner. There is no recipient field in a submitted result that can override this rule. This policy does not change the fungible pool's equal-tie split. `GameItemStakeV1 {slot, nft_id, custody, metadata_hash, recipient, claimed}` exposes the exact original selection and subsequent completed native transfer. Before a terminal decision, recipient is absent and claimed is false. Native release preflights the complete bounded NFT batch, including shared reference-count decrements, before any associated payout. All NFT transfers and terminal record changes are atomic.

Item metadata is frozen while reserved. Generic NFT transfer, metadata edits, unregister, domain cascade, account removal/rekey and another protocol's custody release cannot change the reservation. Before accepting an item, native admission verifies that every previously joined wallet still exists. All possible winner wallets then remain retained while items are at stake, including zero-XOR sessions, so deleting a non-staking winner's account cannot veto settlement. Snapshot restoration rejects absent custody and any absent retained participant or claim owner. Custody records remain permanent after release, and restore cross-checks both directions between exact game items and shared reservations.

The `roster` commitment binds the session id and canonical `GameAdmissionBodyV1`. It includes permanent participant accounts, input keys, exact application data, wagers and reserved resources. Removal markers, terminal recipients and claimed flags stay outside that immutable projection. Native settlement rederives the commitment from retained state and compares it with the proof statement.

## Signed live progress and disputes

The generic message prefix is `iroha:game:session:v1\0`, followed by exact NetworkId, domain and canonical compact-Norito body. Domains distinguish invitations, checkpoints, commitment sets, individual commitments, reveals, manifests, outcomes and dispute history.

Before disclosing a batch, all original participants sign the same complete commitment-set body. A cumulative checkpoint signs the input-transcript and simulation-state roots. The generic transcript consists of ordered batches `{start_tick, inputs:[opaque bytes per slot]}` and ordered removal events `{tick, slots}`. Simulation-state roots hash an opaque canonical adapter-state byte vector. The adapter checks application meaning and execution-proof constraints.

A challenge opens 30 consensus blocks for the highest certified checkpoint and pending frontier. A retained same-tick frontier cannot be discarded or replaced. A terminal certificate submitted during selection does not shorten the window. Once selection closes, its prefix is fixed; a valid proof for another history cannot settle this session.

Forced commitment and reveal phases each provide 15 consensus blocks. Anybody can make a retained reveal available. Only an expired native deadline removes an absent participant from future input authority. The removal tick and opaque selected inputs are retained for the adapter to prove. Completed application achievements are interpreted by the relation, not by peer assertions.

Whenever absence removes an input authority, the last certified transcript prefix becomes an immutable anchor. Proofs must match every anchor, so later signers cannot rewrite a departed participant's input history.

Every resolved batch increments the epoch. Live progress can resume only with a jointly signed checkpoint at the exact end of a newly completed forced batch, newer than the retained checkpoint and in the new epoch. A pre-dispute checkpoint cannot replay to restart deadlines. Published forced commitments must resolve before resumption. Optional checkpoints and frontiers always need all original input keys, including removed participants. An absent key can prevent live certificate resumption but cannot prevent bounded forced progress or proof settlement. This prevents remaining keys from pinning a deliberately unprovable checkpoint over a departed winner.

Dropping below the manifest's minimum active participant count moves native state to proof submission. The adapter must prove the resulting outcome. In SORA Cars, a sole survivor receives a technical win only when no participant already finished first; no timeout shortcut pays an unchecked claim.

## Custody and qualification

Custody uses a non-signing derived public key and a session-specific domain. V1 stakes require a globally scoped fungible asset: the manifest does not yet freeze a data space balance scope. Creation, positive-stake joining and funded snapshot restoration reject assets restricted to a data space. The browser pins its intended XOR asset separately. New custody must be empty. Only the exact native wallet-authorized entry transfer may credit retained custody; unsolicited transfers, minting and generic credits are rejected so an enormous deposit cannot make fractional withdrawals unrepresentable. Generic transfers, burns and unrelated escrows cannot debit native custody, including closed sessions.

Private one-shot movement capabilities bind funding, proved awards and later withdrawals to their exact retained session. Wallet removal/rekey and asset-definition removal remain blocked while outstanding stakes or claims depend on them. Domain deletion checks its indexed asset definitions before any cascade mutation, so it cannot bypass those retained reserves. A paid winner no longer retains a wallet reference merely because a different winner still has an unpaid claim. Custody identities remain reserved after all payments. Exact custody indexes and bounded wallet/asset reference counters make these guards independent of total retained game history; skipped indexes are rebuilt and checked from authoritative session records on load. Rebuild rejects duplicate participant wallet or input authorities, invalid custody, excessive payout precision, incorrect active liabilities, and claims inconsistent with the immutable proved awards. A closed liability must equal the sum of outstanding claim amounts. Restored sessions must belong to the node's network. A failed rebuild does not publish a partial index. Zero-stake sessions skip transfers but still require an existing participant account and reject custody itself as a participant.

A session fixes its terminal awards once, only after history-bound execution proof verification. Once checkpoint selection is sealed, a terminal proof may settle during either forced phase as well as the explicit proof phase. Unused controls after a proved terminal tick cannot require continued play or a final signature. A Stock race leaves the forced phases with the batch that finishes it, so it settles only from the proof phase. A post-start timeout cannot refund away another participant's provable outcome. No-winner refunds and tied payouts are determined by the verified outcome and immutable policy. Refunds return each original stake exactly. The session freezes payout precision at admission: the asset's fixed scale, or the protocol maximum of 28 decimal places for an unrestricted asset. Tied winners receive floor-rounded equal shares at that quantum. Any remaining atomic units are distributed one each in increasing permanent winner-slot order, so awards differ by at most one indivisible unit and exhaust the exact pool without a house fee. Admission checks every bounded roster/winner count for representable pools and payouts before funding, including large unrestricted quantities. No later asset lookup chooses a new rounding policy.

`GamePayoutClaimV1 {slot, amount, remaining}` records each nonzero award in increasing permanent slot order. `amount` is immutable; `remaining` can only decrease through a successful exact withdrawal. If the complete initial batch passes existing asset controls and checked destination arithmetic, all payments occur atomically and remaining amounts are zero. Otherwise the native result still settles, no payment leg is applied, and the complete backed claims remain in custody. Mutable issuer outgoing controls, incoming restrictions, holding limits and Numeric destination overflow cannot change a proved award or veto terminal result recording; they may still prevent an actual withdrawal until its destination or restriction changes. Settlement status therefore denotes a finalized result and award entitlement, and does not by itself mean every wallet has been paid.

`ClaimGamePayoutV1 {session_id, slot, destination, amount}` permits anyone to retry a positive amount to the original wallet. Redirecting to another existing account requires that original wallet's transaction authority; the gameplay input key has no such permission. Partial withdrawal can avoid destination overflow without withholding another winner's payment. Every claim still respects the asset's current transfer controls. The closed session's liability remains the sum of `remaining`, and custody protection and relevant account/asset references persist until that sum is zero. A failed claim cannot consume entitlement or reduce reserves.

Every settled session records `verification_id` and `settled_at_height`. The latter identifies the settlement block; the receipt identifies the first mathematical verification and can predate settlement. `FindExecutionProofVerificationById` and `GET /v1/games/verifications/{verification_id}` return one bounded receipt `{profile_id, statement_hash, proof_hash, verified_at_height}`. The receipt's canonical envelope remains in its finalized verification transaction, discoverable at `verified_at_height` and authenticated by its hash; it is not duplicated into every state response. A stand-alone verification receipt proves mathematical validity only. Settlement still performs complete native session-history checks before any payout.

Core adversarial tests cover missing, duplicate, stale and wrong-domain signatures; preserved pending inputs; fixed challenge deadlines; forced progress and participant removal; custody retention, burn and unrelated-escrow bypasses, reference-count overflow and restored-index integrity; disabled funding; invitation replay; and checkpoint replay prevention. A four-state deterministic replay unit test is not a four-validator network qualification run. Live-stake release additionally requires actual validator finality/dispute/settlement runs, independently authenticated proof-and-ledger verification bundles, clear browser trust labels, semantic proof mutation tests and bounded proof time, verification time, memory, payload and gas evidence.

The four-validator release test compares two separate surfaces at an identical committed height: an independently authenticated finality artifact covering the execution-witness commitment, and the locally retained complete WSV checkpoint. The feature-gated, read-only `Kura::local_wsv_checkpoint_hash_for_tests` uses the existing bounded native checkpoint and commit-manifest codecs, requires their exact height/block/digest/artifact bindings, and returns no result while publication is incomplete. The canonical WSV hash covers serialized consensus World records, including sessions, assets, proof receipts and NFT custody; only bootstrap and topology caches are excluded. Equal local WSV hashes establish local test convergence and must not be described as a publicly quorum-signed full-state root. The four-validator run remains a required release gate.
