# Status

Reviewed 2026-10-07. Iroha 3 remains under implementation and qualification.
Component checks cover substantial portions of the system, but the combined
source has not passed the complete workspace, SDK, hardware and release gates.
The [roadmap](roadmap.md) lists outstanding outcomes; the linked specifications
hold detailed acceptance criteria. Routine repair receipts belong in PRs and CI.

## Current implementation

| Area | Current state | Remaining qualification |
| --- | --- | --- |
| Taira preservation | Occupied deployments retain their ledger on incompatibility. The [full-state genesis rehearsal](specs/account_id_commitment.md#92-owner-decision-and-taira) passed restart and replay on disposable four-seat permissioned and founding-epoch NPoS networks. The NPoS case preserves one direct ABI V1 deployment and a funded native lock. Restart requires the authenticated donor bootstrap. The [archive readers](docs/source/stock_replay.md#reconstruct-the-two-closed-taira-parliament-decisions) authenticated the original chain through 22,483 and reconciled 24,651 receipts and the projected NPoS schedule. Two isolated reads of that donor reproduced 174 reserved multisig IDs, five closed runtime decisions and the proposed runtime. An in-place upgrade at a freely chosen last old block is in implementation: it keeps the genesis, NPoS, balances and history. The [authorization workflow](docs/source/sumeragi_pq_archive.md#review-the-proposed-one-time-runtime-and-contract-authorizations) separates the runtime receipt, the optional consents of contract authors, the release and transition approval and the migration certificate. Original contract programs are kept unchanged. Those of the old ABI are refused until their author supplies a new image. | Build the release from a signed commit, rehearse the complete upgrade on the retained data, bind the lanes that continue and obtain four validator signatures for each of three approvals. No approval has been signed and no upgraded block exists. [Certify both successors](docs/source/sumeragi_pq_archive.md#certify-the-native-transition) before cutover. Public genesis and cutover, later NPoS epochs, beacon handover, runtime captures, account inspection, native voting, execution, witnesses and paid SCP1 remain unqualified. |
| Stock game settlement | [Four-validator local networks](docs/source/stock_replay.md#paged-verification-on-15-december-2026) used ML-DSA-65 genesis, native votes, execution certificates and State witnesses. Chromium submitted all four paid entry transactions through local Torii after encrypted wallet approvals. Rust reproduced each signed transaction. Independent Rust and desktop relayers cleared the 6 XOR test pool through direct delivery or a separate claim after peer restart. Paged readers authenticate contiguous decisions from genesis and retain the reviewed row through execution. [Commissioning and keyed checks](docs/source/stock_replay.md#commissioned-publication-checks-on-15-december-2026) activated both signed changes on four local daemons. The native SDK verified all six paid-race receipts through the mirror. On separate commissioned networks Chromium submitted paid entry through height 16, and the desktop independently signed settlement at height 18 and recovered its receipt. Lean covers entry and pot conservation. [The 16 December reruns](docs/source/stock_replay.md#commissioned-reruns-on-16-december-2026) recovered both approvals in new wallet processes and authenticated every mirror receipt while one vote endpoint was withheld. The [commissioned claim](docs/source/stock_replay.md#commissioned-claim-on-17-december-2026) preserved the full six test XOR through another restart and reconciled both drivers and the reserve on all four nodes. [Queue admission](docs/source/stock_replay.md#queue-admission-during-keyed-publication) releases the lane lock before retrying a busy State read. | [Operator tooling](docs/source/stock_replay.md#operator-publication) covers validator commissioning, [bounded public vote delivery](docs/source/sumeragi_pq_archive.md#relay-public-votes-between-hosts), scoped keyed row retention, witness publication and receipt assembly. [Signed genesis planning](specs/runtime_upgrades.md#founding-a-global-root-with-scheduled-keyed-state) and the [combined rehearsal](integration_tests/tests/native_game_sessions/stock/operator/keyed.rs) target fresh fixed four-validator Global networks. Production needs independent operator custody, qualified costs, replicated public services, cold replay sizing and matching signed releases. The [validator identity checks](docs/source/stock_replay.md#validator-identity-and-epoch-randomness) extend through staking, elections, DKG and restart. Taira and Minamoto require NPoS with a BLS threshold beacon. A [funded PQ NPoS rehearsal](docs/source/sumeragi_pq_beacon.md#funded-race-check) crossed the native boundary using retained originals and encrypted custody. The Rust wallet, JavaScript SDK and desktop independently verified the public evidence. The [native peer worker](docs/source/sumeragi_pq_beacon.md#native-execution-and-replay), read-only replay path and paired native and execution key approvals are implemented. The [four-daemon PQ gate](docs/source/sumeragi_pq_beacon.md#rotation-and-recovery-checks) verified encrypted peer delivery, two draws, recovery, H17 settlement and a fresh desktop review on a disposable network. The [eight-process rotation test](integration_tests/tests/native_game_sessions/stock/operator/rotation.rs) passed through H24 with full replacement, two operator restarts, cancellation and independent reader recovery. The [Chromium handoff](docs/source/sumeragi_pq_beacon.md#browser-race-across-a-handoff) passed on two fresh local networks on 20 December 2026. Non-signing observers archived the H23 opening before the H24 checkpoint. A third party settled at H26 after replacement and two restarts. All eight replicas agreed on the six test XOR credit. A fresh wallet renewed its witness policy and checked both receipts without signing. The game verified the same payment independently. Qualification on separate hosts, cold custody restoration and independent review remain open. The local NPoS generators and staking CLI accept ML-DSA identities and [export rotation evidence](crates/irohad/BEACON_BOOTSTRAP.md#export-rotation-evidence) from consecutive bounded journals. The rotation and custody commands verify each original page from signed genesis. The wallet checks the selected policy before an Open quote and at approval. Only the [original Taira testnet](docs/source/stock_replay.md#taira-testnet-policy) offers an explicit opt-in to historical BLS votes and the BLS election beacon. This profile cannot provide end-to-end PQ finality. |
| Contract-controlled asset locks | Typed native lock instructions, immutable controller terms, authenticated executor dispatch and Kotodama host operations are implemented in source. Original payer ownership and independent claim/refund windows are retained. | Current-source compilation, ABI inventory/hash regeneration, native authority/custody tests, controlled waterfall composition and application integration remain open. Existing deployed hosts do not qualify the added contract ABI. |
| Live runtime upgrades | [Design](specs/live_runtime_upgrades.md): definition and lifecycle contracts (`iroha_data_model::runtime`); the release catalog with its frozen, pinned baseline (`specs/runtime_baseline_catalog.json`) and release additions after it (the endorsed runtime-upgrade proposal, then native game partitions), each published as its own native implementation, interfaces and storage and activated by a change set the catalog drafts (`runtime::draft_addition`); a new World is founded on the baseline and holds its definitions and root selection; the World root and snapshots hold only storage the selection installs (a restore reads an uninstalled member, top-level or of the trigger set, as its empty default), and installing storage starts a table empty and a cell at its published initial bytes; execution runs the implementation the selection binds, resolving every instruction, with its restrictions and the obligation it acts on, before any type-dependent check on every execution path; stable envelopes: a wire ID a release does not register decodes to an opaque envelope that re-encodes byte for byte, and every release stops at the same envelope with `definition_inactive` or `malformed_payload` (the mempool refuses such transactions); change sets of the universal root are proposed through Parliament under the committed `runtime_upgrade_policy_v1` notice, the baseline proposal in its frozen layout and the endorsements of the `runtime_provenance_policy_v1` release signers in the endorsed-proposal release addition (binding once a change set activates it and restricts the baseline proposal), freeze a bounded support window at scheduling and require signed support from every validator scheduled for the actual activation height. Ordinary changes wait at block start for support or elapsed notice and hold later changes until activation or lapse. Certified Taira plans and Spartan cutovers have a single eligible height. Admission checks the carrier height and node signing checks the next block. Valid support follows each validator key across roster changes. Relays cannot reduce the signed expiry or, at equal expiry, the tested checkpoint. A node whose release cannot execute the resulting selection stops as recovery-required with a reason naming the selection, which `GET /v1/runtime/release` reports before the boundary; peers refuse a peer whose release lacks an active host profile; the committed runtime emergency panel contains definitions from the next block under a renewable lease, and its ratification case records governance review and resolves once change sets take over its restrictions; live escrows and AMX participations keep completing through admission closure and completion-only, no activation strands them and executor replacement waits until they drain; `iroha3d --check-replay` replays a copy of a stopped store with a candidate release and names the first differing commitment component; an operator drafts an addition's activation from the node's release catalog (`POST /v1/runtime/upgrades/draft`, `iroha ops runtime upgrade draft`); the independent `iroha.runtime.lifecycle.v1` addition, compiled over the baseline, Time, Ironwood and Ironwood-with-Time families so a root activates it from the selection it executes, is the kernel's lifecycle State, inert until a change set activates it: an obligation registry in which an owner commits the exact instructions that complete its obligation, performs each once through admission closure and completion-only, and executes captured bindings beside replacements through a temporary context while retaining required code, storage and root-wide profiles; a migration engine that copies old storage into its successor in bounded stages behind a block-level write barrier, cuts over, drains and retires the empty storage through three governed change sets, and which the emergency panel suspends by closing a running migration's admission; the selected deferred-consent service captures trigger incarnations and multisig occurrences, checks execution and approvals, and accepts explicit current-binding consent only at registration; the committed checkpoint policy captures exact finalized State at cadence heights with bounded handoff to the checkpoint store beside rolling snapshots; and the boundaries of the root's history, the adoption anchor and the startup floors, each requiring a keyed selection and every validator's statement after the node checked the record against its own certified history, with Kura durably retaining the highest authenticated boundary before snapshot selection, below which nothing is restored or re-executed; operator routes and CLI draft a migration's steps, have a node sign its anchor statement from its own store, and relay every validator's statements; the stopped-node `--attest-runtime-floor` command connects exact retained-checkpoint restore and certified catch-up through a sealed signing owner, while the live route refuses artifact-only evidence; combined-candidate qualification of this corridor remains open; Taira adopted the foundation at its upgrade checkpoint with a660d601da, whose configuration-authorized import is deleted with the predecessor's root rule; the checkpoint stays as the history boundary, which Kura checks against the stored block and below which nothing is re-executed or replayed ([as built](specs/runtime_upgrades.md)). | The [ordinary IVM profile](specs/runtime/ivm_host_profiles.md) binds the first-release ABI and metering schedule. The November 18 owner decision authorizes a distinct release wire identity and coordinated decoder rollout for certified C10 outputs. The dormant `iroha.runtime.ivm_c10.v1` addition, registrations, captured storage and selected dispatch are implemented; the [disposable four-validator campaign](integration_tests/tests/taira_keyed_state_campaign/parliament/upgrades.rs) has enacted C10, the lifecycle kernel and all three Stock migration steps through Parliament. It verified bounded staging and drain, restarted mid-migration and replayed four stopped copies from the approved C10 schedule through retirement. Combined-candidate qualification, public decoder rollout and live root activation remain open. Installed definitions stay immutable; baseline code is deleted only after governed retirement, obligations drain and the authenticated checkpoint startup floor passes its last use. Fresh combined-candidate Core, data-model, Torii and irohad validation and network qualification; captured-execution and deferred-consent combined-candidate regressions, qualification of the selected contract kernel host profile and native escrow, AMX and game capture services, including the certified two-root game reservation/export/import/acknowledgement protocol before live activation; governed activation in the real-network test harness; replaying a certified handoff through delayed activation and restart, and implementing and qualifying temporary replacement of a withholding member where a spare exists; completing [native write coverage](specs/runtime_baseline_family_writes.tsv) beyond the exercised consensus-key paths, tracing reads and scans, and enforcing capabilities per instruction family at dispatch; validate the new original-signed anonymous runtime creator and typed admission adapters; qualify the G3 receipt and atomic World effects under production authority beyond the single-genesis rehearsal; qualify Parliament governance-clock/ballot authority (`PARLIAMENT_BALLOT_QUALIFICATION_V1` remains `None`); complete-State coverage, which first needs the node-configured policy cells in committed State and a decision on the pinned history; checkpoint and durable-boundary qualification, qualification of original-image checkpoint replay across pre-acknowledgement crashes, repeated startup, interrupted staging and original-resource retries, qualification of the connected portable checkpoint export, sparse Kura bootstrap, DA reconstruction and original successor replay without earlier bodies, qualification of bounded operator-authenticated peer delivery and copied received-store replay, permanent retirement history and every-root/known-alias receipts; authenticated child-local alias coverage, reviewed source ownership and the oldest-floor deletion rehearsal; on Taira, verifying the activated [Parliament bootstrap](specs/runtime/taira_parliament_bootstrap_v1.md) and proposer authority, enacting the separate lifecycle change set with unanimous support and ratifying the adoption anchor with every validator's statement; qualifying each later release against a copy of a Taira store with `--check-replay`, for which no report on a real Taira store is retained. Taira's public `/status` reported build `a34b1e7a60` (the release that carries the data space retirement), wire schema `072924c3…` and 12,795 blocks on 2026-11-14 10:50 UTC; per-seat binaries are the deployment owner's to confirm. `59db2e2917` served authenticated release and upgrade reads (verified 2026-11-08); anonymous operator requests retain `401 operator_signature_missing`. The exact-source SoraFS authority candidate still requires native validation, copied-history replay, a complete activation inventory, committed runtime-upgrade notice policy and genuine current Parliament approval. The retained earlier-history fixture replays unchanged to its original root and execution tip. |
| Sumeragi | The sans-IO core, simulator and node driver are integrated; the previous consensus runtime is removed. Certified results bind ordered events and the roots selected by the governed commitment profile. The keyed State profile binds complete native State and World rows. Restored body requests retain verified live Sync responders through source-list saturation; invalid deferred certificates trigger a bounded refresh. An authenticated original-leader payload manifest prompts the missing-proposal request, and deterministic parent/input time floors are rejected before local clock refusals (simulator and native executor). The four failing seeds of the 2026-11-10 10,000-seed sweep (F9 2124, F31 1475, F34 6117, F39 2572) are fixed and retained as named regressions. Production consensus uses BLS12-381 for finality, committee handoffs, probe echoes and signed RS16 availability. The [hybrid BLS12-381 and ML-DSA-65 design](specs/sumeragi_pq_finality.md) has component support and awaits governed activation. The driver admits bodies before a write can enter the persistence queue and reclaims unpinned bodies after a covering lock or, under sustained pressure, a covering durable timeout quorum. The [two-certificate rule](specs/sumeragi.md#73-tc-rule-jolteon--hotstuff-2-style-and-why-there-is-no-voter-side-lock-check) permits fresh work on a missing high only with independent contrary evidence. Unbounded signing histories, permanent disk failure and loss of verifiable custody remain outside the progress guarantee. Plan for one store per instance, or (1 + lanes) × (B + M) logical bytes at a common maximum. A verified signature of the active key that its safety record does not cover halts the instance (SR46). The native driver records the contradiction before reporting the halt and refuses that key on restart until quarantine or key replacement. If the first uncovered claim fails verification, the node drops the whole message. `--sumeragi-storage-restored` quarantines restored records so previously logged keys re-anchor (§7.4 rule 5). A global installation alone cannot recreate an active lane’s missing safety record. Generated launchers assert freshness only by consuming a first-boot token. | [Four file-backed drivers](crates/iroha_core/src/sumeragi/driver/tests/f40_file_pressure.rs) recovered at fixed byte quotas and with 4,090 occupied proposal slots per driver. The entry-limit case uses preloaded signed availability data in addition to the disjoint Prepare histories. The [four-daemon soak](integration_tests/tests/sumeragi/full_capacity.rs) also passed with disjoint signed proposals generated offline. With all 4,090 ordinary slots occupied per daemon, the validators healed, released custody before application, agreed through height 5 and resumed signing after restart. Current-source qualification remains open: all simulator scenarios at 10,000 seeds on the fixed source, the complete current mutation registry with nonignored native controls, full workspace tests and strict lint, rebuilt native SDK artifacts, signed RS16 loss/withholding, lane isolation/restart and authenticated accelerated restoration. Test discovery and exact terminal accounting follow the [current validation contract](specs/sumeragi_goals.md#current-validation-contract-2026-10-12); earlier source results and fixed historical test counts do not qualify the current candidate. Rollback detection is opportunistic. A crash before any marker survives loses the unacknowledged input and the rolled-back key can still sign. The distinct public halt reason remains open (N1). A restored node counts against the `f` fault budget. Correlated restoration of more than `f` validators is outside the model. There is no external signer fence. If more than `f` members of a new lane have import marks after global installation and lack lane records, the committee needs key rotation to start. |
| Lanes and data spaces | Fixed/elastic lanes run as Sumeragi instances. The global chain merges certified lane blocks and executes every merged transaction serially on every global validator: lanes add admission and certification capacity, not execution capacity. The global ceiling is the block input slots per block cadence (11 per 1 s block on the bootstrap FASTPQ profile); merged frames pay slots for their bytes, and the global input ceiling limits elastic scale-out. The daemon can host an independent signed data space root with its own State, Kura, allocation pool and native context archive. Explicit and managed Kagami AMX bootstrap retain the parent's original G1/H2 and stage the participant in private genesis. Explicit administrative parent registration retains its original signed request and authenticated native outcome; the resumable proof source can detach from its State view. Lifecycle/restart have component and node coverage. | Current-source qualification of managed registration and detached proof custody, complete outbound funding, durable validator relaying, network isolation, fixed- and proportional-load measurements on real peers against the global ceiling (F13 Scaling), block-gas reservation for merged and own inputs, executed-wire bounds for FASTPQ transfer transcripts and AXT envelopes, and restart. |
| Application data availability | A four-validator local network finalized a signed multipart commitment and pin intent, registered the package with three funded providers, and reused that order on retry. Two restarted providers served byte-identical recovery after the ingress went offline, including recovery with one data shard withheld. [DA commitment and publication](specs/da/commitments_plan.md) | Release-artifact and SDK qualification, and availability across independent hosts. |
| Makoto observer | The checked-native node follows executed blocks through the [stock signed Torii subscription](tests/interop/makoto/check_live_wire_sources.py), verifies BLS certificates and persists canonical blocks. From its issuer-authenticated genesis it matched 192 live receipts across a 4→7→4 committee change against two Rust Kura stores. A second run from height 193 matched both Rust stores through elections at heights 257 and 321. It recovered a 16 MiB proposal from a second validator after a 65,536-byte disconnect, followed two more 16 MiB proposals and matched all four Rust stores through the next commit. The [SoraNet admission test](tests/interop/makoto/check_profile_bootstrap.py) refused the declared capabilities because the baseline IVM host is incomplete. Native execution checks cover transparent asset operations, registered confidential proof receipts and deployed contracts that read the certified height, signed transaction clock, signed Ed25519 caller, authenticated chain ID, a reviewed Boolean argument, and the registered contract address and entrypoint. The native 513-lane handshake profile matches the stock profile byte for byte. | Complete the active baseline IVM host and qualify ordinary SoraNet admission. Independent full State execution, proof transaction admission and retention, sponsorship, governed keyed-profile transitions and voting remain open. |
| Storage and execution | `lanes::LaneRunner` and `SumeragiLaneMerge` are the production path. Kura owns a shared fail-stop gate and authenticated native tips/journals. | Original funded execution custody through acquisition, certification, publication, replay and retained-generation reclamation. |
| Configuration and DPN | Private data space definitions are separate from validator settings. `iroha dataspace plan/apply/status` derives artifacts and retains once-only transactions under one budget. | Profile-based generator closure, four-daemon paid deployment/readback and physical isolation. Owner-node provisioning is outside this path. |
| Native multisig | [Occurrence identity](specs/multisig_proposal_occurrences.md) is being implemented across execution, rooted evidence, SDKs and applications; instruction commitments remain separate. Torii account history projects matching executed occurrences and applied batch receipts, excluding proposal intent and rejected legs; 21 focused tests pass, including nine certified-chain regressions. | Same-candidate replay, cancellation, controller-change, SDK and rollout validation remain open. |
| Kagami/Mochi developer experience | `kagami node init` writes one node's `data_dir` keys and a starter config that includes a shared `network.toml`; `kagami network create` checks the collected `3f + 1` roster and PoPs, signs genesis with a fresh key and writes that file, so separate machines form a network without moving validator keys. A node file needs only per-network values: state paths, transport and streaming keys, the streaming codec tables (compiled in) and governance/VPN accounts (valid for any chain prefix) default, and addresses accept plain `host:port`. Shared config-free native localnet, owned processes and workspace contexts use `iroha_deploy`. Default startup uses four validators and a funded developer account; storage remains explicit through `--with-storage`. Fresh networks retain bound ports through worker and validator startup; retained generations preserve their endpoints and profile. The standalone CLI package and extracted Mochi bundle, built unsigned with the release profile on macOS ARM64, pass one-call source, bytecode and local-package deployment, execution, restart, recovery and reset. Native parent discovery uses signed genesis and consensus certificates without a separate publisher. | Live Taira attachment remains unverified: the deployed account capabilities contain a retired field and noncanonical signing-algorithm order rejected by the current client. The installed-runtime regression verifies attachment and parent anchoring against a disposable four-validator Sora parent on loopback with funded faucet and account onboarding. The four private validators, four parent validators and test ingress shut down after checking private-payload isolation. Mochi’s headless walkthrough passes real quickstart, deployment, calls, views and state listings; native macOS ARM64 window checks also pass source deployment, calls, views, recovery, restart and state browsing. On a fresh loopback parent, the native window attached the retained child after a startup timeout and retry. Its Network ID and block confirmation matched the signed parent record. UI Stop reached zero validators and teardown closed all 20 listeners. First-attempt startup reliability, advanced storage, other platforms, signed OS bundles and reference-host latency remain open. See the [developer goals](specs/kagami_mochi_devex_goals.md). |
| Rust client | Immutable account contexts, owned async transport, explicit blocking capabilities and typed fee quoting are implemented. Native one-call private-settlement preparation and recovery are owned by `iroha_private_settlement`, above the SDK and CorePrivacy; the base SDK retains prepared settlement orchestration. | Current-candidate component and whole-network qualification; remaining capability/consumer migration, unified errors and network cancellation/finality/authorization coverage. |
| Native payments | Single payments reuse `SettleAtomic`, payer-owned business identities and immutable successful-output receipts. Four-validator runs recover paid settlement, concurrent gateway submissions, included rejection and linked full and partial returns at the idle final tip. The bank inbox credits once. The Rust API separates explicitly paid `submit` from `resume`, which has no new-carrier signer or builder; rejected recovery stays unsettled, and a fresh paid retry needs explicit authorization. Receiver-signed returns preserve the original success. Each return has its own authenticated reverse receipt and consumes the same remaining principal. Unresolved AMX decisions retain authenticated epoch contexts through handoffs. One committed `root_fees_v1` policy now owns Global and private rates, currency, sink, sponsor custody and exemptions; each block uses its predecessor policy. A governed child selection enables explicitly enrolled programs backed by restricted local custody. Local `release` and `deploy` runs verified [private sponsorship and parent anchoring](specs/nexus_fee_model.md#eight-validator-parent-anchoring) across four child and four Global validators. Both roots recovered their certified fee histories after restart. A separate three-root run recovered the original AMX settlement with the Prepare account empty and a dedicated recovery signer. AMX approval carriers expose a complete World inventory only to current full-ledger readers, with permission rechecked after proof production and before delivery. | Core verifies signed genesis policy cardinality, predecessor pricing through a paid rate change and final-tip replay. Compiled profile and AMX digests match their golden hashes. Competing returns exhaust a funded ceiling on the certified test chain. Rust and JavaScript check the same executed payment and return vectors. Broader SDK delivery remains open. The [native AMX cases](integration_tests/README.md#autonomous-two-bank-amx-acceptance) cover funded PvP, quorum loss with delayed Abort, owner revocation and regrant, and recovery at all ten relay publication boundaries on one candidate with three independent four-validator roots. A paid Expire produces the certified Abort while bank B is offline. Bank A refunds before B returns. The fixture checks B’s late vote against its certified Prepare and verifies original signed carriers, principal and fees at the idle tips across restart. Read-role revocation survives restart independently of debit consent. At commit `ba47c243ee`, the four-validator 10 MiB payment and included rejection twice completed restart and both Strict replays within 120 seconds on the default stack in each of the debug and `local-release` profiles. All validators agreed on the idle H3 decision, one payment receipt, two fees burned and 250,000 units still returnable. Transport sealing and `poly1305` are compiled optimized in both runnable profiles, so a 10 MiB proposal's rows arrive in 1.1–2.2 seconds instead of 9–17. The SDK recovers both carriers on every restarted validator, pairing independent journals across distinct validators. A node answers HTTP 429 while its single native-finality or complete-World capacity, or its parallel-query capacity, is in use, by admission design; the payment SDK waits out the parallel-query refusal within its observation deadline, and the AMX harness retries only these refusals within 60 seconds. Startup replay issues the context-archive barrier and the query-index marker once when it ends. On the same AMX candidate, the 4→7→4 Global rotation delivers three handoffs to both bank roots. A delayed epoch-zero Commit settles once after restart. A separately paid replay is rejected, and the per-root fee and customer audits close without successor traffic. The audit reads complete-World cuts from any active validator and lists assets through the signed collection endpoints. The AMX relay releases its State view before delivery. Before the ordinary sweep it probes certified epoch intervals forward from H2 or the height after the latest confirmed boundary. Independently verified handoff success permits ordinary delivery while unresolved local fees retain their original custody. With one proof read per visit, the relay can resume both the exact carrier and a growing handoff scan across restart. Under load, a restarted relay took two to three seconds per ordinary height and startup replay spent 93–97% of its time re-executing blocks. The final release candidate needs the same coverage. Of the [payment acceptance flows](roadmap.md#sora-nexus-payment-acceptance), the private-settlement five-second end-to-end measurement and complete combined-source qualification remain open. |
| Kotlin/JVM | Kotlin owns the SDK, HTTP/SSE/WebSocket, attestation tools and JNI API; Java consumers exercise that API. Swift and Kotlin exercise native finality advancement with shared Rust-produced proofs and a certified checkpoint. Android JVM and host-native tests use the ABI 34 bridge. Kotlin matches all 453 signed-action IDs in the Rust registry, including anonymous runtime-upgrade creation, child-admin attestation and authorization, and generic-carrier artifact staging. Android Keystore alias existence is decided only by keystore2 `getKey` (API 31+); a Keystore error is never read as absence. | Refreshed native-source qualification after concurrent dependency changes; remaining Java/publication retirement, signed packages, CUDA hardware and Android/device qualification. |
| Other SDKs | Shared prepared-operation, signing, account and native checkpoint contracts are being migrated across Swift, JavaScript, Python and C#. C# uses the pinned .NET 10 MTP runner. Kaigi domains use the pinned Rust validator; the new bounded native Name validator now owns canonical Unicode admission for Kaigi and general transaction encoding, with mandatory export checks. Local macOS arm64 and Windows x64 hosts pass the gated C# SDK suite on ABI 34. Installed Python and portable JavaScript clients pass Windows loopback reads. The Windows C# sample signs locally after a live fee quote. | Qualify authenticated installed packages on all five native targets, live Torii, complete cross-SDK fixtures/consumers and release OS/architecture matrices. The separate live C# run still needs a trusted HTTPS VPN service. Authenticated installation remains open. |
| Torii collection queries | The 2026-10-25 Explorer block-feed source candidate adds height-range seeking, bounded partial pages through final public projection and fixed-size summaries bound to visibility and canonical source metadata. Initial source controls passed, but live qualification exposed a per-row runtime-projection panic under source exhaustion and partial pages that suppressed adaptive owner growth. The corrective candidate removes the unrelated World projection and preserves adaptive refusal provenance; focused regression validation and redeployment remain pending. Seventeen collections and eleven explorer feeds share the [query contract](specs/torii/collection_queries.md) across Rust, Kotlin/Java, Swift, JavaScript, Python, C#, CLI and MCP. Identity-ordered reads seek and stream; authenticated history checkpoints bound deep reads. Global-state collections execute once per read for exact totals and aggregates. History and explorer feeds explicitly reject unsupported controls. Signed query selectors have one feature-independent layout; client network context is explicit. [Contract activity and native events](specs/torii/collection_queries.md#contract-activity-and-native-events) have separate sources: activity projects committed top-level `ContractCall`s and consensus-bound metadata; event rows expose successful execution outputs’ authenticated emissions with immutable definitions and `provenance: emitted`. | Current-candidate live paging across data spaces and full SDK/native delivery qualification remain open. Current ABI-29 Swift framework, complete native SDK suites, SwiftPM Release consumers and iOS demo simulator checks require matching rebuilt artifacts; physical-device and signed public-release qualification remain separate. See the [completion goals](specs/torii/query_completion_goals.md). |
| Norito | Declared identities own canonical frames; payload serialization/reconstruction and explicit JSON key contracts are integrated. Payload contexts are closure-scoped and payload bytes are borrowed for an archived marker's lifetime, so safe code cannot keep bytes past their buffer (`norito.md`, "Payload context and borrowed bytes"). | Consumer/feature closure, fallible allocation ownership, physical model extraction and workspace runtime coverage. |
| IVM/Kotodama | The default compiler and execution path use [one ABI V1 engine](specs/runtime/ivm_host_profiles.md), header 1.1 (48 bytes), 32 registers, 58 opcodes and the `53704f53…` ABI hash. Gas limits ordinary execution. ZK mode additionally requires a trace bound. Prior artifacts require recompilation and new signed manifests. The governed `iroha.runtime.ivm_c10.v1` service selects additional registration and result types. The full release and downstream decoder gates are open. Cross-profile nested calls receive `PermissionDenied`. On installed C10 and lifecycle profiles, [17 Core overrides](specs/runtime/ivm_host_profiles.md) reserve any positive budget despite higher registry minima. A depth refusal can exceed a 1–15 gas reservation and cause local deferral. The uninstalled Oracle candidate requires 16 gas before reserving a call and handles subscription metadata serialization refusals. Selected definitions can still panic on those refusals. The first root or path request reserves Merkle storage from the image’s original pool. Ordinary non-ZK invocations that never request a commitment neither reserve nor allocate the tree. C10 selects register and trace observers at invocation entry. Syscall preparation uses a read-only quote. Every host executes through the sealed `SyscallContext`, including nested contract calls and Merkle proof operations. Core retains the original node-local `VmDeferral` across the boundary. The Core IVM host, AXT proof-envelope validator and covered instruction and guest-query buffers preserve local decode or allocation refusals for retry. A source guard checks common ways these paths could discard a refusal. The State pool accounts for the requested layouts of VM images, templates, Merkle trees, frames, return stacks, argument and return records, and idle runtimes. The State pool defaults to 2 GiB and configuration requires 1,889 MiB for one public runtime chain. Concurrent users, prepared artifacts and State captures may require more. Each Torii service has a separate 512 MiB default pool for public contract calls, governance manifest checks and cold DA proof, faucet, ledger, version and stream block reads. Warm blocks, State indexes and push replay retain their original owners. Production VM executions retain no per-access history. Tests and diagnostics can attach memory access logs explicitly. Core host and instruction scratch still includes infallible allocations. Proof-managed pool row reservations and SoraFS PoP decoding preserve local refusals through instruction execution. `VMError` distinguishes deterministic `Trap(VmTrap)` from `Deferred(VmDeferral)`. IVM uses the AXT ABI owner directly. The C10 roadmap tracks the remaining module moves. Compiler separation and state-free proof owners reduce normal dependency graphs. Source bundles support declaration includes and explicit module exports; authenticated error-message catalogs preserve nominal schemas. FASTPQ Metal uses one embedded-bundle admission owner; runtime source/path loading is removed. Ordinary Linux/Windows daemon dependencies include driver-loaded IVM CUDA; genuine bundle absence permits CPU build/startup, and supplied unapproved material is rejected. Original-pool idle-runtime rows and scoped committed/frozen account-rekey, trigger-contract and all four trigger-action captures are integrated; fresh compilation and runtime validation remain pending. | [Syntax and developer-experience completion](specs/kotodama_devex_goals.md): compiler/tooling integration, scoped authority, atomic call semantics, interfaces, emitted events and lifecycle behavior pass matching component/API regressions; examples and owned artifacts are regenerated and checked. Performance and [numeric calibration](specs/kotodama_numeric_v1.md) checks require raw Criterion samples and saved copies. Same-runner timing, both calibration hosts, installed native SDKs and whole-node qualification remain open. Lifecycle/custody closure, complete State/Kura publication, native execution proofs, anchored private invocation/AXT, coherent SDK regeneration and hardware validation. FASTPQ carries a source-pinned Metal bundle for macOS on aarch64; real-device qualification remains pending. IVM CUDA approval is `None`; genuine signed ten-family artifacts, driverless runtime checks and physical qualification remain open. |
| Formal verification | The [SORA Parliament and upgrade proofs](formal/lean/README.md#sora-parliament-and-governed-runtime-upgrades) connect jury approval of the exact proposal to its receipt, unanimous validator support, activation and preservation of registered obligations. Lean also checks compiled jury decisions and source-derived rules for proposal identity, receipt custody, G3 enactment and block-start activation against those models. [FASTPQ and native AMX Lean proofs](formal/lean/README.md#fastpq-and-native-amx-safety-and-liveness) cover CPU Goldilocks arithmetic and radix-two transforms, the 923-slot AIR evaluator, its 196,803-coefficient masked bound and numerator interpolation, the 606-term DEEP composition, five-round FRI linkage and honest completeness, and fixed-coin privacy of the algebraic openings. The [FASTPQ security reductions](formal/lean/README.md#fastpq-security-reductions) give conditional q77 soundness and simulation bounds in the ideal-oracle model. The separate [ArkLib proof](formal/fastpq_ark/CurveProof.lean) supplies the coding theorem for the four larger domains. The models also prove conditional ordinary artifact completion, cross-root escrow agreement, decision history coverage on restore, and conditional progress for decisions, expiry, initial custody reservation, funded retries, checkpoint recovery and settlement. The Sumeragi Lean model proves certificate and chain agreement, recovery after record loss, signed RS16 payload agreement and conditional repair, and bounded progress across successive heights under post-GST service and committee handoff assumptions ([theorems and scope](formal/lean/README.md#sumeragi-safety-and-liveness)). Lean connects compiled CommitQC admission, tip installation, FIFO body delivery, driver commit routing and applied-height acknowledgement. It checks the published configuration window, driver input selection and external certificate signer order under the documented helper and service assumptions. Lean also checks the compiled quorum and pacemaker level arithmetic, the exact timeout through its tight 69-level bound, and the Core's Prepare, Commit and Tick decisions ([implementation coverage](formal/lean/README.md#rust-rule-correspondence)). The [node driver proofs](formal/lean/README.md#reducer-and-node-driver-persistence) connect signed Prepare, Commit and Timeout packets at outbound polling to the covering same-key file, including queue supersession and the intact timeout restart fence. The [receiver proofs](formal/lean/README.md#incoming-votes-and-local-quorum-formation) connect authenticated incoming shares to exact-quorum agreement and bound local formation by the quorum-th serviced vote in a stable, quiet round. The [application proofs](formal/lean/README.md#from-a-formed-commitqc-to-blockapplied) prove same-height agreement of accepted notices across local, peer, sync and restart routes under the scheduled committee, signing and worker assumptions. They bound application time under explicit per-stage service and timer bounds, and derive the next committee’s QC from a serviced vote quorum. The joined Rust replay follows the same certificate through Kura retry, State publication and Core acknowledgement. The [global worker proofs](formal/lean/README.md#global-kura-append-retry-and-recovery) derive preparation, durable append and publication replies from native observations. They establish cross-view agreement of published execution digests, conditional progress through finite refusals and recovery of the logical prefix from a confirmed marker and consistent State image. For public lanes, Lean proves agreement on expanded global inputs, disjoint merged ranges per incarnation and a conditional bound in global commits for a certified frontier to advance ([multilane assumptions](formal/lean/README.md#public-multilane-consensus)). [Kotodama native verification](specs/kotodama_verification.md) proves source specifications before build. The typed Rust verifier rejects requests for bytecode comparison without a compiler session. The session and `koto verify --bytecode` check supported operations against the emitted image. Lean can recheck the certificates. The CLI binds [prepared-call gas bounds](specs/kotodama_verification.md#71-prepared-call-execution-gas) to the admitted profile’s schedule and the shared C10 pricing inputs. Execution bounds include fixed identity reads and counted loops with a common exit. Normal-return bounds also cover page scans, integer reductions, bounded NFT creation, recovery, selected AXT calls and [subscription charges](formal/lean/Kotodama/SubscriptionReturn.lean) after successful metadata construction. The [native queue model](formal/lean/Kotodama/NativeQueue.lean) covers the 51 Oracle price records. The formal workflow compares each syscall number, base, document register and byte rate with the compiled candidate. For prescribed sequences of ordinary debits, fixed Oracle quotes and native queues reserving the remaining balance, [Lean](formal/lean/Kotodama/OracleTrace.lean) gives the funding threshold, net debit, first rejection and direct fee projection under the candidate schedule. For mint and enable in either order with two argument moves, it gives the remaining gas on success or trap at every opening balance within the cap. The return proof also accounts for an ordered sequence of ordinary debits after both callbacks, including the first debit that cannot be paid. The [reserved dispatch model](formal/lean/Kotodama/Dispatch.lean) distinguishes completed gas charges from local refusals and callback unwinds under supplied host and trace outcomes. The [subscription model](formal/lean/Kotodama/SubscriptionBudget.lean) checks conditional payments, refunds and [prior output errors](formal/lean/Kotodama/SubscriptionEntry.lean) under that schedule. The mixed trace proof includes subscription charges and refunds. It links checked document and output failures to queue restoration and direct fee outcomes, assuming accurate host measurements and error classification. The [state read proofs](formal/lean/Kotodama/StateRead.lean) bound successful lookups and counts given a visit limit. The compiler still rejects unbounded counts. [Lean](formal/lean/Kotodama/FlowBudget.lean) checks peaks and refunds on finite paths, [ranked loop costs](formal/lean/Kotodama/LoopBudget.lean) under explicit [counter](formal/lean/Kotodama/LoopProgress.lean) and [allocation](formal/lean/Kotodama/ReductionBudget.lean) assumptions and [one emitted private-call graph](formal/lean/Kotodama/GuardedFlow.lean) against its suffix prices. Terminal syscalls pay their quote without a fallthrough edge. Host measurements and faithful execution remain assumptions. Whole-transaction gas proofs and same-revision release qualification remain open. [Network acceptance](specs/kotodama_verification.md#10-production-host-and-four-validator-qualification) requires certified shared-key and independent-key results from all four voters. The [source inventory](specs/release_runbook.md) covers the network harness and external FastPQ and Oracle inputs. Native builds still need authentication against the expanded mobile fingerprints. [Progress proofs](specs/kotodama_liveness.md) require fair service and settlement. The [finite payment model](specs/kotodama_liveness.md#finite-retry-funding) accounts for funded VM traps and rejected queued work, including controller records reserved before a later refusal. Delivery still requires faithful ledger observations, certified inclusion and host service. The [Core payment audit](specs/kotodama_settlement.md) reconciles a direct transfer against authenticated execution and adjacent State views. Mochi shows verifier results and the [instruction catalog](formal/lean/README.md), which covers every registered instruction and pins each model to its reviewed Rust handlers. [Conformance vectors](formal/lean/README.md#conformance-vectors) replay 133 concrete runs of the numeric asset, NFT, metadata, transfer-control, permission and role models against their handlers through the executor. All agree after guard-order and refusal-class errors in five models were corrected; no vector showed a handler defect. A four-validator network reproduced the baseline multisig alias-lease finding. The [multisig registration successor](specs/runtime_upgrades.md#multisig-registration) requires a derived registration identity and restricts TTL changes to the multisig account. A local four-validator child data space activated the successor under its signed administrator policy. All four validators applied the derived registration and verified finality from genesis. | Applying FASTPQ to Rust still requires proving that the verifier callbacks, ledger relation, conditional sampling and circuit operations match the model. Universal-root activation and node qualification of the remaining [instruction findings](formal/lean/findings) are open. The instruction theorems establish properties of the reviewed models, and the vectors test them only on their listed inputs and only for those instruction families. End-to-end verification of the remaining Rust handlers and host primitives, and the language constructs listed as unsupported in the verifier specification, remain open. |
| ZK delivery plan | The [plan](specs/zk_delivery_plan.md) and its [task graph](specs/zk_delivery_graph.json) own the ZK, privacy, authenticated-State and FHE work. Landed as source-checked contracts and inventories: plan and graph checks; the zk-X509 presentation interval with shared vectors and a checked six-term local holder budget; authenticated merged-event selection and quiet-chain scheduling remain open (X.6); the FASTPQ `air` interface with the shared-backend inventory; the IVM proof-coverage inventory (the queue refuses `IvmProved` and blocks reject it after binding checks. M.2 remains open for a canonical proved-invocation instruction); the first-release history and cutover contract with regenerated native pinned history and declared ABI, State-layout and execution-root cutovers (ABI V1 hash golden and carriers regenerated); the FHE ownership inventory; the RAM-LFE V1 contract with a cleartext reference; the State table and root inventory with the keyed-commitment contract (`specs/sumeragi.md` §16); the unified resource contract; the operation and admission-route inventory; the primitive and workload audit; and the runtime-validity census. The ZK validity limits and windows (45 bounds), pipeline execution limits (15) and fraud assessment admission are committed chain policy (`zk_validity_policy_v1`, `pipeline_validity_policy_v1`, `fraud_admission_policy_v1`); each block freezes its predecessor policy. Fraud controls cover authored signed genesis, actual paid settlement outcomes, fees and roots across different local transport settings, and strict final-tip restart. Verification gas uses the schedule frozen in each block. Shared crates: `iroha_fhe` (exact RNS, NTT, basis-conversion and rounding arithmetic, and the RNS-BGV starting candidate `iroha_fhe::bgv` with independent vectors, a tape-level cost model and consuming local threshold-subset opening) and `iroha_measurement` (phase and resource records, with `scripts/zk_resource_harness.py`). RAM-LFE affine normal forms now use shared packed routing with a public noise plan. Four development-only State-commitment candidates are measured natively and in-circuit (`specs/state_commitment_candidates.json`). | Complete operation deliveries remain open; the RAM-LFE V1 types and BGV candidate do not yet provide a production encrypted-execution path. No BGV profile is qualified. The 128-bit floor applies to both classical models and ADPS16 quantum. Measured affine and refresh profiles fall below it. The review profiles N32768/q6, N65536/q22 and N131072/q32 have incomplete coverage. RAM-LFE signed HKDF requires ML-DSA-87 authorities and still processes cleartext. MATZOV cross-checks and construction-specific reviews remain open; no candidate holds the maximum V1 class shape under instruction-by-instruction lowering; proved normalizing lowering with one fixed public schedule per class profile remains mandatory. The governed radix/BLAKE3 State commitment serves [certified row proofs](specs/ledger_state_finality.md) for the native Ironwood Python reader. The authored [BOI integration](specs/ironwood_boi_integration.md) still requires external application and four-peer qualification. The primitive audit leaves BN254 Poseidon and post-quantum findings open (F.5). Runtime validity is moved only in part (F.4): governance (`[gov]`), oracle, the remaining SORA Nexus consensus-policy fields (validator modes and capacity, endorsement, governance modules, fusion, autoscale, DA attester sampling) and the execution-policy digest still read node configuration; signature-algorithm admission (`crypto_admission_policy_v1`) and the pipeline gas identity read committed parameters in source and await certified-history and whole-node qualification; the `[content]` validity keys, `[settlement.router]`, `[nexus.uploaded_models]` and the two DA ingest quota ceilings are removed from the node schema; they are protocol constants until a governed change set activates the typed parameters `content_policy_v1`, `settlement_router_policy_v1` and `nexus_quota_policy_v1`, which the release publishes; post-genesis content publishing is the governed permission `CanPublishContentBundle` (`iroha.permission.content_publish.v1`), a direct account grant; these four additions are unit-tested on frozen working-tree copies and not activated on any network; the committed PIPA-R and STARK `enabled` fields and the node `[confidential]` switches remain; native STARK verification is compiled into every build (the `zk-stark` feature is deleted); Cargo features (the IPA and pre-verification family, SM/GOST/BLS/PQC, test-network hooks) and activation, qualification, lifecycle and manifest gates still decide validity or availability. The selected 16 MiB payload and canonical privacy budgets now accommodate measured structural maximum-proof carriers within the unchanged 10 MiB signed-transaction cap. The requester sync buffer charges each entry's canonical size (Sumeragi mutation ML35), a node refuses to start when its block-sync frame cannot carry its own sync budget, and genesis signing checks the payload/frame relation. Orchard and private-IVM public reserves carry a committed funded allowance; hidden issuance caps and cross-pool conservation remain open (P.2). Complete-invocation and restore policy checks are implemented. Native finality readers and consensus signing use the dedicated consensus suite, and focused Core consumers compile. The canonical decoder no longer overflows the default stack in the original AMX/attestation reproductions. Staged genesis now retains its original execution pool; private-root retained-artifact binding, concurrent snapshot-retry validation and downstream consumer qualification remain open. X.2 resource-policy agreement passes on its recorded four-validator candidate, including exact/one-over transactions, matching committed details, all-validator restart and local startup refusals. Its F.2/P.1 dependencies remain open. Private-settlement Strict startup uses shared retained-handle Unix/Windows sidecar storage with bounded staging recovery. Current macOS filesystem, Core sidecar, SDK workflow storage and Musubi journal/clock tests pass; Windows and Linux storage targets compile. Native Windows ACL/sharing, physical crash durability and complete network recovery remain open. Gossip profile/shaping reconciliation remains open; X.4 retains actual maximum native-proof commit/restart/replay. Kaigi native32 and invocation-scoped attachment custody have bounded native passes. [Kaigi](specs/kaigi_privacy_design.md) supports signed admission, subject-specific proofs, cumulative reporting and encrypted pairwise and group media. The governed [typed calls](specs/kaigi_sessions.md) add bounded tables, membership epochs, a media key per seat and settlement from prepaid deposits; Kotlin, Swift, C#, Python and JavaScript prove private calls through one shared client; [encrypted media](specs/soranet/kaigi_over_soranet.md) goes through one relay and a hub. Their component and SDK suites pass in local diagnostics. A local [four-validator diagnostic](specs/kaigi_four_validator_lifecycle_v1.md) verified Global history, call expiry, relay lease renewal and expiry, key rotation, retirement, concurrent admission, SDK group delivery, eviction, replay and two cold restarts. A separate [Torii loopback test](crates/iroha_torii/src/tests/lib_runtime_handlers/kaigi_membership_http.rs) verified signed private roster reads, grant revocation and fresh group keys after eviction on a certified keyed State fixture. A local [four-validator run after Parliament's vote](specs/kaigi_four_validator_lifecycle_v1.md#typed-calls-after-parliaments-vote) verified typed membership, in-memory media exchange, private usage, settlement and strict replay on all four validators. End-to-end media transport, the public relay listener, the owner's confirmation of the transport policy and release qualification remain open. The [current X509 maximum](docs/validation/maximum_x509_macos.md) verifies and replays within the byte and RSS limits but fails the 300-second deadline and phase-detail limit. Linux and delivery qualification remain open. Holder release refuses expired proofs. The [joint argument](specs/zk_x509_joint_private_relation.md#round-by-round-state-function-and-fiatshamir-lift)
is conditional on the complete relation, interactive and transcript
correspondence, correlated hiding and observation assumptions. Consensus
retains `JointSecurityReductionIncomplete`. Full forged-proof controls,
holder and SDK integration, side-channel review, current platform
qualification and four-validator delivery remain open.

## Immediate blockers

The [governed layout candidate](specs/runtime_upgrades.md#governed-layout-replacement-candidate)
has distinct wire contracts for 20 instructions and bounded migration programs
for 16 keys and 14 values across 28 tables. Live activation still requires
selection-bound instruction dispatch, typed State owners, snapshots and replay.
The live registry and storage guards still require qualification. The seven
[staking, epoch and AMX changes](specs/runtime_pq_genesis_storage_layouts.tsv) apply
only to fresh genesis. Parliament activation on a disposable network does
not qualify migration of retained State.

SCCP uses native finality, original committee/staking custody and the 199-byte
control leaf. Shared Keepalive and bounded due work, the native Prepare clock
guard, fast-pause lifecycle consumers, retained pruning and reconciliation
accounting are implemented. The governed `iroha.sccp.risk.v1` candidate
requires self-bond coverage and verifier runway for new exposure. Coverage
excludes lots still subject to earlier pending penalties. The candidate
checks completion paths across upgrades and emergency containment, bounds
gross releases and verifies pending counts and reserves on restore. Restore
replays the transfer and control commitments through both history images.
It checks the parent verifier at reconciliation, protects unpriced backing
and replays pricing and individual settlement debits across the latest block.
Signed voluntary contributions are available. Paired deployment events
are checked against original Taira rotation results. The EVM and TON candidates emit
the checkpoint immediately before each rotation, including handoffs stored
inline. The rebuilt contracts change the derived deployment addresses.
A route revision needs its asset defined with global balances and nine decimals,
and that definition stays while the route has a revision. Each node paces the
proof checks of fee-exempt transactions by source, and a proposer leaves a native
transaction that no longer fits for the next block. Proofs are still priced by
length. Prices that follow the signature checks would charge old blocks
differently on replay, so they need a governed selection.
Restore checks new rotation evidence against the original parent successor,
joins raised review floors to retained evidence and rechecks pending
replacement deadlines. A replacement verifier can reauthenticate an
installation at the reviewed floor. TON freshness requires the exact
current signing epoch for new exposure and reconciliation.
A conflicting source checkpoint at the pinned height blocks reconciliation
even after client advance, until a governed replacement client supplies a new cut. Live hold release requires proof under the active
client revision and a separate review of earlier effects. Combined snapshot, upgrade, recovery
and settlement qualification is required before selection.
The latest genesis profile enforces original G1
staking bindings and non-reusable reset identities; focused profile and signing validation passes.
Original-pool native light-client admission, self-claim integration and the
coalition-floor projection are implemented, with recorded Core/Torii/daemon
component coverage. Certified-clock and causal controls, pinned TON registration,
CLI terminal proofs and concurrent journal-step recovery have passing component
results. The merged clock/admission changes require fresh combined-candidate
qualification; the full Core mutation gate and combined node/CLI/SDK/workspace
validation remain open.
Parliament route installation requires both launch predicates and consumes the authenticated
certificate ID, effect hash and Policy Jury casting-open anchor. A test network can select an
operator in its original Global genesis. Only this account’s immediate `RegisterRoute`
enactment skips the launch predicates (§4.14.8 of `specs/sccp.md`). The timed-OVN adapter
refuses SCCP. The anonymous G3 path checks the original proposal, certificate and
Policy Jury opening before isolated enactment. The shared pass carries the
remaining budget through SCCP reconciliation and pause work. Release verification,
committed ballot capacity and checked worst-case latency are implemented.
Parameter changes preserve a qualified service. Both snapshot cuts check
pending production handlers and replay receipt admission by height.
G0 draws the independent pause panel from the original global pulse and
parent electorate. Endorsement, certification and enactment check current
eligibility. A restored quorum sets a due flag in the final Global overlay
for the next pass. The owner-signed record, reviewed service and reconciliation
evidence remain missing. Both launch predicates remain false and no attempt
bound is qualified.
The TON testnet minter `0:46D5A94B…C9379` is bound to the retained Taira network
`4978D0BD…886D91`. Public Taira is `2536F596…FAEE5B`, an unrelated genesis with no
TON testnet light client or route. Serving it needs validators on a build with the
second TON testnet profile, both launch predicates, a new minter and its Parliament
registration (`specs/sccp.md` §4.18), or a replacement network whose genesis seats
an SCCP operator (§4.14.8). `iroha sccp export-cut` saves the World cut
that unattended committee maintenance needs on a network without keyed State.
Component contract and Core results do not establish deployment readiness.
Qualification requires fresh four-validator finality, refusal of unqualified
governance and paired checkpoint replay on the same source.
Monetary transfer and live deployment qualification remain gated.

The Solana destination program (`contracts/solana/sccp`, `specs/sccp.md` §5.6)
passes a complete run on a local Agave 4.4.2 validator and is neither audited nor
deployed. Taira's side (§4.13.6) is implemented: a network takes it up by activating
the first Solana profile, and no public network has done so.

On local networks of four validators whose genesis seats an operator, XOR moves
from Taira to Ethereum, the TON testnet and Solana. Burns on synthetic Ethereum and
TON chains release on Taira, and the committee attests a burn that stand-in Solana
endpoints report (`integration_tests/tests/sccp_lanes`).

Native retail idle settlement now retains an original pre-output FASTPQ source
owner and exact receipt permits. Its bounded share of the frozen native pool
preserves capacity for SNS; balances, receipts, rewards, cursor, source quota
and execution witnesses commit or roll back together. Core checks source sealing and rollback,
monthly progress, the shared native budget with SNS and Parliament enactment
at its exact due height alongside retail settlement.

The Nexus proposal/status repairs and original invocation binding are preserved.
The paid Nexus workload exposed an AMX retry defect: a completed State visibility
publication incorrectly invalidated retained decoded bytes and halted the node.
The repair separates immutable decode custody from State authority; every retry
still authenticates the current committed parent. Native retry and parent
authentication controls pass. An earlier rebuilt candidate passed ten fresh paid Nexus
workloads, serial restart/readback of all sixteen validators and disjoint-lane
stop/restart, with all expected peer processes closing cleanly. Subsequent source
changes require fresh qualification of the combined candidate.
The retired publisher-custody fixture
cannot supply current admission evidence.
Full fault/leakage campaigns, optimized-build resource qualification and the
complete original funded execution graph remain open.

Native ceremony handoff preserves overlapping descriptors and read-only phase pipes.
The committee fixture explicitly pays for the first E+1 successor before authenticating
preparation: stopping exactly at the E selection boundary cannot supply E+1 evidence.
Paid real-XOR 4→7→4 passes on real peers on one frozen working-tree candidate with
`local-release` daemons: both rotation ceremonies within their original transport and runtime
deadlines, a slash while unbonding, return-boundary liveness, withdrawal of the slashed
remainder, all-seat restarts and consumed-plan rejection. The five-process double-sign slash,
the five-, eight- and eleven-candidate retention cases (one withholding an incumbent's
custody) and missing target custody pass on the same binaries. Lane retirement component controls
now cover original reads, publications,
historical opening joins, final-reader release and authentication/refusal propagation.
Startup reclamation now checks authenticated restore, the governed replay interval,
undo and evidence dependencies and exclusive frame custody. Qualification of physical
retirement and subsequent global replay on the combined candidate remains open.

Cell and Storage snapshot undo use explicit presence framing. A present null
predecessor survives restoration and reversion distinctly from an absent value.
Certified-history restoration keeps large genesis and successor authentication
temporaries in separate function frames. Its default-stack regressions pass without
raised stack limits. Strict startup refuses nonempty World-only snapshots, whose root
leaves transaction membership and other State-level fields unauthenticated, and uses
certified replay. Under the keyed profile a decoded snapshot stays a claim until node
preparation rechecks durable certified history through the successor, rebuilds the
complete selected State and matches the successor's parent root. A snapshot at the Kura tip has no
successor and is refused. Successor replay then reproduces the original publication and
row-proof custody. Local recovery covers a queued settlement across durable append,
publication and restart. The [interruption matrix](specs/sumeragi.md) interrupts a payment block
at five seams, from execution to publication. It restarts the durable image from genesis on
a World-only root and from an older snapshot on a keyed root, and reaches the uninterrupted
original's complete State. A pool or allocator refusal while building the cold image defers
startup instead of failing replay. Kura learns a history boundary from committed State
only on a keyed root, so a World-only root's committed anchor or floor never forbids
replay from genesis, its only restart path.

Taira's accepted schedule at 17,150 selected keyed State for 17,169. The
successor accepted at 17,173 names that keyed predecessor. Verify the current
selection against the live runtime before recovery. The archive through 22,443
still uses predecessor certificates. [Strict recovery of the original ledger](docs/source/sumeragi_pq_archive.md#recovery-prerequisites)
requires a governed transition, two certified successors in the new format
and a signed keyed State snapshot.

A four-validator test uses keyed State, native node drivers,
in-memory transport and separate Strict stores. It requires a restarted seat to vote,
then restores all four seats from older local snapshots and extends the certified
history. Network qualification still requires a governed transition and matched
positive-height snapshot replay on all four validators.

The runtime and trigger permission guards reject malformed recognized payloads before
delegation; decoder refusals preserve local deferral. Recorded upstream-source checks
passed strict workspace Clippy with default and supported features, and strict Clippy
for the standalone daemon. The November findings in native escrow capture, the
Parliament world pass and checkpoint capture did not recur. All 28 related
tests passed on the completed Core test executable. Strict Clippy for the
Core library and tests passed within budget with a warm cache and unchanged
source. On clean `37206a7e8f`, the [combined consumer check](specs/compile_bloat_optimization_goals.md#active-local-build-goals)
and warm Core test build met the 20-minute budget. Cold Core test compilation
exceeded it. All five selected executor and IVM-host tests passed.
Strict all-target validation on one frozen candidate remains open.
The repaired Rust SDK client source
passes its unit suite and strict lint. The [signed RS16 daemon runs](docs/validation/sumeragi_rs16_daemon/README.md)
demonstrate last-row recovery and paid State application on the measured release-profile
daemon. It met the eight-block latency and memory limits, and cold voter recovery
passed at every supported committee size. A frozen release candidate still needs
the SDK and daemon checks together, including signed RS16 loss and withholding.
Exact finalized-carrier retries retain
original execution without requeueing or charging again; changed source requires fresh
evidence.

Core/World acquisition retains original frozen readers for verifier, proof-status
and validation-fee indexes. [Portable keyed recovery](specs/runtime_upgrades.md)
delivers bounded checkpoint files, the original signed genesis, certified prefix
and actual successor. A new writer authenticates the selected State against
that successor and replays it on an isolated Strict copy before publishing
the same verified payload with its own snapshot key. The receiver keeps its
independent genesis and execution policy. Strict startup binds fresh local lane
storage to the authenticated identities and checks the durable suffix again
before serving. [Four local validators](integration_tests/tests/sumeragi/portable_recovery.rs)
restored foreign checkpoints into empty stores, replayed the certified successor,
wrote new local snapshots and resumed signing after a full network restart.
Deployed recovery and extended catch-up remain open.
The default global genesis retains its World-only root.
A new global genesis can sign `runtime_axt_source_receipts_foundation_v1` to select
keyed State, native AMX and per-transaction AXT receipts. Existing keyed roots can
[activate both services in either order](specs/live_runtime_upgrades.md#51-complete-state-selected-by-history)
with separate approvals and unanimous validator support. Receipts begin at activation.
Once receipts are active, a root can separately approve the
[paired AXT contract host](specs/runtime/ivm_host_profiles.md) to submit two signed
spends with one shared proof and receipt. Both spends retain their issuer and replay checks.
The [four-validator child upgrade](integration_tests/tests/child_runtime_admin/pair.rs)
covers paid atomic redemption and permanent replay protection across a full
restart. [Kotodama qualification](specs/kotodama_verification.md#10-production-host-and-four-validator-qualification)
requires the paired profile’s own ABI, pricing, CLI, activation and restart
tests. Each existing root still needs its own approval. Signed multi-platform
settlement evidence remains outstanding.
A World-only audit refuses keyed State before reserving a cold
image. The execution policy binds the chain ID, Parliament
TLE lifecycle and public provider binding, and the exact ordered governance lists.
The keyed manifest cell excludes operator annotations. Fresh Taira issuance still
needs the signed selection and a matching deployment recipe. The previous Taira cutover targets
the replaced chain. Nexus and Minamoto need SORA Parliament to govern the change.
A keyed restart also holds one cold complete-State image in the execution pool.
The combined test graph, complete resource funding and original Validate-to-Apply
custody remain open. Component repairs do not establish one retained execution
through finality and restart.

The Windows SoraFS Node library passes 1,647 tests with three intentional
ignores. Concurrent initialization retries transient metadata inspection
on the same directory handle. The Node CLI passes 22 tests and the pin
workflows pass 17. The SORA CARS release case still needs its distribution
and native package. The [December checks](docs/validation/windows_native.md#december-2026-component-checks)
also cover the complete Linux Node library.
Linux passes the complete orchestrator library and CLI suite and selected
CLI, Core, Torii, daemon and telemetry filesystem consumers. Core's pipeline
fixtures now capture runtime consent from a founded State; its repaired selected
suite has no remaining failures. Each result retains its own source/image scope
in the [Linux consumer record](docs/validation/linux_filesystem_consumers.md).
The current Linux/WSL filesystem, release and process-bridge suites pass 413
controls with four intentional child entries ignored, including borrowed-file
allocation and zeroization controls. The combined all-feature/all-target strict
lint passes on Rust 1.99.1; the 23 documentation controls also pass. Genuine
recursive Cargo/Rustc controls use anonymous kernel-sealed executable originals
and retained filesystem witnesses. These results do not qualify the combined
Windows repairs, installed SDK packages or the release corridor.

The MSVC workspace tests need a fresh run. Core now includes the
`producer_finance` handler for `ExecuteEconomicOperationV1` that was missing
from the [Windows build](docs/validation/windows_native.md) on `19401ba1a7`.
The Lean instruction catalog also covers that operation.
The [unsigned Windows packages](docs/validation/windows_native.md)
use `bac4646150` plus the recorded four-file patch on MSVC Rust 1.99.1.
The earlier native consumer
run on `c8466f0406` with the daemon test fixes passed 5,541 tests in 23
selections across all seven groups. The checks pass for the CAR library, manifest builder,
fetch, orchestrator, CLI and its parity and integration targets. Deployment
authenticates signed genesis on a larger Windows worker stack. Signed
moderation records accommodate ML-DSA-87 within
the existing byte budgets. The full telemetry library passes with exclusive
private Windows developer output and partial-record recovery. The complete
Windows TestNetwork library and selected Linux checks pass. The selected Windows Torii
tests pass, including exact attachment removal and ISO directory replacement.
Windows Core passes the selected recovery, archive and stream-token gateway
tests, including checkpoint publication refusal and pruning with a retained
reader. SoraNet uses durable Windows ticket and replay journals, with
exclusive sidecar locks and retained original files. Gas receivers charge
the I105 conversion budget. Local registry
capture estimates use the 50-byte account ID for every class. All five
symlink checks across Core, the CLI and the daemon pass on NTFS, as do both
SoraFS packaging symlink checks. The rebuilt unsigned Iroha and SoraFS CLI
packages reproduce their archives, manifests and checksums across two NTFS
checkout paths. The 31 Windows stage checksums pass. Source and platform scans
reported no findings. The source scan reported two Swift coverage warnings.
The rebuilt daemon persists long block-body paths on NTFS. Four local
validators retained the same signed transaction across restart and replay.
In a separate run one validator rejoined from genesis after the other three
committed and caught up to the same tip. All four release programs build.
The Taira launcher requires Unix descriptor custody and refuses to run on
Windows. The Windows daemon passes the four-peer beacon profile. On
`79d83ab089`, four validators committed the real SCCP heartbeat, sealed the
anchor at height 4,097 and applied the prior-generation forgery penalty at
height 4,100.
After the filesystem fix, the 12-peer disjoint-committee test passed
paid merges, lane isolation, recovery and a full restart. The loaded
host still showed little margin against the 200 ms build deadline.
Snapshot replacement preserves open readers. The full MSVC workspace run
on `c8466f0406` with the test patch finished with 19 failed targets, including
Core, Torii and the relay. The deployment library passed all 1,298 active
tests, including private-root reopening. Full-service qualification remains open.
The native Windows and Linux source manifests agree on the clean base
commit. Windows now meets the native build memory and disk requirements.
The reviewed release source digest has drifted. Authenticated packaging,
deployment and release qualification remain open under the
[reliability goals](specs/sorafs/first_release_reliability_goals.md) and
[closure ledger](specs/sorafs/v1_closure_ledger.md).

Native stream-token gateway admission combines protected consensus quotas, leases and
callback history with challenged readbacks, daemon software custody and a final serving
publication fence. Broker-supplied gateway authority and the generic local token-reputation
producer are retired. Native admissions own exact reputation append intents; certified current
readbacks and committed terminal dispositions govern callback completion. The token issuer uses
one bounded private receipt journal over shared Unix/Windows filesystem custody.
Broker observation continuations retain the original reply, socket, admission and
file-configured absolute deadline through publication; combined runtime qualification,
physical allocation ownership and durable recovery remain open. Windows
Torii and daemon checks cover native issuance, admission and callback recovery.
Combined candidate validation, service qualification and multi-replica
recovery remain open. Component coverage does not qualify cold registry
fetches, the complete 64 MiB fetch-process RSS bound, signed native releases
or reference-host p95 latency.

Confidential preparation retains an encrypted, request-bound finality checkpoint
across cold restart and bounded proof-read calls. The prepared operation also
retains an authenticated prefix, original Register evidence and an immutable
Settled-or-Aborted outcome in bounded encrypted custody. The prepared SDK and
native one-call wallet can submit a paid sponsor Abort after Register, including
an Expired Abort once the last eligible Finalize height is certified. With the original
availability-complete manifest and an unsigned or verifiably rejected Register, an
Expired Abort requires finality strictly past that height. A verified
successful Abort releases the original reservations, including an externally
submitted Abort observed before Prepare. A bare expiry or rejected carrier
leaves them reserved. Original workflow leases cover publication;
native workers retain permits through cancellation, panic and thread-local cleanup.
Current Rust component checks cover terminal recovery, atomic wallet reconciliation,
original artifact bounds and committed policy consumption. Private validity now
comes from committed State with a pending drain; node config retains only local
sidecar custody limits. The Model and Core policy controls pass. Cached handoff
now preserves an exhausted read allowance and can recover retained authority;
new proof reads still refuse before HTTP or wallet work. Torii private-settlement
controls and the cold-process harness controls pass. The Node adapter uses the
same bounded native session owner, with opaque outcomes, exact numeric admission
and export cleanup. Its source checks pass; installed-addon execution is pending.
Genuine network Prepare/Run/Recover, the other supported language adapters and
whole-network qualification remain open.

Shared-payment custody now retains a bounded authenticated prefix and original
carrier/business outcome evidence across restart. Its cold-resume regression passes
under the original proof-read allowance. AMX bounded pending custody, fair source
admission and separate handoff capacity are implemented. Certified carrier expiry,
zero-admission recovery and funded Global AMX generations now need compiled,
restart and network verification on the same candidate. Cold handoff recovery and
cancellation during native checkpoint work now pass on the default stack under
the original worker and workflow leases. Full 16 MiB paid blocks settle. SNS
lease-proof reconstruction now retires each checked history graph before reusing
its bounded decode stage; [focused component evidence](docs/validation/sns_current_cut_takeover_20261104/README.md)
preserves logical charges and the 384 MB request allowance on its recorded
candidate. The [later lock change](docs/validation/sns_current_cut_lock_drift_20261104/README.md)
requires fresh evidence for the changed dependency candidate. The
[separate native HTTP receipt-owner regression](docs/validation/torii_receipt_owner_retained_20261104.md)
also passes on the retained artifact, including final-slice custody and complete
pool release. Current-candidate build custody and fresh network qualification
remain open.

The private-settlement five-second proof-through-settlement target is not yet qualified.
The preparation driver verifies each leg proof once per process. The proof-managed note
prover evaluates the quotient on the smallest LDE subgroup that determines it, mixes the
DEEP trace terms by coefficient before one coset FFT per point, transforms each trace
column on one worker with shared power tables (64 columns per dispatch), hashes adjacent
commitment rows through the paired two-lane SHA3 sponge, gathers constraint rows in blocks
and reduces extension dot products once. It builds the copy-chip columns straight from
the eight base cells and evaluates fixed policy only on the quotient subgroup.

The Orchard verifier and manifest bind the current signing algorithms through
the reserve account schema. APZ1 retains its 2,527,280-byte frame. APZ1, APX1,
IPS1 and PQS1 mask adjacent quotient blocks. The shared driver rejects the
retired unmasked layout. Independent hiding review and network qualification
of the rotated IPS1 and PQS1 profiles remain open. PQA1 adds no quotient and
exposes the spend authorization key. The standalone classed-race trace is public.
A future confidential IVM execution profile still needs quotient masking and a
transcript hiding argument. See [ZK-AUDIT-37 and its scope](specs/zk_cryptographic_audit.md#zk-audit-37-proof-managed-note-profiles-disclosed-adjacent-quotient-blocks).

Serial, scalar, verifier-oracle and full-domain equivalence tests cover the
underlying optimizations. The following timings were measured on the earlier
settlement profile. On an optimized test build at host load about 20 (16 cores), one genuine leg proof is constructed in 1.3 s and
self-verified in 0.09 s with 7.7 CPU-seconds, against 6.4 s and 11.1 CPU-seconds when
columns were transformed eight at a time; three legs proved concurrently on that host
finish in 3.1–3.3 s. The base LDE, FRI layers, composition and base commitment (0.12–0.26 s
each) remain the largest phases, and page faults on the 1.5 GB working set cost about one
CPU-second per leg. The SDK sends the four requests to one committee concurrently for
availability, promotion, Prepare and Commit votes, certificate handoffs and recovery
reads, and auditor reads and approvals, joining every request before it uses a response.
Legs no longer run one after another in the client path: the prepared operation dispatches
at most four legs of a phase together and reads the joined results in leg order, with every
availability certificate durable before any promotion, every promotion joined before any
Prepare vote and Register finality before every Commit vote. The one-call preparation
driver keeps one worker and round lease, admits each window of at most four legs in leg
order, constructs the reserved legs' proofs together and publishes them in leg order; beyond
its own worker an operation borrows at most three prover threads from a process-wide
allowance. The release benchmark uses the same bound and eight Rayon threads.
Correctness, restart, fault and leakage networks sign a 4 s cadence. Separate
[exploratory tests](specs/private_settlement.md#leakage-and-performance) exercise a 1 s cadence.
The target requires a registered session on a quiet pinned host with the same
`--release` binaries that passed the correctness gate, a signed 1 s cadence
and timing through SDK receipt verification. Both matched profiles require
restricted-home registrations that the global root currently refuses. The
transparent control also requires multi-route admission. The larger matched
topologies exceed the signed bootstrap input budget.
The real-process happy-day and serial-restart results predate anchored spends.
Fresh happy-day, restart, fault, leakage, performance and release campaigns
remain open on the combined candidate.

Retained-leg SDK source covers reads from a share signer that missed promotion.
Native artifact qualification and OpenAPI provenance regeneration on the landed
route definitions remain open.

The installed pool policy authenticates the capsule padding class through the
audit-policy digest. The dormant [public padding addition](specs/private_settlement.md#public-capsule-padding-class)
adds explicit revision rows and write-time mask checks. Rust qualification,
governed activation and continuity for existing pools and retained material
remain open ([N17](roadmap.md#ledger-consensus-and-configuration)).
Each leg names a retained anchor within 1024 epochs of the head at registration.
Account legs prove membership under its authenticated temporary extension.
Up to 4096 legs with disjoint resources can hold registrations
in a pool if their outputs fit. Finalization appends outputs in block order.
Restore checks the root chain and its provenance. Authenticated State or
certified replay establishes historical root bytes and same-block order.
The [four-validator case](integration_tests/tests/nexus/atomic_private_settlement_pool_head.rs)
has repeatedly registered four disjoint spends on both shared pools in one
certified block. All 12 processes matched the reconstructed pool frontiers
at registration and after each finalization using the original proofs.
All four voters refused the conflicting spend while the input was locked
and again after it was spent. Under load, [adaptive proposal sizing](crates/iroha_core/src/sumeragi/executor/proposal_sizing.rs)
can split an admitted batch across blocks.
The [one-second diagnostics](integration_tests/README.md) measure the rate
for a four-bundle batch on each pool and the SDK receipt times for N=3
wallet recovery. The observed wallet times exceeded five seconds on a
shared host. Sustained throughput and the registered latency campaign
remain open ([N11](roadmap.md#ledger-consensus-and-configuration)).
The file wallet replays certified pool receipts and updates membership paths.
It retains encrypted change keys after input consumption until an authenticated
scan confirms the actual append order. The [N=3 local process harness](integration_tests/README.md)
has repeatedly finalized disjoint spends on the same three pools after
recipient restart and backup restore (N16). Both registrations were live
together on all 16 validators. The received-note spend registered first and
finalized second using its original proof after the pool advanced. An older
backup caught up before signing, and a stale copy could not spend a consumed
note. Signed context reads recovered from typed capacity refusals within
the original retry budget. The cause of earlier availability failures
under load remains unresolved.
See the [protocol](specs/private_settlement.md).

The flattened derived indexes store one row per key/member, with separate
count rows where needed. The complete default Core and Torii library suites
pass on the unchanged 2026-10-25 candidate, including the fixture and
signed-history repairs. Repeated carrier/refund checks pass. Broader workspace,
SDK, network and release gates remain open.

On a frozen copy of the 2026-11-13 working tree, the previously failing tests
pass: all `fastpq_prover` library tests (1,562) and its four-quadrant tree
capacity target, every `address_parsing` test of `torii_core_routes` (45, the five
explorer tests included), all 54 `agent_alias` tests of `torii_protocols`, and
the `irohad` seat-attempt (aggregate and durable), Musubi finality and
snapshot-policy tests (90, no stack overflow). The trusted release-surface digest was stale across the upstream
merges and still needs candidate-bound validation. The generated-artifact guard
passes: retained capture text has narrow manifest exemptions and all eight
FAEST tables have a registered owner. The [refreshed State comparison](docs/validation/state_candidates_takeover_20261104/README.md)
passes the unchanged checker and exact raw-record reproduction: seven retained
runs supply 151 records, 95 native rows and 210 circuit rows for the matching
canonical table schema. The original timeout remains excluded. This is
frozen-source candidate evidence; no construction is selected, and current-source,
lifecycle-witness and release qualification remain open.

## Deployment state

Following the 2026-12-22 Taira upgrade, the public endpoint serves network
`hash:2536F59628AD89451C8B54A43AD37D59C7A002381D38041A682624624FFAEE5B#21F5`
and reports build `7e3dae85f0`. The first 154 public headers link to this
genesis. Its four advertised genesis validator keys differ from all four
original keys. The basic doctor accepted the faucet policy. Runtime and
selection reads still require authentication.

Original Taira used chain `fc56984b-2be7-431d-840e-21514d1883f0`, network
`hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774`,
which is retained on the same host. The archived public proofs verify through
22,481 with 24,649 inputs. The published World at that tip covers 22,480. The final stop, [retained validator
archives](docs/source/taira_release.md#deploy-taira) and [independent replay
of four restored stores](docs/source/taira_release.md#offline-handoff-for-the-original-network)
remain unverified. Reconcile any certified suffix before selecting a boundary.

Changes on the original network require governed successors for affected definitions.
The [offline donor reader](docs/source/sumeragi_pq_archive.md#inspect-a-complete-donor-offline)
checks the original snapshot against a reconciled generation and reports
field-level restore failures. A review cannot supply the execution journal,
current-format successor blocks or validator migration certificate.

The workspace uses a single 50-byte commitment
for all account classes, separate controller witnesses and native bridge ABI 34.
Local four-validator networks finalized transfers and returned independently
decoded level-M QR codes for Ed25519, ML-DSA-65, ML-DSA-87 and ML-DSA multisig
accounts under both named prefixes and the numeric prefix 65535. Local Taira
genesis generation, signing and all four configuration checks passed. The candidate cannot restart the original
Taira history without the governed transition.

Minamoto uses a separate governed checkpoint. The isolated
[XOR import](crates/iroha_adoption_import/src/xor_checkpoint.rs)
reconciles holdings, signing access and SORA 2 claims against a pinned export.
The [standalone issuer](crates/iroha_claim_issuer/src/lib.rs) reads the frozen
inventory and journals reservations and signed retries. The operator must
still supply authenticated histories, a shared reservation store, signing
and custody evidence and a governed checkpoint rehearsal. Runtime enforcement
of the Minamoto approval remains open.
The local vectors establish no live balances or claim status.

Its World held 122,025 entries at height 12563. Complete-World reads and proofs carry every
entry, so `MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1` is now 262,144. Nodes and readers built before
this change refuse those reads above 131,072 entries, and entries never shrink on this Global root. Each Global block
that charges a sponsored fee adds one permanent `fee_sponsor_budget_counters` row.

The [certified Time and Ironwood activation](specs/runtime/taira_time_ironwood_v1.md) is
implemented and has not run on Taira. A keyless replay of a copied store activated in a
discarded overlay, and a four-peer campaign on a daemon patched only in its deployment check
passed end to end. Its validator roll and final signing, and consumer decoder releases, remain
open.

The candidate retains release R’s [certified keyed State cutover](specs/runtime/taira_keyed_state_v1.md)
and copied-store rehearsal. The local Time and Ironwood predecessor, kernel
adoption and keyed profile match the [synthetic selection pins](specs/account_id_commitment.md).
These fixtures confer no deployment authority. The
[four-seat scoped-read schedule](specs/runtime/taira_read_scope_v1.md) requires
its own certified predecessor and selects `CanReadStateScope` after the keyed
cutover. Each validator must attest before the
effective height. The genesis read operator can then grant the five documented scopes
directly to BOI readers. BOI owns Linux artifact admission and the live window.
The four seat signatures and the signed reader-grant transaction are outstanding.

Current-source release qualification remains open. Private DPN, paid `dpn`/`admin@dpn`,
clean-client completion and newer wallet ordinary-Load finality commissioning remain open.
Retained incident records describe the
[previous readiness failure](docs/incidents/2026-09-30-taira-readiness.md).


Retained-history qualification, validator catch-up, additive catalog
activation and API22/FE17 application commissioning remain open. Basic acceptance
does not close crash/concurrency or advanced guest work. Infrastructure changes
require the explicitly approved OVH target.

## Build and release qualification

Fresh combined Core, node, workspace and SDK qualification remains open.
The Rust SDK and [native bridge](crates/connect_norito_bridge/README.md#native-payments)
share [payment sessions, journals and recovery](crates/iroha_payment/README.md).
The C and JNI adapters use the [mobile handle API](crates/iroha_mobile_payment/src/lib.rs)
and a dedicated payment transport. The bridge excludes the Rust client SDK
from its dependency graph. The [Android package owner](docs/norito_bridge_release.md)
fixes ZIP ordering, timestamps and modes. Both native platforms need fresh
source seals, authenticated packages and on-device payment qualification.

The [Stock checkpoint addition](specs/runtime_upgrades.md#release-additions)
keeps replay bytes in a distinct instruction and session table. Its governed
cutover and retained-store recovery still need qualification on this candidate.
The [foundation catalog](specs/runtime_baseline_catalog.json) binds all
[410 strict transport IDs](specs/runtime_baseline_instruction_layouts.tsv),
including `soracloud::SetSoracloudRuntimeState`. For fresh genesis, 20 payloads
use the [reviewed target layouts](specs/runtime_successor_instruction_layouts.tsv).
The fee sponsor staging instruction separately pins the private payment and
beneficiary limit selectors.
The [fresh genesis storage inventory](specs/runtime_pq_genesis_storage_layouts.md)
accounts for 16 SCCP keys and 21 values that differ from the 460-position
capture, including private settlement certificates with suite-tagged quorum
signatures. These changes apply only to empty State. Neither the inventory
nor the [account ID cutover](specs/account_id_commitment.md) authorizes a
migration. Roots with installed definitions require [governed additions](specs/runtime_upgrades.md#release-additions).

Core’s release, snapshot and trigger checks pin the compiled wire identity
`af4e7138…` including the keyed AXT spend anchor roots, source evidence
bytes and first-release IVM ABI V1 hash `53704f53…`.
[Coordinated decoder rollout](specs/ironwood_runtime_transition.md#mandatory-decoder-rollout-gate)
still requires qualification of the changed signature schemas, availability
frame bound and certified result bounds. The recorded rollout pin is `89515a0c…`.

The [KAGEMUSHA wallet wire contract](specs/kagemusha_wallet_wire_v1.md)
and Torii now cap ledger finality at 2,113,536 bytes. The certificate and
the output row each have an independent 1 MiB limit. [Sumeragi consumer
qualification](specs/sumeragi_pq_finality.md) remains open for the combined
native and SDK release.

On 20-core Apple silicon, the [seven-job local build](docs/profile_build.md#daemon-and-nexus-build-comparisons)
reuses the daemon's data model and ordinary World tables for Nexus.
On clean `496722d893`, the cold daemon and follow-on Nexus build each
finished within 20 minutes under load and stayed below 13 GiB per compiler.
Consistent daemon timing remains open. One of four cold daemon builds on
the matched candidate exceeded 20 minutes. All four Nexus builds met both
limits. Both independent one-job `release` builds on that candidate stayed
below 13 GiB and exceeded 20 minutes.
Other feature combinations and the complete release remain unqualified.
Complete Core unit tests and fresh native network consumers still require
the same repaired candidate.
The earlier eighteen-target Core/Kagami build and all 262 selected native
executions passed with their recorded source and artifacts; they do not qualify
the changed combined candidate. They account for all original
247 obligations through genuine producer/consumer replacements and paired
identical captures, plus the corrected chronology and FASTPQ context controls.
The genuine producer reproduces all four canonical fixtures with actual genesis
and sequential/parallel parity. Both Mac and Linux scalar-CALL, callable, frame
and history selections pass all 61 ordinary controls on their recorded artifacts;
two heavy frame controls remain unexecuted. The locked, offline workspace all-target check passes on the combined X509,
fixture and arithmetic candidate. All 5,005 affected native tests pass: 35 artifact
admission, 4,633 data-model, two allocation-observer and 335 Primitives controls.
The original harness failure from 17 standard `should panic` annotations remains
retained; independent reconciliation verifies the exact actual native events.
The merged workspace passed strict all-target Clippy, formatting and a warm
locked build after the native bridge and test harness repairs. Native validation of the
visibility, projection and receipt-method repairs remains required. These component
results do not qualify the integrated release. Exact evidence and remaining criteria are in the
[ZK goals](specs/zk_first_release_goals.md).

The X509 padding, private-u32 path-length, mandatory copy-census and canonical
EKU repairs are applied. Retained Mac and Linux artifacts using the prior
48-byte catalog pass all 218 selected
controls, including all 29 profile fields, signed capacity cases and copy-omission
regressions, with unchanged measured source and artifacts. Authentic proof hashes
match across platforms. The standalone DER proof is 1,527,952 bytes and takes
268.12 seconds on Mac and 268.73 seconds on Linux; both verifier and mutation
suites pass. Its test-only format exposes terminal products and does not
establish complete-credential hiding. The complete maximum result below has no retained measurement inside the proving-time gate;
integrated and cryptographic qualification remain open.

The rebuilt Core artifact passes all five prior stack failures on the default
stack, all 72 selected certified-chain controls and all 246 still-existing controls
from the original 247-test request. Its retired control now has three passing
genuine producer/consumer replacements, including paired captures and bridge
verification. The original selection has no uncovered obligation. The complete rebuilt 66-control
group04 run now passes after seeding the initial fee-owning domain and regenerating
the canonical pin fixture with its genuine producer. The changed allocation-credit
control also passes. The repaired CoreZK libtest compiles and all eight bootstrap,
canonical-stream and shared-capacity controls pass. Its initial compiler-input
audit refusal is retained; a supplemental audit validates the actual IVM sample
inputs against every original compiler observation. The lifetime compile-fail test, Primitives 333, Norito derive
59 unit and 17 strict-JSON controls, and 32 compiler cases pass.
Complete Mint/Guard/receiver, genuine proof/export and full-State authority remain
open. The current inventory has 106 codec owners and 1,559 nominal identities,
preserving every prior owner; publication and reduced-feature qualification
remain required.

The fresh Linux and Mac optimized privacy artifacts pass all 133 private-dispatch
controls, including all eight direct-jump and eleven CALL descriptor/frame-work
controls, with zero failures or skips. Earlier RFC, FFT, nonce and auxiliary
oracle passes remain scoped to their recorded artifacts. The applied DER/RFC
canonical-zero inversion repairs and expanded public phase counters require fresh
native tests and compiled-caller review. Complete current ordinary privacy
coverage, IVM execution, initialization and finalized-State binding remain open.
[Taira](specs/ram_lfe_execution_proof.md#registered-programs-on-taira) admits signed affine and programmed BFV policies, owner execution, ciphertext receipts and snapshot restoration. SoraCloud exact-lift jobs use a publicly known test key and independently checked openings. Both paths require synthetic data. The separate [Taira RAM-LFE route](specs/ram_lfe_execution_proof.md#taira-affine-evaluation) accepts signed public challenges for RNS-BGV ciphertext multiplication and affine evaluation. It verifies the memory commitment and opening locally and issues no receipt. The experimental [affine claim](specs/ram_lfe_execution_proof.md#private-affine-projections) checks the private length-prefixed input and its BGV encryption under the registered public key. The same request binds the 64 input broadcasts, hidden map, output ciphertext, [single-key decryption and identifier](specs/ram_lfe_execution_proof.md#experimental-affine-identifier-derivation). [Registration](specs/ram_lfe_execution_proof.md#affine-key-registration) links the encryption and Galois keys to the same secret as decryption. It costs 6,864,556,032 proof bytes per policy. Each claim adds 2,460,950,636 proof bytes. The [local sanitizer](specs/ram_lfe_execution_proof.md#local-affine-sanitization) runs separately and lacks a public proof. All six relations exceed the VOLE backend's reviewed hash ranges. Independent review of the composition remains open. Core refuses proof-mode admission. Bounded and Refresh classes use one class-bound nonlinear kernel. Closed scalar ownership, exact source/plan/stage/key admission and one shared bootstrap preparation remain mandatory. Refresh updates one target bank while preserving the other state/base owners. Complete bounded, all three N128 Refresh tapes and the N256 cross-bank component workload pass independent output and phase checks. A separate unselected N65536 bootstrap/repeat diagnostic also passes. No production profile or complete encrypted application is qualified. Construction-specific circular/KDM security, honest sampling, verified sanitization, authenticated execution, full-size application resources, authenticated distributed opening and operation-v1 delivery remain unfinished.

FastPQ transcript context binding now uses the existing sealed semantic view. Shared arbitrary-chain RNS scale-down and centered-extension components pass their current arithmetic, binding and cleanup checks. Complete key-switch/bootstrap proof composition, generic engine ownership and checked security accounting remain unfinished. Core output measurement preserves original local refusals and passes focused validation. Complete source-bound charging and finalized action results remain unfinished.

Core source storage carries one resource session through file/buffer lifetimes with native lifecycle coverage; cryptographic source correspondence remains unavailable. Native40 has a full-degree test-only arithmetic adapter; a complete prover within fixed limits remains unfinished.

The current X509 profile `bcec5f69` binds DER sibling order by child spans,
requires CRL entry-node multiplicity to equal the time census, forbids a
present empty list and names the 36 MAIN openings in the CA descriptor.
The [coverage ledger](specs/zk_x509_relation_coverage.md) records the
equations and outstanding controls. Proof geometry and limits are unchanged.
The full-batch CPU joined transform admits AVX2 for registered eight-column
shapes with a deterministic scalar fallback.

The [macOS maximum proofs](docs/validation/maximum_x509_macos.md) for X509
profile `bcec5f69` on image `5d439742` each replayed independently at
9,436,144 bytes. On a loaded M1 Ultra, proving took 1,747.57 seconds with
four workers and 1,477.78 with sixteen against a 300-second deadline. Both
met the RSS and unattributed-time limits. The largest undivided operations
accounted for 64,448 and 57,687 ppm against a 10,000 ppm limit. The earlier
[Linux measurement](docs/validation/maximum_x509_intel.md) covers a different
profile. Current Linux address-space and platform qualification remain open.

Holder release remains refused when its deadline expires; a retained proof does not authorize submission. The joint round-by-round/Fiat-Shamir reduction, correlated-opening hiding and whole-prover side-channel review remain incomplete, and consensus verification retains `JointSecurityReductionIncomplete`. A constraint-coverage read ([ledger](specs/zk_x509_relation_coverage.md)) found two soundness defects, closed in source by the Projection input join and the serial comparison census. A second read covered the DER, SHA-256, P-256, calendar and lookup sections and found that non-minimal SHA-256 padding was accepted, which let one certificate publish up to 29 different nullifiers; that gap is closed by a minimal-padding residue (committed), `FixedByte` addresses are now anchored, which also masks the BIT STRING unused-bit gap, and each certificate's and the CRL's `r` and `s` are parsed from the document's strict-DER `signatureValue` and joined to their P-256 sink. A third read found the fixed-schedule evaluators equal to the prover's tables and their binding incomplete; that gap is closed in source. The current sibling-order and CRL count checks still require full forged-proof controls. Shipping holder/SDK integration, physical platform and device checks, integrated resource qualification and four-validator delivery remain open. q=136 and the 9 MiB proof, 300-second proving and 12 GiB RSS limits are unchanged. Earlier profile timings do not qualify the current candidate.

Owned certified-State acquisition passes all ten original provider controls and
one transaction-boundary regression before the I.3/P.5 integration. The signed
fixture correction preserves the original genesis chain and production action
limits. That component pass does not validate the newly integrated Core path.
Wallet-owned signing preparation has retained C/JNI, Kotlin/Java and Swift
passes at their recorded earlier source boundaries. Full SDK proving, mutually
authenticated paired-host enrollment and encrypted job handoff remain unfinished.

I.3 and P.5 remain in progress. The proof-free typed X509 request retains original
signed attachment custody, queued PendingAction compiler/ABI handling, native
effect ownership and SDK consumers. Protocol activation, lifecycle availability
and global documentary qualification prerequisites are removed from this path.
Optional committed protocol limits support future updates within hard ceilings;
actual native construction, permissions, issuer/key/CRL state and replay checks
remain mandatory. Authenticated attained-root counts distinguish retained history
from its configured cap across expansion, pruning and restoration.

Current native integration has passing macOS storage component coverage: shared
filesystem custody, Core sidecars, SDK workflow storage and Musubi journal/clock
consumers. Selected Linux Core sidecar controls pass. The Rust SDK workflow
suite and native private-key checks pass on Windows MSVC and Linux. The
[Windows wallet journal](docs/validation/windows_native.md) passes the discovery
hint corruption, hard link and symlink tests. Full Windows storage qualification
remains open. Settlement relation/security, managed recovery, the five-second target and
proof-bearing network/physical qualification remain open.
Focused Torii checks pass with and without default features, and the corrected
signed-genesis fixture pre-executes with its original staking terms. Both results belong to their 2026-10-26 candidates; their receipts under `dist/zk-delivery-handoff/` are not retained in this checkout. Current State inventory regeneration and its 57 focused controls pass; remaining
inventory defects stay open. Schema, profile-matrix and codec fixture regeneration, published OpenAPI artifacts and
matching SDK packages remain open. The public X509 route correctly refuses its
incomplete joint-security construction. Complete operation-v1 commit, persistence,
restart/replay and four-validator delivery remain local work. Selected State
publication, proved RAM-LFE encrypted normalization/refresh and ordinary/AXT full
effects are also unfinished. No complete product is delivered.

Canonical ordered SHA residue emission feeds MAIN directly. The copied candidate
passes production/default-test compilation, 103 ordinary tests and the
independent oracle covering all 49 providers. The final test-only collecting
adapter annotations pass a separate production check. These checks do not
qualify a new maximum proof, proving-time result or release.

Maximum FASTPQ ordinary and AXT production and fresh verifier replays pass on
their recorded candidate. Current hardware controls pass 57 tests, including all
nine mandatory Metal controls on the M1 Ultra. The four-validator finalized
transcript scenario passes after the exact authenticated query repair, preserving
contiguous genesis-rooted finality, source substitutions and restart checks.
This establishes transcript custody; complete q77/D7 source/spend admission,
concrete cryptographic qualification and other hardware remain open.
The complete-effect ordinary artifact, original-pool funding and move-only
finalized-source lane are now integrated for compiler/native validation. The
ordinary profile and canonical artifact layout changed; preceding transfer-only
maximum results do not qualify this candidate. Durable completion publication,
recovery and automatic dispatch remain unfinished.

Recorded script, Kotlin/Android, Swift, JavaScript and native fixture controls
provide component coverage. Fresh canonical generation, complete SDK consumers,
workspace tests and four-validator recovery still require one
integrated candidate. Physical-device, cryptographic/side-channel and signed
release qualification remain open. The [ZK goals](specs/zk_first_release_goals.md)
retain the current acceptance boundaries.

The old KAGEMUSHA component controls (journal recovery, issuer keys, enrollment
floors, expired preparations, Guard generations and claim carriers) were deleted
with their code. Primary-owner Privacy library strict lint passes
with defaults, `privacy-release-evidence` and
`privacy-release-evidence,test-utils` in an unchanged source/Git interval.
The recorded debug-profile Privacy libtest build and all 22 selected controls
pass. Its registry contains 2,479 tests, including 61 ignored cases; independent
framing of all 29 native profile fields matches the recorded source pin. Genuine
IO, Projection and CA component proof checks pass once each sequentially at the
closed merged revision, with all 475 retained inputs unchanged through the runtime
endpoints. The CA check binds a synthetic paired MAIN record. The optimized
constructor, full ordinary suite and merged-source qualification
remain open. Maximum-proof external time/RSS evidence and enforced address-space
limits remain separate cryptographic release gates. The non-test real-proof frontend
remains under qualification. Later Privacy source additions have a separate
development libtest build and registry discovery (2,541 tests, 65 ignored,
433 dep-info inputs). The latest focused Privacy validation lists 2,628 tests,
including 2,560 ordinary cases and 68 ignores. All original 65 ignores remain;
three additional ignores are reviewed cost diagnostics. On a frozen copy of the
2026-11-13 working tree the full ordinary library suite passes: 3,321 tests, no
failures, 159 ignored. Merged-source qualification on a committed candidate
remains open. The derive library, strict JSON
and UI regressions pass, preserving diagnostics.
SDK custody and genuine proving qualification follow the canonical G1, Advance
and PIPA owners; their bridge, SDK and ledger integration remains open. FASTPQ
verification is compiled into every build. The recorded signed optimization validation baseline is
`4486aa78661b8f289d21238e034fc2ece10600d8`. Recorded static source-graph
discovery lists 124 workspace members; current resolved Cargo metadata remains
unqualified. Source-cost and feature-hygiene checks passed on that recorded cut
with every cost limit exact.
Recorded dependency boundaries, legacy-codec and checker controls retain their
input cuts. Native private-settlement preparation now depends on the SDK and
CorePrivacy from its own crate; the reverse SDK execution edge is removed. All
22 current ownership selections, including native preparation, pass. The exact
dependency budget accounts for the shared Zstandard decoder and the SoraFS
library's manifest and chunk dependencies. Versioned CLI publication and SHA-3
helpers are selected by `cli-orchestrator`. The SCCP wallet uses the journal
directly and excludes CorePrivacy. The CLI, data model, model base, SDK and
daemon shipping graphs exceed their dependency budgets. The all-target graph
has 141 workspace members against 140 and exceeds the required and declared
edge limits by 16 and 22 respectively. Manifest, dependency approval and
release source review remain open.
Shipping Oracle denials and the aggregate-model test
exception remain intact. Core retains consensus ownership
after the unused direct daemon Sumeragi edge was removed.

ABI argument-record and static numeric encoding belong to `ivm_abi`; consumers
import the owner directly. Default-root record acquisition uses
`entrypoint_argument_record`; `trigger_event_json` retains the separate actual
firing JSON. IVM retains decoding, gas and memory custody.
Compiler/toolchain, all 14 ABI/IVM phases, direct SDK consumers and workspace
qualification remain open. Core ZK requires current strict default/no-default
libraries, test-feature library/group coverage and canonical proof-owner and
consumer checks. Its retired real-proof-harness feature is not a target.
FASTPQ's library and integration tests pass on the 2026-11-13 working-tree copy;
its raw-field regression remains pending. The full ordinary Privacy suite passes on
the same copy.

The generic Norito array correction is applied and formatted, preserving explicit
raw-field layouts and charging actual owned allocations once. Complete
Primitives/P2P/Manifest and Norito/derive/Crypto suites passed on the recorded
cut with stable source.
The latter Cargo run succeeds; its original outer failure from a changed Git
baseline is preserved. Independent comparison now joins both native Source/Git
captures and the reviewed application to the genuine formatter baseline at that
recorded cut. Subsequent commits and selected-input changes require fresh
qualification. Broader native tool, artifact and consumer qualification remains
open. Earlier
Model and Python passes retain their
original inputs; full current requalification remains pending. Drifted script
runs remain diagnostic and interrupted unknown exits remain unresolved.
Journal's recorded selected checks require requalification after selected input
changes. Wallet rejects unknown native material before decoding, signing or
HTTP; its expanded registry preserves prior cases and custody/frame controls,
with Wallet and SDK native qualification pending. Compiler fixture/source-reader
and CI controls retain their recorded scopes; compiled bytecode and actual CI
execution remain unqualified. Executable metadata freshness passes on its
recorded cut. Current workspace, merged-candidate, release and O7 timing
qualification remain open. The
[optimization goals](specs/compile_bloat_optimization_goals.md) retain all seven
broader completion criteria and the six local build goals. The local profiler
has a valid five-sample zero-rebuild baseline and verified dev/test dependency
reuse. Concurrent Core/FHE edits invalidated the candidate comparison; current
consumer requalification and matched speedup measurements remain open. Separate
pinned-runner resource requirements are unchanged.


Dependency ownership and pinned compiler-memory measurements remain gates; see
the [architecture plan](specs/first_release_architecture_redesign.md) and
[compile-bloat goals](specs/compile_bloat_optimization_goals.md).

Memory qualification retains a 25% model-baseline reduction, measured limits for
introduced units and a 13-GiB per-unit release ceiling. Core/Torii test and daemon
baselines need complete successful builds; native release baselines exceeded the
ceiling in Core/model. Comparable candidate measurements need one pinned runner
and toolchain. The [profiler guide](docs/profile_build.md) defines the method.

Release requires one immutable candidate with complete workspace build/tests,
applicable strict Clippy, formatting, canonical codec/ABI fixtures, generated API
and artifact provenance, native/SDK matrices and authenticated release workflows.
CI routing has local source coverage; actual CI/corridor execution and final
aggregation need qualification. Missing artifacts, blocks and timeouts are not
passes.

## Remaining production risks

- **Consensus/staking:** complete [Sumeragi S1–S9](specs/sumeragi_goals.md), signed
  RS16 availability at whole-node/network scope, DS-local State/AMX and E+2/beacon
  custody. The [staking runner](scripts/validator_staking_network.py) now requires
  ten disposable scenarios on one candidate. The seven earlier scenarios
  passed on the pinned working tree based on `36aad3b5af` with source manifest
  `17dab7b660db`. Admission rejects an underfunded gas payer. Once funded,
  the operator bonds and pays both charges. All four peers recover the bond,
  gas credit and XOR burn after restart. Replaying two stopped peers reproduces
  the live block hashes and proves the absence of retail receipts.
  The paid 4→7→4 rotation rejects the pre-slash lot commitment
  at maturity, pays the remainder and checks both consumed withdrawals after
  restart. All eight processes confirm the nomination is gone. Retention and
  readiness renewal also pass. Historical lots and suspended readiness require governed
  adoption. That evidence excludes both public onboarding elections
  from four to seven voters and the four-peer Parliament votes on payouts and pricing. The
  [resumable ledger](specs/staking_validator_completion.md#resumable-ledger-qualification)
  still needs an enacted price, actual retail charges, a closed earning month
  and funded claims after restart.
- **Privacy/crypto:** no retained joint X509 maximum run for the current
  profile qualifies the 300-second deadline and all resource limits.
  Current Linux address-space enforcement, complete platform/delivery checks,
  relation, adaptive transcript/hiding and side-channel qualification remain open. Maximum q77 ordinary/AXT proofs, local
  M1 Ultra controls and four-validator transcript custody pass on their recorded
  candidates; complete source/spend admission and other hardware remain open.
  RAM-LFE secure encryption/full execution, IVM native
  execution/finalized-State binding and signed release evidence remain open under
  the [ZK goals](specs/zk_first_release_goals.md).

- **SORA Parliament economics:** the [P12 candidate](specs/sora_parliament_economics.md#candidate-implementation)
  includes governed loan mandates, civic and funded-order state, capped issuance
  accounting, servicing and replay. Each order retains its original mandate
  through succession. Blocked payouts stay in custody for the original payee
  to claim. Signed reads report that account’s claimable balance at the same
  height as the facility. The economic module is outside the baseline selection.
  Binding ballot qualification, positive selected-root validation,
  independent economic calibration and field authorization remain open. No
  spending, issuance, Phoenix payout or change to the electorate is enabled.
- **Parliament:** binding juries move to [anonymous on-chain ballots](specs/parliament_private_ballot_design.md):
  votes and tally are public. The candidate membership and nullifier proof
  aims to hide the voter-to-ballot link without a ballot custodian. No proof
  profile is selected or qualified. The [anonymous TLA+ model](formal/sora_parliament/README.md)
  covers bounded jury, retry, public finding, block-start and pause cases.
  It assumes proof validity. Signerless, proof-authorized ballot execution (design
  section 12.3, slice 4) is implemented in Core: a ballot routes only to lane zero
  of a global root whose selection installs the family; the queue admits it
  through its own partition (ordered checks, then the proof, then an atomic
  `(scope, nullifier)` claim) with isolated count, byte and verification-rate
  bounds. The queue coalesces in-flight proofs, prioritizes stronger stamps
  on retry and caches exact verification results without caching admission.
  Block validation and the proposer share the committed per-block budget,
  and the Network output owner decides each input against the board recomputed
  from World, recording only `OutsideCastingWindow` and `DuplicateNullifier`. The
  unconditional unavailable boundary is deleted. Slice 5 adds the account- and
  session-free `POST /v1/gov/anonymous-ballots` with its own `iroha_config`
  ingress bounds, public board and attempt reads, and Rust SDK and CLI paths.
  Active anonymous candidate and seat obligations also block citizenship
  release and controller rekey. The stored proposal, account-authenticated drafts, Rust credential and voting
  wallets, cross-SDK transports and independent certified-interval reader are
  implemented. Four disposable validators activated the candidate under a
  separate signed-genesis grant, unanimous consent and ordinary support.
  The exercise verified registration rollback, fresh stamped submissions,
  duplicate prevention, public NoQuorum closure and certified replay across
  two restarts. The reducer reserves aggregate attempt space for retained
  generations and mandatory Confirmation and preserves the stricter redraw
  ceiling across retries. Kotlin, Swift, Node.js and Python now expose the
  native wallet for local registration, choice locking, proving and exact
  relay. Release parity and physical-device qualification remain open.
  The node ballot board (`iroha_parliament_ballot::board`: registration ledger, seal,
  casting clock, block execution, closure and the admission and block-execution
  state adapters) is implemented in the typed protocol crate; Core drives its
  registration ledger and seal through the anonymous family's reducer. Under
  the live-upgrade foundation the ballot ships
  as its own definition family of release additions, and the frozen baseline
  keeps timed-OVN until governance retires it
  ([design section 12.3](specs/parliament_private_ballot_design.md#123-shipping-under-the-live-upgrade-foundation)).
  The family's first two slices are in Core: its fact-and-intent payloads,
  certificate and reducer (`iroha_core::governance::parliament_anonymous`),
  whose election and deliberation machines run on the governance clock of
  [design section 8.1](specs/parliament_private_ballot_design.md#81-anonymous-family-lifecycle-scheduling)
  and report their positioned items; and the `iroha.governance.parliament.anonymous.v1`
  release addition with five World tables (attempts, credentials, boards,
  their due index and runtime enactments), its
  interfaces (attempt creation below the admission cap `K`, the distinct original-signed
  runtime creator with frozen admission metadata and exact retries, account-signed transitions,
  and `RegisterParliamentCredentialV1`, the sole instruction of a direct signed input under
  the candidate-testing selection),
  the credential-aware seal with its planner, and the snapshot restore check of
  both cuts. The founded selection excludes the addition. The positioned pass runs at
  the start of every block of the global chain with one budget and position
  cursor for Parliament's and SCCP's items. Parliament's items (the
  casting-clock prelude, the height-progress ticket, draws from the committed
  exact-slot pulse, lifecycle items, closures and openings over those
  tables) run only on a root whose selection installs the family, and their
  outputs are committed as the leading rows of the block result within a
  partition reserved before the pass mutates. Runtime-only G3 effect preparation retains
  production certificate, time and exact-head checks. Its distinct receipt now has a selected
  result owner that admits it into a bounded per-block custody and commits it to
  `world.parliament_anonymous_runtime_enactments` in the effect's own transaction (bound by the
  certified World state root) before applying the effect. The release catalog
  includes a composed service profile for this owner. A candidate certificate
  cannot enact. The deployment-scoped bootstrap authority covers its named
  network's runtime upgrades only. Qualification remains unset and SCCP stays
  closed. Real-peer G3 enactment and rollback remain open. Listing reads a
  due index of at most `K` attempts. A keepalive that
  Parliament work alone makes due is fee-exempt, and the keeper wakes at
  Parliament's next due time. The real
  typed protocol is available for local testing with
  `scripts/test_parliament_ballot_local.sh` (or `--full`); its fixture board
  covers registration, voting, admission/execution, closure, replay and canonical
  block input/output roundtrips. The owner explicitly authorized testing before
  qualification.
  Binding-governance mainnet launch is no-go. The
  [profile record](specs/parliament_ballot_proof_profile.md) states the
  construction under development: a proof of selection from the sealed
  credential list, whose bytes are published at seal, over SHAKE256
  credential functions (commitment, 128-byte nullifier, and registration and
  vote authorization values under one secret), in a VOLE-in-the-head backend
  derived from FAEST v3.0. The second-opinion review decided the ballot-mode
  backend: 112 fresh random bytes per proof with a public salt, a 20-bit
  counter range with a typed exhaustion outcome, and a wider leaf
  commitment; raw proofs are 160,148 B (registration) and 233,012 B (vote)
  on the candidate row, reproduced by the final independent vectors. The standalone
  experimental backend (`crates/iroha_zkp_vole`) reproduces the official
  FAEST v3.0.2 component vectors and all twelve official signatures in its
  reference mode. The ballot
  relations (`crates/iroha_parliament_ballot_proof`) implement the final
  registration and strengthened vote relations on the salted, affine-checked
  backend; both rows have independent Python vectors and portable/accelerated
  checks. [B6 evidence](docs/validation/parliament_ballot_b6.md)
  extends the standalone vectors with adversarial/parser campaigns, direct
  upstream CRT comparison, cold-input/late-invalid measurements, live-heap
  accounting and supplementary physical-device evidence. An executable
  security ledger, precise generator-interface analysis and primary-source
  review expose the remaining primitive and reduction gaps. A source-pinned
  [V1 inventory](docs/validation/parliament_ballot_resource_bindings_20261221/README.md)
  cross-checks canonical framing, registration, seal, stamp, verifier
  operations and conditional buddy allocation bounds. The
  [current source review](docs/validation/parliament_ballot_resource_bindings_20261226/README.md)
  covers inline AES schedules, batched field products and the worker's
  allocation journal. The [worker ledger](scripts/parliament_ballot_worker_obligations.py)
  checks the hash schedule across 998 roster sizes and 26 outcomes,
  uses the fixture's actual policy width for counted calls and checks
  seven semantic refusal prefixes. Its [signed diagnostic](scripts/parliament_ballot_signed_sites.py)
  requires five transaction fixtures and checks portable scalar products
  alongside the vote and standalone counters. Current compiled results
  for these paths, native pre-admission, an all-path stack bound and
  complete refusal coverage are still missing. The
  [December 22 campaign](docs/validation/parliament_ballot_resource_bindings_20261222/README.md)
  failed its 250 ms limit: 223 of 1,426 accelerated verifications on a shared
  Apple M1 Ultra took 250 ms or longer (3 of 186 canonical, none of 248
  charged standalone, 51 of 248 standalone release and 169 of 744 standalone
  deploy). A repetition of the three sets with misses under lower load still
  missed it 13 times in 1,178. Compiled cost, all-input
  allocation and native stack completion remain unproved. The [resource proposal](specs/parliament_ballot_resource_contract.md)
  now implements whole-call/byte reservations and a bounded arena/native-stack
  worker. The 120 recorded calls cover the earlier build. Request-stage primitive counts
  reconcile with the conditional ledger; bounded-entry real-prover Keccak
  counts fit their component allowance. A bounded hybrid-driver proposal makes
  sampler, oracle-state and primitive-interface obligations explicit. A separate
  fixed-opening H5 derivation establishes a conditional initial transition at
  ideal-row entry, and both rows' zero fallback is verified. The conditional
  joint mask bijection preserves oracle/transcript state at an ideal-material
  public endpoint, with a separate [conditional adaptive deletion proof](specs/parliament_ballot_b6_hidden_assignment_deletion.md)
  reaching the unpatched ideal-material baseline. A distinct
  [direct public sampler](specs/parliament_ballot_b6_ideal_public_sampler.md)
  exactly realizes that endpoint under explicit fresh-slot premises. Its separate
  logical accounting bounds request/lifetime operations and persistent records;
  a separate reversible log construction now prices coherent lookup and append.
  A write-frame component now prices preparation and cleanup around that append,
  conditional on supplied canonical fields; generation and controller costs stay open.
  Complete reduction and physical-resource costs remain unknown. Primitive
  entry, proposal acceptance and complete reduction resources remain open;
  equality to real-root `Sim+` is not established.
  The borrowed-input worker now publishes fatal debit through a counted shared
  page after reproducing a blocking stdout failure. Its new 122 observations
  and full/broken-output controls pass, with 41.109375 MiB reserved on this Mac;
  all-input completion and full native-memory coverage remain unqualified.
  The [retained-image stack-v5 diagnostic](docs/validation/parliament_ballot_stack_v5_20261104/README.md)
  adds reviewed instruction coverage and image-bound ordinary control-flow facts.
  Every original resource obligation remains active, including the deferred
  Shape merge; all ten complete stack bounds remain unknown.
  The [retained frontend composition](docs/validation/parliament_ballot_frontend_composition_20261104/README.md)
  bounds one ordinary wrapper and its record leaf at 139 instruction events;
  all other callees and the 17 exceptional-entry words remain unbounded.
  A [conditional adapter bound](docs/validation/parliament_ballot_adapter_bound/README.md)
  isolates the ordinary wrapper's stack, instructions and owned input block;
  native and complete verifier costs remain opaque.
  Subsequent lockfile/allocator edits make the historical live-input check refuse;
  the retained adapter evidence remains bound to its earlier source interval.
  All 2,081 historical identities have been resolved, with four changed inputs
  recovered separately from Git; this does not qualify the current source.
  A [historical frontend bound](docs/validation/parliament_ballot_frontend_bound/README.md)
  now isolates dispatcher/record and fixed-count parser contributions, while
  separate profile and typed-decoder checks bound their outer ordinary paths.
  Lower constructor/validation, cryptography, allocation, cleanup, native and
  exceptional costs stay open.
  The [November 4 worker capture](docs/validation/parliament_ballot_current_candidate_20261104/README.md)
  retains passing portable/accelerated finite resource and fatal-output controls.
  Later rustup/Cargo.lock drift prevents latest-source qualification; stack-v5
  analyzes the retained images only. The [selected 160-node historical rerun](docs/validation/parliament_ballot_takeover_20261104/historical-nodes-current-rerun.json)
  reports 47 passed and 113 failed. This is not a full script-suite result, and
  no historical certificates were repinned.
  Earlier candidate evidence remains separate. A test/comment-only waker
  correction preserved custody checks and passed focused allocation tests.
  The [earlier compiled correspondence check](docs/validation/parliament_ballot_current_correspondence/README.md)
  reran four unchanged component analyzers on that worker's captures, retaining
  their premises and unresolved costs. That worker's later root-lock drift and
  the [construction-guard capture's six-file drift](docs/validation/parliament_ballot_construction_guard/README.md)
  remain recorded separately.
  Earlier captured controls cover the repaired phase, construction, Torii release,
  daemon startup, beacon-witness and execution-result source guards. The
  [historical result for the full source-contract test module](docs/validation/parliament_ballot_source_guard_regressions/README.md)
  remains bound to its inputs before two constructor-migration edits; the
  [separate post-merge source check](docs/validation/parliament_ballot_post_merge_source_check/README.md)
  passed on those changes without transferring that regression result. The earlier
  shared-dispatch capture passed both host bridge modes' checks; runtime
  qualification stays open.
  A standalone finish-and-discard
  adapter passes both-mode lifecycle and selected-buffer cleanup tests; it
  does not establish prompt cancellation or comprehensive secret erasure.
  A [conditional arena proof](specs/parliament_ballot_arena_sufficiency.md)
  now covers retained classes with an all-length frontend spatial bound;
  native allocator parity and selected compiled layouts support its premises.
  Compiled stack evidence conditionally resolves seven backend provider/drop
  sites; remaining indirect/native/recursive paths and target-set premises keep
  the full bound unknown. Failure-entry separation narrows 31 indirect sites
  to explicit unknown-cost failure obligations; an activation check excludes
  four explicit System allocation arms only under unproved noninterference
  premises. Separate source-ownership and compiled free-routing checks retain
  all ten unconditional free frontiers. A separate normal-return analysis
  explains ordinary-flow gaps while retaining native and exceptional costs.
  A new borrowed-input entry moves file retrieval outside charged work; its
  caller lifetime and independent size admission are explicit. The older worker
  I/O frontier retains its original scope. An instrumented verifier
  matches 132 finite allocation streams and passes 14 controls; universal
  correspondence remains open. A separate native endpoint observer passes its
  controls and finite proof campaign with no named native calls in the charged
  intervals; it does not bound hidden paths or complete native memory.
  Complete compiler/runtime correspondence, stack sufficiency and physical cost
  calibration remain open.
  The typed envelope and maximal structurally valid context fit their separate
  wire caps. Final integrated ingress/work/allocation certificates and the named
  validator/phone baselines remain open; Intel measurements are deferred to the owner.
  Core enforces the candidate's verification and capacity checks. The standalone
  resource evidence cannot qualify integrated execution. Production selection
  remains blocked because no section 5 gate is discharged. The review's arguments
  ([arguments record](specs/parliament_ballot_proof_arguments.md)) are
  written, conditional and awaiting independent review; they rest on two
  unproved credential assumptions (pseudorandomness with public leakage,
  and existential uniqueness of commitment and nullifier openings in
  selected contexts), frame-collision terms and the backend oracle model,
  none with a qualified bound, and no complete concrete-security ledger or
  attack-cost assessment exists. The review made two
  weakenings that await the owner's qualification record. Gate 1 is weakened
  from knowledge extraction to adaptive relation soundness, with
  authorization carried by gates 2, 3 and 8. The security contract is a
  complete proven bound
  below 1/2 at 2^64 quantum queries plus an independently assessed attack
  cost of at least 2^128 gates, which weakens the earlier 2^128-query floor
  and is not shown to be met. The owner's 2026-10-18 authorization in design
  section 12.2 permits schemas, Core integration, Torii/CLI/SDK paths,
  coordinated timed-OVN retirement and automatable qualification work alongside
  B6. Binding production use remains disabled until qualification; engineering
  completion cannot establish it. The epoch-seated fast pause panel reads
  protected citizenship restrictions. It grants no authority to impose them.
  Availability isolation (ballot design
  section 9) is implemented in `iroha_core` and `irohad`: no Parliament state
  creates pulse demand, vetoes a pulse or block, or gates startup; a sortition
  request waits governance-locally for the first consensus-native pulse height
  at or above its minimum lead; the missing-pulse failure, its redraw and the
  unavailable-slot index are deleted; attempt creation needs an NPoS cadence.
  Core mutation `HC224` guards the split, and the four-validator isolation
  corridor passes. On the `test-network-parliament-signers` beacon fixture,
  rebuilt on the signed all-edge DKG (the harness runs the signed ceremony; a
  test daemon derives only its own seat's share from the committed session),
  `ci/check_sora_parliament_lifecycle.sh` covers mandatory NPoS, below-threshold
  behavior, key sessions, committee rotation and the funded-order and
  unmandated-release cases. The extended suite needs fresh network evidence. A pulse never creates a block, so each corridor carries
  real work into every pulse and boundary height and reads pulses from certified
  execution; the below-threshold seat signs a corrupted share that its own
  producer refuses. Core installs a successor key only as the session of a
  certified committee-transition preparation: in the rotation corridor the
  incumbent certifies that session, every target seat proves its share custody,
  the boundary activates the prepared generation, and the mandatory
  pre-boundary pulse then finalizes on the successor session. The remaining
  obligations include qualification, governed timed-OVN retirement, saturated
  inclusion with mandatory certified merges, real-peer progress and a finite
  qualified attempt latency
  for the SCCP hold rule. The draw seed stays attempt-independent by
  design. The
  State inventory regenerates from the source again (63 inventory checks pass on a
  frozen copy of the 2026-11-14 working tree), and its generator refuses to write
  from a test executable older than its sources.
- **Services:** Musubi publication/paid contracts, standalone elections,
  SCCP live corridors and Inrou Linux/AArch64/KVM isolation remain unqualified.
  The [Inrou guest qualification](specs/soracloud/cli_local_control_plane.md#guest-qualification)
  drives stock daemons but has not yet run on a Linux/KVM host. It covers x86_64 only.
  [SoraNet private reads](specs/soranet/private_reads.md) require admitted streams,
  certified directory evidence and a single-use puzzle ticket per hop.
  Direct fetchers refuse mandatory relay requests.
  Production relay QUIC, Linux VPN helpers and live reward settlement remain unqualified.
- **Offline money/devices:** the [single KAGEMUSHA target](specs/kagemusha_single_design_proposal.md)
  uses a released wallet on a stock uncompromised OS, hardware-backed keys,
  a durable software provider and recursive proofs. Its Send is irreversible;
  recovery replays exact Payment bytes to the receiver, with no refund path.
  The old per-operation online-control implementation was deleted on
  2026-10-05. The accepted Q → A → Ω construction now has native proof,
  operation and shared-wallet components; original account admission and typed
  C/JNI/Swift/Kotlin integration are implemented. The structural Payment envelope
  is 9,979 bytes, pending acceptance under the complete authenticated producer
  catalog. Signed pre-key permits, native enrollment custody and the private verifier codec
  are implemented. The node journal now retains worker configuration and exact
  requests/results and freezes credential bodies before signing. Captured issuer,
  journal, private-worker protocol and universal-template Torii tests pass. The
  current Python enrollment package passes all 144 tests in a fresh Linux guest,
  with no skips and unchanged source/tool hashes. The new Rust descriptor-worker
  recovery test is implemented; its compiled Linux execution and deployment
  remain unqualified. Enrollment admits
  configured bank or asset/scheme-authorized
  operator providers. Every universal data space token is eligible: no Parliament
  approval, named-token allowlist or legal asset-class gate. Exact asset authorization,
  reserve backing and applicable controls remain required.
  Asset-independent enrollment templates and finality-backed universal asset
  selection are implemented. Actual Core registration execution, native registration
  intake, CLI package publication and shared ledger recovery pass their component
  tests. BOI retains its deployment authentication adapter. Bank-required policies
  retain bank KYC/freeze checks and never fall back after a bank failure. The rebuilt
  ABI27 host passes Swift, Kotlin/JNI and C# consumer suites. Captured source-drift
  records remain explicit; these results do not qualify the whole checkout or phones.
  The complete compact catalogue, compiled-source registry and typed native
  consumers have scoped component coverage. The [compact artifact goals](specs/kagemusha_compact_artifact_goals.md)
  retain source-bound loading, memory and package evidence; those diagnostics
  do not establish complete app startup or payment performance.
  The retained engineering A → B → C → unload fixture passes native recovery,
  once-only payout, certified replay, permanent Unload confirmation and
  conservation controls with final online balances A=900/B=0/C=100/reserve=0
  and supply=1,000. It composes separately captured Core and native owners with
  software hardware/issuer/committee fixtures; live four-validator and
  physical-device monetary acceptance remain open.
  E1 enrollment uses private process-bound elapsed readings after iOS denied
  the boot UUID; restart requires a fresh nonce-bound permit. Swift and Kotlin
  place heavy native calls on bounded 8 MiB workers, preserving synchronous
  ownership and separate payment versus folding/snapshot/collection capacity.
  Matching host JNI and Swift simulator regressions pass on their recorded
  candidates; they do not establish physical activation or payment acceptance.
  The portable archive-retirement journal has matching host crash and storage
  coverage. Retained-directory selection has replacement, mode and ACL refusal
  controls and measured host improvements; phone performance remains unmeasured.
  Immutable delivery evidence records retain exact app/native/carrier identities,
  source/DATA pairs and operation scope. Prior strict exports and matched native
  consumers qualify only those captured candidates. The combined reconciliation
  source requires fresh strict exports, generated registry DATA and matched
  consumers; source review, an ABI version or old package hashes cannot replace
  those checks. Further opening measurements, the two-second durable-completion
  target, the full native release matrix, physical-device recovery and full C12
  joint privacy remain open.
  The maintained setup and committed-fold scalar controls pass their scoped
  checks. All 47 fold controls pass with unchanged selected inputs, preserving
  the original 34 tests and adding real k7 reference-proof Terminal projection
  checks. The Receive test now constructs a genuine fourth-term equation omission
  instead of relying on an API that rejects every terminal fold; its native
  execution is pending. Both native k16 Terminal component cases now pass on a
  freshly rebuilt executable: same-prefix own-opening binding, and exact replay
  with cross-source and cancellation refusals. All 738 selected inputs and the
  retained executable were unchanged; this is not a complete compiler closure
  or an operation A proof. Reopen after Archive commit but before its covering
  fold now passes the bridge test-target compile check, with 3,556 selected inputs
  unchanged; its matching executable and genuine execution remain pending. The M3 probe parser
  rejects ambiguous counters, and catalog cleanup preserves uncertain child
  custody before fallible checks; their Python component suites pass. Native
  k16 terminal/A refinement and the complete hosted arithmetic/setup CI job
  remain unqualified.
  The [checklist](specs/kagemusha_evidence_gate.md) records verification without
  an approval gate; software markers claim no protection against OS takeover.

First-release contracts remain canonical APIs, domainless `AccountId`, Norito
wire formats and deterministic ABI V1. Sumeragi uses exact `3f + 1` global
committees, exactly `n - f` votes, signed RS16 availability and work-driven blocks.
Ordinary signing supports authenticated software custody. The first production
KAGEMUSHA target requires platform enrollment, genuine monetary proofs and
durable local state/replay authority under its stock-OS assumption; it has no
custom applet or one-use-key prerequisite.
