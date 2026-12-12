# Roadmap

Outstanding outcomes for Iroha 3's first release. [Status](status.md) records
current health and blockers. Owners below are code responsibilities; completion
requires the stated behavior on the same candidate. Detailed acceptance lives in
the linked specifications. Routine repair receipts belong in PRs and CI.

## Current priorities

Contract-controlled native locks require native controller/bypass/CAS/deadline
tests and application custody qualification. Complete controlled drawdown with
owner-consented waterfall distribution under native UID limits before migrating
that business path; preserve the original payer's beneficial holdings and
ordinary refund controls.

1. Deliver the recoverable payment contract below, starting with included-but-rejected
   ISO settlement and withheld AMX decisions across committee changes. Reuse native
   settlement, receipt, finality and workflow owners; complete each running flow
   before extending it. First-release changes replace superseded designs directly.
2. Complete remaining Nexus fault/restart qualification and restricted lane isolation
   after the paid settlement, serial restart and disjoint-lane recovery controls;
   preserve original funded execution through publication and replay, qualify lane
   retirement ownership, and reclaim physical storage only after retained global
   history releases its certified dependencies. The Nexus deployment and universal-root governance owners also need a
   Parliament-authorized keyed State cutover on Nexus, followed by four positive-height
   certified snapshot restores and replay through the tip ([P1 qualification](specs/network_deployment.md)).
3. Complete original funded execution through State/World acquisition,
   certification, Kura publication and restart; finish DS-local State and AMX.
4. Complete Sumeragi handoff H1–H6, including authenticated Linux artifacts and
   four-validator Taira readiness, paid-write and restart evidence. S7 and H6 still
   describe a reset cutover, which a running network no longer takes; the owner decides
   what evidence closes them.
   The deployment owner supplies authenticated operator context and runtime-only
   signing inputs. This handoff task owns the outcomes in the
   [Sumeragi handoff goals](specs/sumeragi_goals.md#active-handoff-completion-gates)
   and works only in `/Users/takemiyamakoto/dev/iroha` on `optimizations`.
5. Qualify the combined fixture/runtime and native release-owner corrections
   through a fresh library build, affected-owner runtimes, workspace checks and
   genuine fixture and native SDK artifacts on one source candidate. Qualify the
   joint X509 relation and transcript privacy, qualify maximum proofs across
   supported platforms within the unchanged proving-time and RSS limits, and
   complete process observation and hardware-specific address-space qualification;
   produce current q136 maximum proofs without widening resource limits.

The [Windows and Intel completion goals](specs/windows_intel_completion_goals.md)
track native custody, retained CLI/Core evidence, SDK and package qualification,
actual instruction execution, and the remaining named-hardware/resource gates.
Component correctness does not close an installed-release or performance gate.

The [first-release goals](specs/first_release_completion_goals.md),
[IVM goals](specs/kotodama_ivm_completion.md) and [ZK goals](specs/zk_first_release_goals.md)
coordinate this work. Remove retired interfaces directly; production behavior
remains deterministic and configuration-owned, with mandatory protocol semantics.

Core/retail-fee owners must qualify the integrated idle-settlement source owner
and exact receipt permits on the current candidate. Completion requires the
genuine Parliament due-height regression, paid multiwallet/month progress,
foreign-owner and capacity refusals, atomic balance/receipt/reward/cursor/witness
rollback, and complete source-seal reconciliation. Preserve the frozen shared
native budget, SNS remainder, distinct ordinary/governance pools and invariant
poisoning.

### SORA Nexus payment acceptance

The delivery contract is **payment intent → authorized effects → verified receipt
→ durable recovery**. These milestones extend the owners below and the existing
[Sumeragi S6](specs/sumeragi_goals.md) and [ZK task graph](specs/zk_delivery_graph.json);
they do not introduce another monetary executor, proof stack or status database.
All remain open until their complete behavior is demonstrated on the same source
candidate. Local test networks are in scope; live deployment and value movement
require a separate request.

Payment recovery in this first release covers pending payments, unresolved
escrow and restart safety. Retain authenticated progress and authority only as
needed to resolve those obligations. General historical State restoration and
backward-compatible storage or wire readers are outside this delivery scope.

| Order / existing owner | Gap and dependency | Runnable completion evidence |
| --- | --- | --- |
| 1 — N5, N12; Torii/model/Core | Correctness: resolve ISO settlement from authenticated successful execution, and preserve authenticated decision verification for every unresolved Yes escrow through rotation, pruning and restart. | Torii ISO lifecycle regressions with an included Rejected transfer, authenticated pacs.002 before reconciliation, missing/conflicting evidence and an Applied final payment with no later block; model/native AMX tests with delayed Commit and Abort through multiple handoffs, replay, wrong history, pruning and restart; named mutation regression. |
| 2 — N5, A3, S4; settlement/SDK/ISO | Integration: support one payment in the existing `SettleAtomic` owner; bind payer, stable intent and exact terms to its consensus receipt. Compose native successful-outcome/finality verification with durable SDK resume. Preserve original settlement and give returns a separate authorized reverse-payment lifecycle. Depends on milestone 1. | A 250,000-unit shared-asset payment with independently verified asset/scope, quantity, recipient, intent and fee outcome; insufficient funds; two gateways, changed terms, controller rotation, TTL expiry, dropped acknowledgement and restart produce one monetary effect. A durable bank inbox/outbox credits once from the verified receipt; a return has its own finality evidence. |
| 3 — N12 / S6; native AMX/service/SDK | Integration and qualification: verify retained Begin/Prepared/handoff/Decision proofs through the authorized, funded, supervised relay and its bounded durable outbound journal. Recover exact signed identities before retry, with explicit escrow limits and quorum-loss blocking. Depends on milestones 1–2. | One four-validator global root and two independent four-validator bank roots complete PvP, refusal, deadline abort, multiple rotations and crash/restart at every relay boundary. Deterministic loss/delay/duplicate/partition tests plus real-peer recovery; the final payment progresses with no unrelated traffic, no empty blocks and no local-time escrow release. |
| 4 — N4, N6, N8, C4 / F.4, A.1, X.2; State/Core/Kura/proofs | Missing implementation and validation: authenticate the retained context needed by pending payments and unresolved escrow across restart, committed validity policy, finalized-source proof dispatch and coherent resource admission. Shared State/Core/Kura changes have one integration owner. | Pending operations resume from their exact authenticated progress and original transaction identities; substituted or incomplete retained authority refuses. Identical signed inputs under different local caches, budgets and scalar/accelerated paths yield identical outcomes, fees and roots. Actual maximum and one-byte-over transactions/proofs/receipts traverse SDK, Torii, queue, signed RS16, verification and restart under unchanged fixed caps. |
| 5 — N11, C5 / B.2–B.3, S.1–S.6; private settlement/provers/SDKs | Integration: deliver genuine confidential settlement through one asynchronous operation and its prepared form, using authoritative context, encrypted audit material and durable recovery. Consolidate existing STARK consumers under the shared backend. Depends on the authority/resource work actually consumed. | Genuine proofs and money movement, nullifier/capsule/auditor/source/fee/replay negatives and crash recovery; private-settlement N=3 topology with sixteen validators and N=2/3/4/8/16 fault coverage. Measure the unchanged five-second proof-preparation-to-verified-receipt target, p50/p95/p99, throughput, memory and leakage across payload/query/storage/log/transport. |

Qualify the single committed `root_fees_v1` policy across Global and independent
data space roots. Required evidence includes signed H1 missing/duplicate rejection,
identical payment outcomes under different local settings, predecessor rates for
the entire update block, immutable post-H1 currency/sponsor custody, authenticated
fee receipts and final-tip replay. Rebuild generated profiles, schema and SDK
fixtures through their canonical owners before accepting the combined candidate.

Native payments do not wait for general proofs of arbitrary IVM invocations.
An authenticated Global Begin is a request, not authority to debit a private bank
account. Qualify the exact owner-issued `CanPrepareAmx` permission under the
participant's current committed direct grants, including distinct funded relay
keys, revocation before signing/dispatch and native execution, changed terms,
and recovery after a Yes vote. Historical permission proofs authenticate only
the selected cut; they cannot defeat later revocation or replace the final native
permission check. The same canonical payment identities and asset terms must be
explicit in ISO instructions; local gateway mappings validate them rather than
choose a new payer namespace.
The AMX relay must qualify the current idle deadline candidate: mandatory signed
time expiry, an original-Begin-authenticated funded `ExpireAmxV1` carrier, and
bounded local Decision recovery before submission. Polling alone never changes
escrow; participants need the actual certified Abort. The existing exact-carrier
journal resumes after restart and remains independent of a Decision produced by
another carrier. Bound the destination verifier's resident decision history while
retaining progress for each unresolved carrier and handoff; a per-call proof-read
limit alone does not bound memory, and blind pruning can strand obligations.
Qualify this path with its consensus/resource controls without
empty blocks, unrelated transactions or local-time escrow release. It depends on
the application clock guards in [Sumeragi §4.5](specs/sumeragi.md). Full State roots now forward the certified
flag into a local vote guard; Global proposal pacing retains future-only work
for timed retry and rechecks canonical time on original output reuse. Committed
drift bounds are checked in genesis, parameter changes and lane policy. Current
source also guards routing-lane execution and retains its selected batch, existing
Queue admission lease and funded encoding across clock waits. Current-source
qualification of expiry, withdrawal and readmission during retained lending remains open.
The Queue candidate now binds each retained input to its exact non-reusable admission
incarnation in the existing funded owner. Unrelated arrivals preserve completed Global and
lane payloads; removal and same-hash readmission retire them. Qualify the reproduced
sustained-ingress controls and actual queue overflow/refund behavior on the combined candidate.
Hash equality alone cannot authenticate a retained admission after removal and readmission. Complete
those controls, including certified re-proposal/replay exemptions, before
claiming timed abort guarantees.
Specify the committed-time expiry semantics and clock-skew margin explicitly;
an upper clock bound alone also does not prevent stale-time Commit decisions.
Any required freshness guard belongs at Prepare admission, with the same certified
exemptions, never in monetary validity or replay.
Cached execution and a durable but unsigned Prepare reservation do not establish
that a first vote was signed while fresh. Qualify the exact source/result-bound
signing gate and the existing safety-record persistence barrier across stage waits,
signer refusal, rebroadcast and restart. Only a genuinely held matching PrepareQC
or an authenticated already-produced signature supplies the corresponding exemption.
The native proposer-time candidate lets a fresh view retain the exact still-admissible
signed inputs while authenticating a timestamp above the deterministic parent/input floor.
Retained payload retries and certified re-proposals preserve their original timestamp;
followers and cold replay use that authenticated value. Qualify this after an idle partition
without replacing an unknown carrier or manufacturing unrelated work. Transaction TTL,
Queue expiry, native AMX time deadlines and CT5 remain separate required controls; the
simulator's wall-stamped payloads alone do not establish final-payment restart progress.
External customer credits use durable application inbox/outbox handling; their
database effects are not claimed to be atomic with ledger settlement. The current
resource contract's carrier/block inequality holds numerically. X.2's resource
agreement is qualified on its recorded four-validator candidate, including
exact/one-over transactions, inconsistent parameters, restart and startup refusals.
X.2 remains in progress on F.2 and P.1; X.4 owns actual maximum native-proof
delivery, and F.4 owns the remaining committed-policy and carrier coherence. No compatibility aliases, dummy movements or relaxed fixed proof caps
close these milestones.

## Architecture and build

The [architecture plan](specs/first_release_architecture_redesign.md),
[repository map](docs/repository_map.md), [SDK inventory](docs/sdk_inventory.md)
and [schema contract](specs/norito_schema_identity.md) define the boundaries.

| ID | Outcome | Owner | Completion criteria |
| --- | --- | --- | --- |
| A1 | Physical model boundaries | Model/Norito/schema | Extract remaining foundational/privacy/service owners with acyclic dependencies; qualify mandatory JSON, declared identities, exact frames and default-stack State coverage. |
| A2 | SDK/service separation | SDK/storage/Musubi | Remove remaining service-runtime edges and standalone CLI duplication. Qualify the separated `iroha_private_settlement` native preparation and recovery owner with authenticated context, durable secret custody and original proof/error semantics. Keep one journal/clock/publication owner and typed storage adapter; retain every shipping dependency boundary and review exact budget deltas before qualifying CLI packaging. |
| A3 | Async client closure | Rust SDK/callers | Complete capabilities, structured errors, streams and consumer migration; four-validator isolated contexts, cancellation, bounds and acceptance/finality qualification. |
| A4 | Core/Torii cohesion | State/storage/routes | Separate restore, merge, execution and caches while preserving atomic overlay/rollback; capability-owned routes without facade-only layers. |
| A5 | Compiler/resource budgets | Build/component owners | First complete the [local build goals L1–L6](specs/compile_bloat_optimization_goals.md#active-local-build-goals): successful current builds, reviewed inventories, repeatable warm-cache baselines, at least 30% lower no-op time and measured edit-loop improvements, without CI changes. Separately complete the wider compile-bloat goals: requalify test/daemon baselines and introduced units; meet per-unit limits, 25% model reduction and 13-GiB release ceiling on pinned supported Mac/Linux hosts. |
| A6 | CI/generated ownership | CI/generators/SDKs | Execute affected/full selection, distinct message-control builds and network corridors with correct aggregation; one drift-checked Norito fixture producer and complete generated inventory. |
| A7 | One Kotlin/JVM SDK | Kotlin/Android/Java consumers | Migrate capability/fixture/native/publication gaps before deleting duplicates; preserve assertions, JDK 8 guard, Java-callable APIs, no reflection and Android isolation. |
| A8 | Current documentation | Component/docs owners | Concise status/outcomes, accurate source-coupled specs and working links; public guides in optional `iroha-docs`, with no mandatory development diary. |
| A9 | Two maintained Iroha 3 nodes | Rust node, Makoto node and protocol maintainers | Qualify [independent Rust and Makoto implementations](specs/makoto_rewrite_plan.md) against shared wire, execution and finality vectors. Implement and test the Makoto libraries for the [Rust crate inventory](specs/makoto_crate_inventory.tsv). Qualify honest nonvoter admission on unchanged Rust validators by implementing the active baseline IVM host and integrating the authenticated VerifyProof registry and receipt path with transaction permissions, fees and retention. Repeat full-size and committee-change sync over SoraNet once the native peer meets its admission requirements. Extend the [Makoto node](../iroha-makoto/bins/iroha3_peer/README.md) beyond ordinary asset transfer, mint and burn replay from authenticated baseline World snapshots. Extend fee accounting to sponsorship and other settlement modes. Implement remaining permission and admission rules, qualify keyed State lookups through a live governed profile transition and compare complete locally computed execution commitments with Rust certificates. Release each independently and demonstrate mixed-validator finality, recovery and governed upgrades. |

## Ledger, consensus and configuration

Authoritative contracts: [Sumeragi](specs/sumeragi.md),
[S1–S9](specs/sumeragi_goals.md), [lanes](specs/sumeragi_lanes.md) and
[evidence API](specs/sumeragi_evidence_api.md).

| ID | Outcome | Owner | Completion criteria |
| --- | --- | --- | --- |
| N0 | Complete Sumeragi | Core/P2P/Kura | S1–S9: execute-before-vote, round overlay, signed RS16 acquisition, DS-local finality, AMX and evidence/committee scheduling; the KAGEMUSHA mint-finality authority is deleted. The generic consensus attestation extension is deleted. Qualify retained validator-generation identities, BLS committee proofs, exact quorums, committee-boundary progress, CommitQC safety, rejection of retired wire fields and original execution custody with named mutation tests and real networks. The proposer and node-driver owners will reproduce gas-burst stalls and qualify bounded selection in global and lane proposal assembly, preserving certified re-proposals and replay. |
| N1 | Driver/storage closure | Driver/State/Kura/daemon | Sole driver passes conformance oracles, certified execution and retained custody; per-key safety records and remaining retired storage/SDK owner removal. |
| N2 | Consensus qualification | Simulator/CI/operators | Nightly fault scenarios at 10,000 seeds and every mutation killed; native authority and fresh Taira four-validator readiness/write/restart. Governance owns deployment policy. |
| N3 | Dataspace topology/SNS | Nexus/Core/deployment | Manifest-owned membership/privacy/DA/governance; additive activation preserves certified history and cold replay; prove physical server/storage isolation. |
| N4 | Bounded execution/query | State/triggers/query | Consensus-owned budgets, reverse permission index and one registry; deterministic benchmarks, rollback/restart and no production invariant-bypass mutators. |
| N5 | Accounts/fees/transactions | Model/executors/SDKs | Remove inert/redundant carriers; one executable/signing registry. Qualify Hijiri fees, 120,960-block delay, exact quotes and native transactions under stale/private/loss cases. |
| N13 | Multisig occurrences | Native model/Core/Torii/SDKs | [Occurrence contract](specs/multisig_proposal_occurrences.md): identical payments execute independently, retries never duplicate, cancellation and rooted evidence bind the exact occurrence, and all controller changes invalidate outstanding proposals. Validate matching SDKs and deployment. |
| N6 | Authenticated recovery | Kura/startup | Emergency Fast read-only; Strict restores writes. Bound authentication without premature body/snapshot/World decode; positive-height replay and canonical export. The Strict startup owner will profile the admitted successor and R over the same 15-block interval on a stopped BOI store copy after the cutover. BOI supplies the copy and host measurements. |
| N7 | Identity/obligations | Nexus/Torii/Connect | Exact chain/genesis/network binding, snapshot pagination, authenticated renewals/tombstones, audited irreversible AXT retirement and per-issuer quotas. |
| N8 | Configuration closure | Config/runtime | Complete [C5/P2/P8 controls](specs/configuration_simplification.md), generators, aggregated errors and four-daemon paid DPN; qualify the BPNG local preset through contracts, fee authority and application provisioning; one default source without aliases, silent clamps or production environment controls. |
| N9 | Observable durable runtime | Telemetry/logger/Torii | Metric reachability, exporter isolation and immutable classified status; exact retries under crash/disk-full/half-close/permission and cancellation/timeout races. |
| N10 | Current fixtures | Governance/integration | Full feature matrix for catalog/genesis/history, compiler/Kura and callback repairs, preserving real finality and adversarial assertions. |
| N11 | Private settlement | Core/Nexus/native proofs | [Canonical settlement](specs/private_settlement.md), exact authority/publication/recovery and bounded proofs; ten fresh N=3 successes, five-second end-to-end target, N=2/3/4/8/16 faults and aligned leakage/resource campaigns; formal/independent release review. |
| N15 | Public capsule padding class | Private settlement | Governed successor to the [padding class fixed inside the audit-policy body](specs/private_settlement.md): commit the class publicly in `ActivatePrivateSettlementPoolV1` and `RotatePrivateSettlementPoolPolicyV1`, in the current and prior governance projections with their snapshot and proof fields, and in the restricted governance record, as new definitions under new wire identifiers selected through [live runtime upgrades](specs/live_runtime_upgrades.md). Activation and rotation keep their guards and planner refusals; revision equality includes the class, an unchanged plan keeps its idempotent outcome, and a write plan checks the incoming class against the mask in force at the executing height before its first insert, then applies atomically. Rotation archives the replaced class with its digest, epoch and lifecycle. Lean proves, separately for activation and rotation, that an applied transition installs a class the mask permits and that the idempotent branch preserves state; affected catalog entries and Rust anchors are re-reviewed. Completion: tests for the mask boundary at `E - 1` and `E`, retry after exclusion, stale rotation, rotation out, class-only substitution, unchanged state on refusal and historical recovery under the original class; an existing network adopts the successor only after continuity of retained material and pending work is established. |
| N16 | Wallet pool reuse | Private settlement | Open outcome: the shipped wallet discovers and spends a received output on the same pool after restart. Today it accepts staged witnesses but does not discover received notes, maintain membership paths as the pool advances or retain a spendable change opening after reconciliation ([protocol](specs/private_settlement.md)). Completion: authenticated ordered pool history or witness updates, bound to the certified cut by full frontier equality and receipt authentication, with an explicit incomplete-history refusal that keeps the last verified checkpoint; production note discovery and decryption for recipient, change, positive sponsor reimbursement and zero cover outputs; durable spendable openings published atomically with the scan cursor and surviving restart and backup restore; outstanding reservations that a stale head, timeout or elapsed height never releases; and a retained real-process run in which the shipped wallet, after reopening its store, makes a second finalized spend of an output it actually received in an earlier settlement on the same pool, with distinct role credentials and genuine proofs. A spend with a test-supplied witness does not close it. |
| N14 | Live runtime upgrades | Core/State/governance/SDKs | Execute [live runtime upgrades](specs/live_runtime_upgrades.md) §14 (the change-set lifecycle with its committed notice and provenance policies, node-side attestation, panel containment with its ratification case, escrow and AMX obligations, release additions with storage installation and nested-World snapshot members, stable envelopes, `--check-replay`, the operator routes that draft an addition's activation and a migration's steps, and the `iroha.runtime.lifecycle.v1` addition, compiled over the baseline, Time, Ironwood and Ironwood-with-Time families, with the kernel's obligation registry, its migration engine with storage retirement and panel containment of a running migration, the committed checkpoint policy with checkpoint production and retention, and the adoption anchor and startup floors every validator signs through its node's operator routes, are [as built](specs/runtime_upgrades.md); Taira adopted the foundation with a660d601da, whose import is deleted): qualify captured registered-obligation execution beside replacement bindings, qualify the selected contract kernel host profile and native escrow, AMX and game capture services, including the certified two-root game reservation/export/import/acknowledgement protocol before live activation; governed addition activation in the real-network test harness (restoring `tides_independent_roots`); qualify the selected deferred-consent service, captured multisig/trigger semantics and explicit current-binding registrations; storage capabilities; validate the distinct original-signed anonymous runtime creator and typed admission adapters; qualify the compiled result profile and its prepare/admit/commit path for the standalone G3 receipt under real-peer runtime enactment and Parliament's governance-clock/ballot authority (production qualification remains `None`); qualify exact bounded checkpoint capture and the durable authenticated store boundary; qualify original-image replay across pre-acknowledgement crashes, repeated startup, interrupted staging and original-resource retries; qualify the connected portable checkpoint export, sparse Kura bootstrap, authenticated DA projections, original successor replay and metadata-only consumers without earlier block bodies; qualify bounded operator-authenticated peer delivery and copied received-store replay; qualify permanent retirement history, every-root receipts and known native-code alias coverage; complete authenticated child-local alias coverage, the reviewed source-removal guard and oldest-floor deletion rehearsal; complete-State coverage (G1-D2, after the policy cells of G1-D3 move to committed State); on Taira, qualify the dormant C10 addition against the restored frozen baseline and complete the coordinated decoder rollout authorized on November 18 before root-authorized governed activation, activate the lifecycle addition (its Ironwood-with-Time composition, through a governed proposer Taira does not have yet) and ratify the adoption anchor with every validator's statement; each later release qualified against a copy of a Taira store with `--check-replay`; then Taira passes the acceptance journey (§1.3). |
| N15 | Account ID commitments | Model/Core/Torii/SDKs/IVM and Minamoto adoption import | Qualify the [50-byte commitment](specs/account_id_commitment.md) across regenerated artifacts, all five SDKs and native ABI 34. Replay the original 499-case IVM reference and record only reviewed differences. Complete local refusal and real-network checks before the approved fresh Taira genesis. Minamoto adopts the foundation. Series step 1 (`bab0e101d3`) has landed; unit 1b and the local-refusal units (before step 2 and any network qualification), steps 2 to 6, the flip and the phase 4 regeneration remain, and no series commit is deployable to Taira's current chain. Minamoto adopts the foundation and this layout together: its one-time adoption import re-keys its State (owner decision 2026-12-09). The re-keying table, the consumed SORA 2 burn set and the version 1 burn-remark resolution are published and checked before adoption, and Polkaswap ships version 2 remarks first; the import's open items are 13 to 20 (section 9.3). SCCP codec 3 exact-length tightening (open item 7) stays with the SCCP owner and must land before any route is installed. |
| N12 | Production lanes/AMX | Lanes/Queue/Kura/SDKs | Per-instance authority/records and O9 isolation, elastic scale/restart, SDK/OpenAPI and real-peer load; DS-local State and S6 prepare/escrow/decision/settle. |

Original-pool funding must cover retained inputs, projections, proof graphs and
scratch. State/World/membership/journal authority must survive partial publication,
recovery and reclamation. Qualify silent authors, saturation, authenticated
loss/replay, all-seat restart and final-transaction progress on one four/seven-peer
candidate. Geometry changes cannot silently remove or replace live lanes.

[Staking](specs/staking_validator_completion.md) requires real-XOR eligibility and
consent, immutable validator authority generations, E+2 elections, a full E+1 preparation
interval, per-seat beacon custody and atomic activation. Repeat the staking network
scenarios that pass on a frozen working-tree candidate (paid 4→7→4 with exits, a slash
while unbonding and remainder withdrawal; retention; missing signer) on the committed
release candidate; qualify funded rewards on an aged network (the
[reward gate](specs/staking_validator_completion.md#real-network-reward-gate) rules out
a disposable run); close distinct-fee-asset bounds, then DA/liveness, formal, SDK and
workspace gates.

## SDK, native and physical delivery

See the [JVM inventory](specs/jvm_consolidation_inventory.md),
[native release contract](docs/norito_bridge_release.md),
[KAGEMUSHA design and goals](specs/kagemusha_single_design_proposal.md#10-goals-and-execution-order),
[first-release completion sequence](specs/kagemusha_single_design_proposal.md#101-first-release-completion-sequence),
[compact artifact and phone performance goals](specs/kagemusha_compact_artifact_goals.md)
and [verification checklist](specs/kagemusha_evidence_gate.md).

| ID | Outcome | Owner | Completion criteria |
| --- | --- | --- | --- |
| S1 | Python delivery | Python/native SDK | One typed credential/session, cohesive routes and bounded import/response/codec; native vectors, wheel/install/typing and four-validator corridor. |
| S2 | JS codec/package | JS/native host | Exact options/exports/context, one `dist/` authority, exact module graphs, browser isolation and runtime-memory bounds; installed source custody, native/portable lanes and four-validator parity. |
| S3 | C# API/package | C#/native bridge | Canonical prepared operations, faucet metadata, immutable parsing, documented API/allocation checks and real Windows/native packaging. |
| S4 | Shared wire/activity | SDKs/Torii | Canonical signing/executable/account fixtures, multisig witnesses and snapshot-bound activity with bounded cursors and expiry. |
| S5 | Kotlin closure | Kotlin/Android | Finish Java/JNI/publication retirement; release transport/attestation/Nearby and CUDA hardware qualification with separate host/device evidence. |
| S6 | Native release matrix | Bridge/platform owners | Signed same-source current-bridge AAR/XCFramework/JNI/wheel/host packages; all SDK checkpoint/wire/alias/SNS and OS/architecture matrices; retired layouts fail closed. Swift framework construction, installation and native suite qualification follow the [completion goals](specs/sdk/swift/native_framework_completion_goals.md). |
| S7 | Recursive KAGEMUSHA | Core/coordinator/proofs | Execute [first-release goals KR0–KR7](specs/kagemusha_first_release_goals.md), including the implemented deferred Archive admission, existing maintenance worker and mandatory bridge exchange lifecycle through rebuilt SDKs, genuine fixtures and physical probes, against the current compiled domain of 22 routes; the checked-in registry's 18 Q-program indices are DATA, and admitted route/program counts must come from each freshly qualified installation. G3/G4 (G1 objects and vectors exist in `kagemusha_wallet_v1`, the native σ step relations in `iroha_kagemusha_proof`; G6 deleted the superseded refund paths and duplicate monetary engines): qualify the implemented Q → A → Ω construction within the 10,034-byte bounds, re-keying and qualifying every staged producer under the fixed-stage immutable context and acyclic carried-scheme authorization, completing [native BLS finality goals NF1–NF6](specs/kagemusha_native_finality_goals.md), qualifying the approved direct signed-genesis/epoch receipt admission before Advance, the current single-terminal A_Load relation with no W continuation, and compact Load/Send/Receive/Archive catalogs under rebuilt keys and signed inventories, without transferring retired recursive-finality or earlier staged-Load evidence; qualify the native/circuit operation bindings and G1-consuming wrappers under the complete current installed graph; qualify the concrete native startup/account-admission owner and typed SDK lifecycle against the complete installed graph; complete proof/receipt lineage, irreversible Send, exact Payment replay, permanent receive deduplication and offline onward spending through real A→B→C→unload; qualify the integrated total-transcript, fresh masked-proof and compact-Payment source through matching SDK/node consumers; qualify the closed native k16 TerminalFrame and circuit refinement against the new bounded verified-source controls, execute the corrected fourth-term equation mutation under genuine Receive cases and extend the passing diagnostic k16 replay/own-opening controls to actual operation and circuit refinement, and preserve the distinct hypotheses of the retained offset and conditional ideal-model lemmas; discharge the [C12 composition and refinement obligations](specs/kagemusha_c12_composition_v1.md) for that exact source, including adaptive histories, checkpoints, retries and physical storage refinement. Conditional source arguments and component tests do not close full C12. Finish combined runtime validation of the applied SCCP certified-result and native consumer migrations, including production consensus signing/proof verification under the specified native transcript; current model and retirement fixtures are regenerated. Qualify TON deployment using the rebuilt native contracts and regenerated StateInit; all 145 emulator cases now pass within unchanged storage/gas limits. Complete forgery/hold authority before rebuilding the node/network candidate. Preserve the completed strict engineering/production profiles, matching registry DATA, audited native builds and host JNI46 evidence for the 16 October captured candidate; later source changes require matching qualification. Preserve the captured seven-stage Bootstrap/Activate/Load, A→B→C→Unload, archive restart/replay and local certified settlement/confirmation result; qualify the implemented fresh-ID duplicate Receive after receiver restart, reverse-direction payments, restart after Archive commit before its covering fold, and genuine variant/control/fee/charge continuations against matching artifacts. The host campaigns use an engineering issuer, simulated payment hardware and a local StateExecutor/BLS committee. The portable archive-retirement journal passes its matching host crash and storage regressions. Execute the maintained local acceptance controller with its fresh genesis owner, same-network catalog and the actual configuration emitted by the engineering issuer composer; then qualify actual KAGEMUSHA money on the reported four-validator reset network separately. Complete production receipt, native wallet-open, connected-phone authentication and monetary qualification, complete envelopes within 10,034 B, physical two-second p95 durable completion, memory/storage bounds and iOS keychain power-loss/restore refinement. |
| S8 | Durable money | Native/platform/reserves | G2/G5: qualify the implemented native background fold execution, cooperative payment preemption, canonical delivery receipts and durable CloseLoads signing; complete and qualify the recovery-body commitment/opening migration, authenticated private/public custody joins and bounded exact retries after collection; qualify the Rust stock-OS journal/marker `Advance` provider, retained collection, owner-bound custody deletion and typed Kotlin/Swift bridge against rebuilt artifacts and devices; qualify the node-owned E1/worker/signing journal and connect authenticated private platform verification, current account eligibility and the scheme-rooted Enrollment signer with exact E5/E6 recovery and Torii routes; qualify any universal data space token through authenticated release/enrollment templates and finalized exact Global registration, without Parliament approval or a token allowlist; reserve-backed loads, one-use redemption/fee claims, optional controls default off. |
| S9 | Mobile/Nearby/NFC | SDKs/device providers | G4/G7: shared Rust core with Swift/Kotlin adapters and one envelope over NFC/radio/QR/Petal; record device recovery, replay/restore, memory/thermal, size and latency results while integrating and using the POC. Complete physical Android/iPhone one-hold payment and genuine ACK in both directions, including exact-exchange card-expiry recovery after callback settlement, and camera-readable receipt QR recovery. |
| S10 | Private-file/ZK-ACE SDK | JS/privacy/native | Governed two-pass intent signing, nonserializable private witnesses/erasure; Windows secure storage and authenticated native packages. |
| S11 | Petal Stream devices | Petal/SDKs/device providers | [Device protocol](specs/petal_stream.md#8-qualification): 20 timed runs per device and distance on governed profiles including a low-end 480p–720p Android phone, a modern iPhone and a webcam; `ScanStats` lane rates and capture-merge attempts/recoveries filed per device with exposure compensation at 0, −1 and −2 EV, and the Swift/Kotlin/JS/Python/C# readers re-run against the same recorded camera captures. Field results tune the inferred-corner search and the 500 ms tracking window, and measure tracking on hand-held phones. |
| S12 | Collection query qualification | Torii/SDKs/CLI/MCP | Qualify the 2026-10-25 Explorer block-feed candidate: conjunctive height seeking, source-budget partial pages through final public projection, and fixed-size visibility/source-bound summaries. Live qualification exposed per-row runtime-projection decode exhaustion and successful partial pages preventing adaptive admission growth. The corrective candidate reads the pinned canonical hash source without a World view and retains the original owner-refusal signal across successful partial pages; focused regressions cover both, and repeat live qualification is pending. Existing source tests cover canonical-source invalidation, private-reader controls and complete partial-page continuation. Complete cold/warm measurements and approved runtime deployment before enabling concurrent Explorer ranges. Qualify the [shared query contract](specs/torii/collection_queries.md) on current-source live peers: visibility across data spaces and exact totals/aggregates, deep history after restart, changing authorization between pages, bounded sparse scans and every SDK's installed/native suite. The [implementation completion goals](specs/torii/query_completion_goals.md) define the component contract; they do not establish release readiness. |

## Cryptography and VM

Contracts: [Norito](norito.md), [schema](specs/norito_schema_identity.md),
[IVM completion](specs/kotodama_ivm_completion.md),
[Kotodama syntax and developer experience](specs/kotodama_devex_goals.md),
[FASTPQ](specs/fastpq_plan.md)
and [privacy closure](specs/privacy_first_release_closure.md).

The [ZK delivery plan](specs/zk_delivery_plan.md) and its
[task graph](specs/zk_delivery_graph.json) own the ZK, privacy,
authenticated-State and FHE outcomes: the rows here state the release outcome,
and the graph holds the tasks, their status and their evidence. Three criteria
come from the [resource contract](specs/zk_resource_contract.json). For C5, the
maximum-proof transport (plan task X.2) closes the contract relations it owns;
`private_settlement_carrier_within_includable_transaction` belongs to F.4's
committed policy. For N5,
the canonical signed attachment occurrence and aggregate frame carry a
ceiling-sized proof through every SDK and native admission path (I.1); the
separate 8 MiB staging list is not a signed-transaction limit. For N4 and N8, no validity bound of the contract is node-local: the last four, the
`[nexus]` uploaded-model and DA ingest quotas, are protocol constants until a governed
change set activates `nexus_quota_policy_v1`; qualify that activation on a network, and
enforce or remove the five bounds that no state transition compares with anything (F.4
owns four, I.4 the fuel value); 45 bounds are committed as `zk_validity_policy_v1` and
15 as `pipeline_validity_policy_v1`, with no node-schema key.

The signed State row route and the native Ironwood Python reader implement
payment preparation against the governed keyed commitment. Complete the
[BOI application campaign](specs/ironwood_boi_integration.md) with its owners.
Confirm adoption of these APIs, archive the checked schema and original row
responses, and qualify payment and recovery on the four-peer candidate.

| ID | Outcome | Owner | Completion criteria |
| --- | --- | --- | --- |
| C1 | Norito/derive closure | Norito/derives/primitives/MV | Explicit archive context, fallible aligned/scalar/tree allocations and owned values; retire unused adapters, share emitters, meet compile budgets/UI tests. |
| C2 | Deterministic VM/compiler | IVM/Kotodama/hosts | G1–G8, ABI V1, fallible lifecycle/erasure and detached proof custody; qualify integrated trigger-action relations, complete Musubi and membership/frontier capture and State/Kura publication, then native execution/private invocation/AXT; identical gas/traps/state/proofs, complete cache/index/control and host/native scratch allocation custody, retained observation recovery and authenticated calibration. |
| C3 | Signature audit | Crypto/consumers | ML-DSA/Aigis-Sig2-SM3/SM2/GOST/FHE feature/lint/custody, mixed-torsion Ed25519, PoP and threshold-BLS beacon/side-channel review; Musubi State-reader prerequisites. |
| C4 | FASTPQ/backend | Prover/verifier/reviewers | Masked 301-column/77-query SHA3/SHAKE DEEP ordinary/AXT relations and bounded work/RSS; preserve current maximum ordinary/AXT component proof passes while completing finalized-source admission, AIR/FRI/hash/qROM/privacy review, hardware/four-peer parity, embedded authenticated Metal and driver-loaded CUDA host. |
| C5 | Privacy authority/degree | ZK-ACE/STARK/AXT/IVM | Finalized source State and signed amount/intent, six-lane/qROM/AIR/FRI and exact SDK parity; explicit terminal degree/geometry; qualify the joint X509 relation and transcript privacy, and qualify maximum proofs across supported platforms within unchanged byte/RSS, literal address-space and 300-second limits; unsupported paths stay disabled. |
| C6 | FHE/MKHE/Figure 9 | Crypto/model/proofs | Complete native40 correspondence/full-size eight-party replay; qPCS redesign within fixed work bounds, governed Figure 9 keys and independent measured ordinary-stack proofs. RNS-BGV: review the dual-model 128-bit classical screen against current MATZOV estimates and qualify a profile for each RAM-LFE class. |
| C7 | Acceleration | Native backends | Automatic target-appropriate daemon defaults, ten reproducible signed embedded CUDA PTX families, driverless daemon startup, actual CPU/Metal/CUDA KAT/root parity, authenticated library/device/calibration, fault quarantine, side-channel and RSS/throughput; unqualified T256/MKHE stay scalar. |
| C8 | Kaigi sessions | Model/crypto/Core/SDKs | Release-profile evidence for the passing [four-validator gate](specs/kaigi_four_validator_lifecycle_v1.md); private proving in the Kotlin, Swift, Python and C# SDKs; a governed path to enable private calls on a running network, because verifying keys can only be registered at genesis; [SoraNet relay routing](specs/soranet/kaigi_over_soranet.md#outstanding-work), which needs an owner trust-model decision. |
| C9 | Native PLONK/IPA prover | ZK/prover owners | Qualify source-bound VK-to-PK reconstruction, wallet admission and proving-buffer release across current native-finality operation stages. Resolve the dense A chip workload's remaining margin: the retained campaign failed at 36.554105 CPU seconds; the current first-overflow single-process diagnostic verifies two 7,648 B proofs with slower CPU 35.573358 seconds and kernel peak RSS 663,453,696 B. Its time meets the 36-second hard limit but exceeds the 32.4-second block-median qualification margin; this diagnostic has no calibration or campaign verdict. Qualify all eight configurations under the unchanged margins, owned-witness method and process-wide 64 MiB MSM budget; measure the installed native single-terminal Load separately. No complete resource campaign qualifies the changed engine; the earlier four-thread real-Q failure at 10.22 seconds remains retained. Current range/carry component checks and conditional binding review do not establish timing qualification. Retain earlier failures, borderline margins and invalid attempts. Qualify PIPA-R/PIPA-AS operation relations, corrected-claim branches, lineage, transport and CreditStatus through the complete authenticated catalog and real offline exchange; finish the soundness and joint privacy obligations under the explicitly accepted recursive Fiat–Shamir assumption, without treating that design decision as C12 closure. Native v4 passes the scoped engineering journey; complete live-network and physical runtime qualification and rebuilt node/SDK delivery for the migrated, re-keyed [native consumers](specs/native_prover_migration_inventory.md). Retired vendor trees and the temporary oracle are deleted; source guards pass. First release has one production engine, with no compatibility decoder or old-key fallback. |
| C10 | IVM ABI consolidation | IVM/Kotodama/Core/step AIR/SDKs | The consensus-visible consolidation is in the tree with its fixtures regenerated: a 48-byte program header whose `max_cycles` is a ZK-only trace bound; 32 registers with 14-bit immediates, 19-bit `JAL`, one 24-bit `SCALL` and rejected reserved bits; ISA formats, register count, privacy-tag join and instruction fault mapping bound in the ABI descriptor; `Numeric(DivisionByZero)`/`Numeric(RegisterIntegerOverflow)`, `CallDepthExceeded` and `ControlFlowViolation` instead of `AssertionFailed`; gas as the sole caller-owned budget; the constraint log deleted; the step AIR proves the joined tag. It changed contracts of Taira's installed baseline (ABI hash, header, ISA, frozen instruction layouts, admission, faults, gas). Owner decision 2026-11-16 ([profiles record](specs/runtime/ivm_baseline_and_c10_profiles.md)): restore the installed baseline exactly as a frozen baseline engine and publish C10 as the separately selected addition `iroha.runtime.ivm_c10.v1` with new payload types and wire IDs, dispatched by authenticated profile; phases 1–6 of that record (fixtures and oracle, profile context, baseline engine and Kotodama backend, atomic baseline cutover, C10 definitions, cross-profile and four-validator qualification). Phases 1–4 are done: ABI V1 runs the frozen baseline engine again and Kotodama targets it by default. The dormant addition has certified component coverage for its activation boundary, signed registration and invocation, callbacks, retained-history replay and complete-State snapshot restore. Qualify the signed release on the full Core, mixed-profile, consumer-decoder and four-validator gates. The November 18 decision authorizes the new release wire identity. Activating it on an existing network still needs an owner-authorized approval step. The first root or path request now reserves and allocates the Merkle tree from the image’s original pool. ZK trace collection makes this request at invocation entry. The C10 interpreter selects its observer implementation at invocation entry. Ordinary register accesses and exclusive guest loads use the selected observer and read-log owner. All syscall quotes use a restricted read-only view. The three memory Merkle operations use sealed execution capabilities. Core scheduling owns the original move-only `VmDeferral`, including host and metering invariant failures, and `VMError` is structurally split into deterministic `Trap(VmTrap)` and node-local `Deferred(VmDeferral)`. Every host syscall body now receives the sealed execution context. Move the production host, mocks and remaining helpers to their owning crates. Acceleration stays with C7. Core owns the game-partition unit step and its Tides example. The AXT forwarding module has been removed. The proof-coverage inventory tracks the actual leaf producers. |
| C11 | Norito dense layout | Norito/SDKs/Core/governance | The Rust codec and data model implement the [dense layout](norito.md#dense-layout-header-minor-1), which makes transactions about 47.5% smaller; no network selects it. Kotlin, Swift, Python, JS and C# decode and byte-identically re-encode `fixtures/norito_dense/vectors.json` and `fixtures/norito_rpc/transaction_fixtures.dense.json` through their existing codecs with an explicit layout; Python and JS build typed dense transactions through their native extensions. Swift, Kotlin and C# use explicit native bridge exports for typed dense instructions. Java consumers use the Kotlin implementation. A spec amendment the owner approves must let a Kernel definition select the transaction and block layout, with a four-peer test that activates dense and restarts across the activation height. Taira and Minamoto each activate only on the owner's go, once SDK lines that speak dense cover the [client support window](specs/live_runtime_upgrades.md#84-what-clients-are-promised). |
| C12 | Formal verification | IVM/Kotodama/Core/formal | Qualify the [multisig registration successor](specs/runtime_upgrades.md#multisig-registration) on the universal root when SORA Parliament can enact the change. Validate the remaining [instruction findings](formal/lean/findings) on nodes and close confirmed defects through governed definitions. Extend the [conformance vectors](formal/lean/README.md#conformance-vectors), which the numeric asset, NFT, metadata, transfer-control, permission and role instructions pass against their handlers, to the other instruction families, first the remaining ledger operations the verifier uses (account metadata, trigger enablement, role registration, contract permissions, daily limits). Extend the [verifier](specs/kotodama_verification.md)'s bytecode correspondence to calls to another seiyaku (the same calls, arguments and order on both sides), lists in events and `StateMap` values, and the other constructs outside its documented coverage. |

## Services and deployment

| ID | Outcome | Owner | Completion criteria |
| --- | --- | --- | --- |
| P1 | Parliament | Governance/crypto/Torii | [Anonymous on-chain ballots](specs/parliament_private_ballot_design.md): seat-acceptance credentials frozen into a sealed credential list published at seal; signerless, proof-authorized public ballots with nullifiers and a qualified PQ membership proof verified in ordinary execution; public tally and independently verifiable outcome evidence, no ballot custodian; actual small electorates and an independent epoch-seated pause panel; the governance-clock requirements of ballot design section 9 (bounded native-slot progress, casting-clock due work, a finite qualified attempt latency for the SCCP hold rule); ship the anonymous ballot as its own definition family of release additions ([design section 12.3](specs/parliament_private_ballot_design.md#123-shipping-under-the-live-upgrade-foundation)), with timed-OVN/Parliament TLE restricted by the activating change set and deleted once the startup floor passes its last use; atomic policy/confirmation, bounded sortition and governance-attempt retries with no ballot retry, and four-peer replay/rollback; the sealed-list construction under development in the [proof-profile record](specs/parliament_ballot_proof_profile.md), with engineering authorized alongside qualification by design section 12.2: qualify the [implemented standalone construction](specs/parliament_ballot_implementation_goals.md) (final strengthened relations and salted, affine-checked backend), whose vectors, bounded parser campaigns, direct upstream CRT comparison, cold-input/late-invalid measurements and supplementary device evidence are [recorded in B6](docs/validation/parliament_ballot_b6.md); complete final integrated envelope/context and ingress-cost validation, physical-cost calibration and full runtime/workspace certificates beyond the implemented whole-call/byte reservation and conditional source-model arena proof; establish universal compiled allocation/provenance correspondence beyond the 132 matched instrumented traces, 14 controls and conditional ownership/free-routing checks; qualify the separately built borrowed-input entry that moves retrieval outside charged work, retaining the older worker I/O frontier under its original scope; discharge the seven-site target-catalog premises and remaining native/failure/exceptional stack bounds after failure-entry separation, and close native-memory coverage beyond the finite endpoint observations; complete physical x86/ARM and named-baseline qualification (Intel run deferred to the owner), battery/thermal and named-phone cancellation coverage beyond the standalone finish-and-discard tests, plus independent implementation review; obtain independent review of the written conditional [arguments](specs/parliament_ballot_proof_arguments.md) (adaptive relation soundness, authorization, nullifier uniqueness, unlinkability, joint zero knowledge and anonymity, registration origin) and establish or have accepted, with recorded bounds, their unproved premises (credential pseudorandomness with public leakage, selected-context existential uniqueness, frame-collision terms, generator terms and the backend oracle model), so every section 5 gate has a complete written argument; a complete concrete-security ledger and independent attack-cost assessment under the recalibrated contract (proven bound below 1/2 at 2^64 quantum queries, attack cost at least 2^128 gates), whose weakening of the earlier 2^128-query floor the owner's qualification record must restate, together with the weakening of gate 1 from knowledge extraction to soundness; complete schemas, Core integration (the anonymous family's remaining interfaces and the services that drive the implemented reducer, credential registration and World tables, with its [section 8.1](specs/parliament_private_ballot_design.md#81-anonymous-family-lifecycle-scheduling) lifecycle and schedule, and the implemented node ballot board `iroha_parliament_ballot::board`, with every transition, opening and closure only in the positioned block-start pass), Torii/CLI/SDK paths (signerless execution, the isolated submission route, public reads and the Rust SDK and CLI paths are in Core and component-tested; remaining: a governed-activation real-peer harness and the four-peer corridor with mined stamps, the stored proposal, draft routes, wallet composition and the non-Rust SDK paths, the anonymous-evidence verifier and the registered HC812–HC815 gate run), governed timed-OVN retirement and automatable qualification under the owner's 2026-10-18 authorization while retaining all selection and activation obligations; validator and phone measurements on the named baselines and the owner's qualification record before activation; independent proof review/signed API before binding-governance mainnet launch. |
| P13 | Standalone elections | Governance/circuits/SDKs | [Full statement](specs/zk_audit_matrix.md#election-statement-completion): credentials/nullifiers, weight/re-vote, encryption/custody and sound ballot/tally; V1 keys/fixtures and restore/finality. |
| P2 | SoraFS promotion | SoraFS/operators | [Reliability](specs/sorafs/first_release_reliability_goals.md), [V1 goals](specs/sorafs/v1_implementation_goals.md) and [closure](specs/sorafs/v1_closure_ledger.md); software signer, live multi-provider/dual-gateway L1, 17 summaries and authenticated L2. The runtime and deployment owners must choose whether an Inrou validator may also run a provider on a separate store. Gateway and storage owners must review staged-file readback, serving-manifest revalidation and PoR sample coverage before landing the corresponding performance changes. Archive retention still needs a deployment-owned sealed backend. Load/resilience observations are optional diagnostics without a fixed deployment duration. |
| P3 | Governance DAG | DAG/broker | [Two services](specs/sorafs_governance_dag_plan.md), authenticated ingress/signing/CAS, failover/recovery/corruption and five-target SBOM/L1/L2 artifacts. |
| P4 | QUIC/relay/VPN | P2P/SoraNet/Linux | [Handshake](specs/soranet_handshake.md), bounded DATAGRAM/pre-auth/NAT and paid leases; real TUN/pidfd/DNS rollback, hostile peers/rotation/loss, fuzz/review. |
| P5 | Musubi/contracts | Service/Core/Torii/deploy | [Publication](specs/musubi.md): lock/retention, atomic no-follow cache/recovery, memory/soak/four-peer. [Paid Taira workflow](specs/musubi_taira_workflow_goals.md): wallet/funding, immutable code, alias, Applied/readback, quote/video. |
| P6 | DA/Taikai | Spool/publishers/CLI | [Transactional ingest](specs/taikai_ingest_plan.md), intent-before-effects, recovery/quarantine, immutable retry, shared builders, file-backed CAR/atomic summary and path-race/consumer closure. |
| P7 | SCCP | Core/native finality/Torii/contracts/CLI | [Corridors](specs/sccp.md): native finality, clock guards, gated route installation, certificate-id/effect/s0 consumers, contracts, liability/reconciliation and shared fixtures are implemented. The pinned upstream Ethereum BLS corpus is imported and replayed, and original-pool allocation custody is implemented for the penalty, forgery, certified-prefix, BLS and snapshot paths; settlement preflight admits bounded input identifiers and quantities atomically and owns balance results, and canonical transaction policy reads own both decoder controls. Qualify retained native UID binding preparation, attempt rollback credits, shared policy controls, successor parent/genesis sources and atomic World control admission. Extend rollback-credit retention to an attempt's refunds on other threads, such as deferred reclamation, so no rollback can wake its own fresh attempt; shared decoded policy graphs, UID rosters/maps, keys and remaining scratch admission remain open. Complete the internal Parliament E2 State/seal/corpus migration and authenticated shared pass before qualification. Generic S8/H3 custody belongs to Sumeragi ([goals](specs/sumeragi_goals.md)). Qualify the combined candidate; both launch gates return false. External completion requires qualified post-quantum Parliament ballot/shared-pass authority, EIP-2537/Tolk/transcript/X/clock/liability/reconciliation audits, Ethereum/BSC/TON mainnet deployments/value canaries, provider retention/availability and verified parameters for each future light-client fork. Read-only Ethereum/BSC/TON bootstrap/advance captures and offline replay are available; these do not qualify monetary operations. |
| P8 | Inrou | Guest/runtime/deploy | Real Linux/AArch64/KVM escape/resource tests, authenticated bridge and four-replica canary; generated HF storage-only, governed guest compute. |
| P9 | Taira/DPN/BPNG | CLI/daemon/operators | Signed observer join, disposable four-peer convergence/guest tests; current reset/readiness/write/restart, beacon custody and paid physical DPN. BPNG retained-history/catch-up, anchored quorum reads, additive catalog and API22/FE17 commissioning. [Certified Time and Ironwood activation](specs/runtime/taira_time_ironwood_v1.md): validator roll, final signing and consumer decoder releases. [Certified keyed State transition](specs/runtime/taira_keyed_state_v1.md): owner authorization, validator roll, signing of both steps and keyed readers. |
| P10 | Native Torii MCP | Routes/SDK/CLI | One protocol/listener, exact authority/mutation/retry registry, bounded prepare/external signing and scratch simulation; four-peer auth/cache/cancellation. |
| P11 | Governed compute/developer tools | Mochi/Kagami/deploy/Core | [One-command developer experience](specs/kagami_mochi_devex_goals.md): persistent config-free localnet, owner-private Taira attachment and contract deployment; qualify the implemented `data_dir` developer localnet and its `kagami docker` projection in running containers; shared services, [developer localnets separate from Sora network bundles](specs/network_deployment.md), native Windows/macOS/Linux bundles, exact recovery and measured startup. Qualify implemented interrupted-bootstrap authorization recovery and wallet cancellation; qualify automatic custody renewal with owned restart and the distinct-key ingest/activation graph, qualify the implemented native paid pin coordinator, qualify the implemented stock publication-service selection, generated runtime configuration and explicit generated publication API, qualify the implemented Kagami and Mochi publication handoff, qualify the publisher's full signed provider-inventory retention and original TLS selection, then qualify three-provider cold registry publication and dependency resolution with governed admission, normal TLS/DNS, revocation and the complete 64 MiB fetch-process RSS bound; retain signed native releases and reference-host p95 as separate gates. [Mochi](specs/mochi_architecture_plan.md): governed catalog/auth/replay, real IVM metering and Kiso pricing. |
| P12 | Economic Constitution | Economics/oracle/governance | Basket/oracle/intervention/reserve specification, bounded Phoenix/Producer Credit policies and reproducible default/capture/cartel simulations before stability claims. |

Taira qualification preserves signed genesis, native control keys, source/artifact
identity, aggregate deadlines, funding and ambiguous-submit recovery. Require
all-four StateApplied and anchored inclusion; retained-ledger recovery is separate
from fresh genesis. Follow the [reset runbook](specs/runbooks/sumeragi_taira_reset.md)
and [current incident](docs/incidents/2026-09-30-taira-readiness.md), without expired
leases or compatibility decoders. Reuse warm builds/Apple ld locally; qualify
immutable Linux preparation/runtime separately. BPNG infrastructure uses only the
explicitly approved OVH target.

## Candidate sealing and release

| ID | Outcome | Owner | Completion criteria |
| --- | --- | --- | --- |
| R1 | Clean audited candidate | Release/all owners | [Audit closure](docs/audit_closeout_matrix.md), Core/model identity and SoraCloud replay; locked workspace tests/build, strict applicable lint/features, format, wire/ABI and SDK/native matrices; [authenticated reproducible release](specs/release_runbook.md). |
| R2 | Generated API/approvals | Generators/operators | Clean double generation, synchronized manifests/inventory, signed OpenAPI and exact candidate-bound approvals; docs grant no live mutation authority. |
| R3 | Community ownership | Maintainers/public docs | Clear onboarding, repeat subsystem reviewers and official demos/Q&A/recaps; accurate implementation updates and independent release evidence. |

Ordinary signing permits authenticated software custody with runtime-only secrets,
rotation/revocation and recovery. The first production KAGEMUSHA app profile
uses platform enrollment, hardware-backed keys, genuine monetary proofs and
durable software state/replay authority on a stock uncompromised OS. KAGEMUSHA
verification records do not gate integration or use. Ordinary keys confer no
hardware journal or clock guarantee. IVM is the sole VM; Wasm/WASI is prohibited. Sumeragi requires exact
`3f + 1` global committees, exactly `n - f` votes and signed RS16 availability.
Idle chains create no blocks.
