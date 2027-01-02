# Lean models and proofs

This Lake project holds the machine-checked models of SORA Parliament, governed runtime upgrades, Sumeragi consensus, FASTPQ, native AMX, Kotodama verification
and the Iroha Special Instructions. It uses the pinned Lean distribution in `lean-toolchain`, has no external package,
and is never linked into a node, an SDK or a contract.

| Library | Contents |
| --- | --- |
| `Iroha.Core` | Exact quantities, the shared numeric ledger, ledger events, instruction programs, transactions and blocks |
| `Iroha.Isi` | One model per registered instruction (and per variant of a boxed instruction) with its theorems |
| `Kotodama` | Obligation logic, checker soundness, conditional progress, [metered path bounds](Kotodama/FlowBudget.lean) and direct payment accounting |
| `Sumeragi` | Certificate and chain agreement, signed RS16 payload custody and repair, lost-record recovery and conditional consensus progress |
| `Fastpq` | Complete-effect arithmetic, caller-bound bundles, q77 sampling, FRI algebra, conditional soundness and zero-knowledge reductions, and ordinary artifact progress |
| `Amx` | Global decision progress, cross-root settlement agreement, and preservation of decision authority across committee handoffs |
| `ParliamentUpgrade` | Anonymous jury decisions, certified runtime enactment, validator attestations, activation and preservation of registered obligations |
| `Conformance` | Conformance vectors: concrete runs of registered models that the Rust handlers replay |

Build and check:

```sh
(cd formal/lean && lake build)
python3 scripts/formal/isi_catalog.py --check
```

To check the Kotodama meter in isolation, run the following from the
repository root. Each mutation must fail the specified proof. A compiler
startup error, a syntax error or a failure in another theorem does not count.

```sh
cd formal/lean
lake build --wfail Kotodama
lake env leanchecker Kotodama.FlowBudget
lake env leanchecker Kotodama.GuardedWords
lake env leanchecker Kotodama.GuardedFlow
lake env leanchecker Kotodama.LoopBudget
lake env leanchecker Kotodama.LoopProgress
lake env leanchecker Kotodama.CountedBudget
lake env leanchecker Kotodama.ReductionBudget
lake env leanchecker Kotodama.ObserverBudget
lake env leanchecker Kotodama.QueryBudget
lake env leanchecker Kotodama.ArgumentInstall
lake env leanchecker Kotodama.SubscriptionBudget
lake env leanchecker Kotodama.SubscriptionEntry
lake env leanchecker Kotodama.SubscriptionReturn
lake env leanchecker Kotodama.CoreReturn
lake env leanchecker Kotodama.ReturnBudget
lake env leanchecker Kotodama.Dispatch
lake env leanchecker Kotodama.TraceBudget
lake env leanchecker Kotodama.PaymentWindow
lake env leanchecker Kotodama.PaymentWindowCases
lake env leanchecker Kotodama.NativeQueue
lake env leanchecker Kotodama.OracleTrace
lake env leanchecker Kotodama.StateRead.Budget
lake env leanchecker Kotodama.StateRead.AccessLog
lake env leanchecker Kotodama.StateRead
lake env leanchecker Kotodama
lake env python3 -B ../../scripts/formal/kotodama_flow_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_loop_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_counted_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_observer_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_query_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_argument_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_subscription_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_subscription_entry_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_return_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_state_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_dispatch_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_trace_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_oracle_trace_mutations.py
lake env python3 -B ../../scripts/formal/kotodama_payment_window_mutations.py
```

The [two-guard model](Kotodama/GuardedFlow.lean) checks every edge and price
in one emitted image. Checking both successors separately detects removal
of a cheaper path even if the maximum is unchanged. From the repository
root, run `cargo test --locked -p kotodama_toolchain --bin koto terminal_`
to compare the emitted words and suffix prices with the Lean input.
The [loop model](Kotodama/LoopBudget.lean) assumes correct recognition,
single entry and a counter that increases on each completed backedge.
[Counted loops](Kotodama/LoopProgress.lean) track the checked increment
through register copies and charge the shared continuation once, including
after a break. This assumes faithful decoding and preservation of saved
values. [Integer reductions](Kotodama/ReductionBudget.lean) charge the
final guard and bound completed iterations by fresh input or heap bytes
per trapping-mode addition. They assume monotone allocation and local
debit bounds. A normal-return theorem alone cannot establish peak
reservation or trap costs.
[Counted-loop entry](Kotodama/CountedBudget.lean) follows the backward
search over up to 32 decoded words and the caller's direct-edge scan.
The [counted mutation check](../../scripts/formal/kotodama_counted_mutations.py)
projects the reviewed Rust tests into Lean. It rejects changes outside
the projected operands in either Rust file, including test-only edits.
Review those changes and the translation before updating its source digest.
Each in-memory Rust mutation must break its named theorem after translation.
The proof assumes faithful decoding, complete incoming edges, no indirect
entry and adequate reservation bounds. For a decoded increment it derives
the trapping addition setup and traces the saved counter through copies to
the arithmetic reply. A successful addition and counter preservation by
the surrounding operations give a completed transition. The translation
still assumes a faithful split into those operations and one increment.

The [finite trace model](Kotodama/TraceBudget.lean) composes ordinary
debits, reserved dispatch, traps and local refusals. It reconciles a paid row
against the signed ceiling under the direct fee assumptions. If a successful
prefix reaches an unmetered body trap after reserving the remaining gas, the
whole effective budget can be consumed. The model assumes the supplied events
and callback inputs faithfully describe the execution. Its publication bit
does not prove rollback of storage in the ledger.

For [one pending payment](Kotodama/PaymentWindow.lean), `funds_iff` reconciles
the next signed fee limit with prior rejection burns. A successful VM can
still produce artifacts that fail validation or application. In that case
`artifact_rejection` keeps the VM result, rules out business publication
and prices the measured work once if rejection settlement is funded and
the attempt survives. `reserveWrites` checks controller writes in order.
Only the authority's first-use record sits outside the signed work limit.
`reservation_refund` subtracts admitted instruction records from the
remaining VM allowance. `denied_prefix` keeps those charges after a
later write fails. `accepted_receipt` includes all the requested writes
on a published success. [DirectBudget](Kotodama/DirectBudget.lean) separates
this case from a VM trap and from overflow after successful application.
`payment_window` uses a finite sum of fee limits and preserves nonnegative
sender and receiver balances through the deadline. It assumes a checked
driver, ledger and event correspondence, and [conditional service](../../specs/kotodama_liveness.md#finite-retry-funding)
including successful application if reached at the selected opportunity.
A VM trap can also satisfy this application condition. The dispatch path
must separately establish VM success.
The [two-attempt examples](Kotodama/PaymentWindowCases.lean) exercise both
payers after a trap and after a rejected application. The
[mutation check](../../scripts/formal/kotodama_payment_window_mutations.py)
covers both record limits, reservation order, unspent gas, principal, fee
payer, SCALL entry, refund, final limit, application verdict and publication.

The Rust kernel's certificate test copies the pinned Lake project files and
Kotodama sources into a private temporary directory for each invocation.
It builds the proof modules there before checking the exported certificates.
This keeps concurrent formal builds from racing over shared module outputs.

The [native queue proof](Kotodama/NativeQueue.lean) gives the quote and
post-SCALL balance for each formula-18 price shape. Its table has 51
distinct syscall numbers. The Oracle schedule step compares
`lake env lean --run tools/KotodamaNativeQueue.lean` in this directory with
the `oracle-native` lines from the compiled `ivm_group_03` schedule tests
using `--show-output`. It compares rows in ABI order, including the document
register and rate. A missing document pointer supplies zero bytes.
The proof assumes successful TLV inspection, correct canonical metadata
lengths, the stated branch and a faithful instruction meter. The comparison
does not check instruction construction or settlement.

The [ordered Oracle queue proof](Kotodama/OracleTrace.lean) computes the
minimum initial balance for a fixed list of completed calls. Each SCALL
pays five before reserving its quote. Only the measured charge carries into
the cost of the prefix. The proof also accounts for a sequence of ordinary
instruction debits between queues. It projects an ordinary body trap after
a successful prefix and excludes rows for host deferral or a debit above the
quote. For the two mint and enable orders, `restaged_balance` proves the
remaining gas and outcome at every initial balance within the cap, including
traps between the two argument moves. For either underfunded order,
`restaged_rejection` adds work already paid by the successful prefix,
excludes all later events and applies the direct rejection rule. A balance
of 74 before the enable-first body pays for only one move.
For either order, `restaged_return` gives the exact threshold, final
balance and direct fee projection including ordinary return debits.
If the body succeeds but the return runs short, only the affordable
prefix of the return adds work to the rejection rule.
The proof assumes the exact native
prices, callback outcomes, healthy logging and direct fee rules. It does not establish which trace a contract takes.

For batch application, lock opening and asset and recovery controls,
`dynamic_step` separates the opcode, preparation minimum, empty batch
rejection, failed gas preflight and measured refund. Under the same
dispatch assumptions, `dynamic_suffix` makes the refund available to a
continuation and `dynamic_rejection` excludes any later work. These
results assume decoded requests, the exact custody payload length, no
open transfer batch and successful non-gas checks except for emptiness.

`Mixed.success_iff` combines those native queues with formula-18 calls
and ordinary debits in any order on a prescribed finite path. This
includes staged Oracle subscriptions. `subscription_step` derives the
SCALL outcome from the measured instruction list. `subscription_stage`
matches it to the retained queue after successful preparation.
`subscription_error` and `subscription_sticky` connect queue restoration
to the direct rejection rule after any successful prefix. They assume the
reported document or output error and exclude callback unwind. Local
refusals produce no row. The peak
includes each preparation floor, each quote and the net cost of work
already completed. `Mixed.first_failure` and `Mixed.rejection` give the
paid prefix, the first refusal and the projected rejection charge.
`Mixed.receipt` covers the successful direct fee projection. The same
assumptions apply to every call. The proof does not establish ledger
effects or authenticate callback measurements.

The [reserved dispatch model](Kotodama/Dispatch.lean) tracks the internal
gas balance, the output registers saved for privacy and whether a call
completed. A local refusal or a resumed callback unwind has no completed
verdict. The model starts after SCALL admission and assumes correct host
replies, no independent gas movement and reliable cleanup. See the
[dispatch assumptions](../../specs/kotodama_verification.md#reserved-dispatch)
for recorder, logging and privacy failures.

The [subscription proofs](Kotodama/SubscriptionBudget.lean) cover the
Oracle candidate after dispatch checks. They assume the host chooses the
right action, payment and renewal, measures the final JSON lengths and
classifies local refusals correctly. On output failure the host truncates
the appended suffix to its saved length. Only pre-call effects remain
internally and none can enter certified execution artifacts. The model
proves sequence restoration and assumes faithful counter restoration.
Diagnostic draining remains possible for deterministic limit violations. The [entry guard](Kotodama/SubscriptionEntry.lean)
takes a prior output failure as input. It assumes admitted Oracle reserved
dispatch, successful privacy and register-log setup and restoration, no
initial reserve and no other gas movements. It separates insufficient gas
during preparation from a completed trap or local refusal at dispatch and
preserves the specific fault after reservation. Both models exclude unwind
and ledger finality.

The [subscription return proof](Kotodama/SubscriptionReturn.lean)
covers the selected C10 and lifecycle pricing on a normal return. It assumes
the host queues and retains the specified effects, constructs each final
JSON document within its byte limit and reports the measured charge.
The caller must bound the other instructions, frame and continuation.
The result gives no bound on peak funding, traps or panic unwinds.

[Core return prices](Kotodama/CoreReturn.lean) cover 15 more operations.
The [ordered return model](Kotodama/ReturnBudget.lean) combines the
17 operations and characterizes the least starting balance for a supplied
successful trace. Each step checks the post-SCALL minimum, reserves the
remainder and passes the refund to the next step. This assumes correct
branches, effect and byte counts, public outputs, healthy dispatch and
no intervening work. Actual branch choice and ledger settlement remain
separate obligations.

The [state read proofs](Kotodama/StateRead.lean) assume an admitted call,
a stable snapshot, faithful physical merge and visibility, validated frame
lengths and supplied logging and executor decisions. The budget module
separates successful lookup costs from traps that retain the full reserve.
An exact count quote needs a bound on visited keys, even for an empty
result. The access log model requires an initially healthy log. Its exact
natural-number totals require nonoverflow or effective limits below the
counter ceiling. The error routes describe publication under the selected
decisions. They do not establish live settlement or a bound on database time.

The [argument installation proofs](Kotodama/ArgumentInstall.lean) assume
a validated plan, ordered envelopes, an uncaptured root and a functioning
VM meter. They distinguish a failed table debit from a capacity trap after
the debit. Replay the preflight and prepayment fixtures with
`cargo test --locked -p ivm --lib argument_record::tests::`.
The [observer proofs](Kotodama/ObserverBudget.lean) assume the selected
registry prices, a canonical trigger envelope and complete dispatch checks.
A summary needs stable event counts and an unchanged encoded width.
The [query proofs](Kotodama/QueryBudget.lean) take the actual item counts,
metered bytes and publication lengths as inputs. The balance limits require
the specific global asset and quantity encodings. Neither model proves the
Rust implementation, authorization, successful allocation or ledger finality.

## Proof scope

Lean's kernel checks the models and proofs. The Parliament audit permits only
`propext`, `Quot.sound` and `Classical.choice` as transitive axioms.
The ISI catalog records the reviewed Rust items for each instruction. A changed
source digest requires another review. For the Parliament, upgrade and Sumeragi paths
with implementation refinement proofs, the sections below identify the source or
compiler translation, observable behavior and trusted interfaces. Cryptographic
and compiler correctness remain assumptions.

## Validator admission and readiness

The [voting order](Iroha/Isi/VotingUpgrade.lean) links parameter publication to
Global staking. Governance publishes before the selecting epoch E. A candidate
may register a target-suite key through E. An earlier order reserves its election
and preparation through E+1. The proofs assume canonical decoding and an
authenticated schedule. They check network identity, the BLS to ML-DSA transition,
and room for activation at E+2.

The [committee model](Iroha/Isi/Runtime/ParameterCommittee.lean) uses the signed
beacon protocol to select the readiness evidence. A PQ seat needs its exact
owner and must be recorded at least two heights before the boundary. During
the opening block, staking preserves live peer bindings and eligibility at
the original prepared self-bond floor. The [opening examples](Iroha/Isi/Witness/StakingOpening.lean)
exercise both directions of that threshold, a submitted slash and renewal
after a cancelled attempt. Signature and seat proof verification are inputs.

The [registration model](Iroha/Isi/Finance/StakingRegistration.lean) checks
whether new delegation contracts must include a limit or specify commission
alone. [Nomination admission](Iroha/Isi/Finance/StakingFunded.lean) checks the
nominator's consent against the retained contract. The theorem
`admitNomination_retains_contract` shows that a change to the registration
selection alone leaves this check unchanged. The
[staking witnesses](Iroha/Isi/Witness/Staking.lean) cover both registration
rules, the inclusive cap, and pending withdrawals of delegated and self stake.
The models assume canonical metadata decoding, a checked selection and
consistent custody rows. Snapshot validation and Rust refinement remain
separate checks.

## Private settlement capsule padding

The [padding model](Iroha/Isi/Privacy/SettlementPadding.lean) covers the two
governed successor instructions. For each handler, an applied transition
requires the executing height's mask to permit the newly recorded class.
An exact retry preserves the entire state and requires the original class.
A rotation retry also requires the digest of the immediately preceding revision.
Rotation preserves every earlier row, including the replaced revision and
its class. The model checks the selection result and assumes correct
resolution of the selection and mask from authenticated block-start state.
Rollout continuity, restricted policy custody and Rust refinement remain
separate obligations.

The [witnesses](Iroha/Isi/Witness/PrivacySettlementPadding.lean) exercise
exclusion at block 10, rotation out of the excluded class, stale and
substituted instructions, historical rows, failed mask reads and missing selection.

```sh
cd formal/lean
lake build Iroha.Isi.Witness.PrivacySettlementPadding
lake env leanchecker Iroha.Isi.Privacy.SettlementPadding Iroha.Isi.Witness.PrivacySettlementPadding
```

## SoraFS reliability selection

The catalog characterizations describe the original instruction selection.
The additional [pin and capacity model](Iroha/Isi/SorafsPin/Reliability.lean)
covers atomic selection, byte reservations, fee rounding, placement independence,
current admission of every selected provider, count release without orphaning
successors, and independent telemetry.

`selectedTelemetry` follows the root’s committed selection. With the original
bindings, the owner reports capacity. A complete reliability selection requires
an authorized meter distinct from both the provider owner and the completion
signer. A partial or mixed selection fails. `recordTelemetry_ok_iff` relates
the independent checks to the fee ledger and credit update. The report must
cover a window within the declaration term that ends no later than the
consensus epoch. `replay_refused` excludes a second acceptance even if a
different authorized meter submits the report. The
[witnesses](Iroha/Isi/Witness/SorafsPinCapacity.lean) exercise both selections.

The [market model](Iroha/Isi/SorafsMarket/Reliability.lean) checks preservation
of completed assignments, current admission of every provider that gets a new
slot by replacement or recovery, immutable recovery evidence, and the buyer and
provider authorizations required for a single settlement. These are scoped
proofs about accepted transitions. They assume correct runtime selection,
authenticated input, consistent indexes and the stated cross-table checks.
Rust refinement, archive replay, custody implementation and liveness remain
outside these proofs.

```sh
cd formal/lean
lake build Iroha.Isi.SorafsPin.Reliability Iroha.Isi.SorafsMarket.Reliability Iroha.Isi.Witness.SorafsPinCapacity
lake env leanchecker Iroha.Isi.SorafsPin.Reliability Iroha.Isi.SorafsMarket.Reliability Iroha.Isi.Witness.SorafsPinCapacity
```

## SORA Parliament and governed runtime upgrades

For an anonymous SORA Parliament proposal to change the universal root, the deciding juries and the
validators authorize different steps. The jury certificate authorizes scheduling the exact change.
At activation within the frozen window, every current validator must have signed support for the scheduled change.
The root must still execute its predecessor. A cancelled, lapsed or activated change cannot activate again.

| Lean theorem | Property |
| --- | --- |
| `Parliament.reachable_corpus_invariant`, `approval_iff` | Every accepted prefix has one entry per nullifier, ordered positions, and tallies equal to a recount. Approval requires a majority of decisive votes, the sealed-seat turnout quorum and at least three ballots. Emergency Policy approval also requires two-thirds affirmative votes across all sealed seats. |
| `Parliament.finding_quorum_unique`, `certificate_iff` | At most one finding root can attain quorum from distinct seated endorsements. The certificate contains the frozen public findings. An approved Policy margin strictly below five percent of decisive votes requires approval by a fresh Confirmation Jury. |
| `certificate_checks`, `changed_action_refused` | The deciding ballots identify the same network, governance attempt and proposal. Replacing the stored action with another that computes different canonical fingerprints prevents enactment. |
| `Enactment.committed_iff`, `no_replay`, `ReceiptCustody.execution_enters_custody` | A due production certificate can publish its terminal outcome only once, with its receipt. Supersession and semantic failure preserve the subject row. A full custody leaves the effect pending. A reachable block custody has at most 16 receipts, with distinct attempts and strictly ordered positions. |
| `certified_activation`, `certified_publication` | The enacted row retains the certified change and original notice. Staging its successor requires a height inside the frozen support window, both frozen time intervals, the current predecessor and a valid, change-bound attestation from each committee member. A completed block whose last due change is this activation publishes its new descriptors and preserves the contents of previously published definitions. |
| `approved_schedule_completes` | When the due certificate is serviced, the vote, receipt, attestation, native transition and final storage checks suffice to produce both the enactment receipt and the published successor. |
| `Upgrade.History.at_most_one_activation`, `terminal_permanent` | Over arbitrary finite histories of block starts, cancellations, attestations and unrelated changes, activation happens at most once. A terminal row retains its outcome and height. |
| `ParliamentSupport.published_activation_preserves` | When a live production attempt is indexed on a root with its attempts table installed, a completed activation preserves the family tables, G3 result owner and usable transition and credential handlers. |
| `Upgrade.Registered.activation_preserves_registered` | For every live registered obligation in the supplied census, a successful activation retains its captured profiles, required storage and definitions, earlier executability and captured interface bindings in its execution context. |

The positive witness uses a narrow Policy result, a fresh Confirmation approval, an authenticated
deployment-bootstrap purpose and four distinct validator statements. Negative controls exercise a
missing Confirmation, a substituted proposal, an ineligible purpose, an unavailable receipt owner,
a changed head and a missing validator. Separate ISI models cover proposal creation, baseline
Parliament instructions, child-root administrator thresholds and nonces, and permanent retirement.
The SORA Parliament bootstrap schedule has its own one-use certificate and handler in the ISI catalog.
The deployment check for this schedule includes the Taira ledger beginning with `2536`.
For that ledger the certificate predicate assumes the exact chain, decision digest, predecessor,
notice and proposer digest checked by Rust. The other Taira schedules have their own narrower
deployment checks. Neither public genesis contains a candidate testing grant.
An ordinary runtime proposer needs the explicit permission. The bootstrap exception admits only
the operator named by a retained certificate whose exact change and notice match the activated
row at or before the current height (`BootstrapAuthority.proposer_requires_activated_plan`).

The proofs take the frozen policy, authenticated roster and sortition, canonical encoding and hash
functions, signature and ballot-proof verification, and the committed World as inputs. The model
checks identity comparisons, decision arithmetic, receipt admission and state transitions using
those inputs. The release supplies descriptor extraction, ordered transition resolution, its native
checks and final storage support. Registered-obligation coverage assumes a complete live census and
sufficient fuel for the dependency walk. Cryptographic soundness and secrecy, eventual participation
and crash recovery remain separate qualification questions. Deployment authority
and production qualification remain governed by their on-chain and release rules.

### Rust refinement

| Production code | Checked observation |
| --- | --- |
| `ParliamentDecisionRuleV1::decide`, `parliament_quorum_seats_v1` | `BallotRust.rust_decision_exact` and `rust_quorum_refines` cover all ten body variants, four risk tiers, `u16` seat counts, and `u32` vote counts. The result includes the exact error class and narrow-approval flag. The checker compiles the production function bodies and a typed observation wrapper to x86-64 LLVM IR with overflow checks both enabled and disabled. Lean proves the result and the arithmetic side conditions of the translated control flow. |
| Ballot journal and closure construction | `CorpusRust.execute_success_refines` shows that the block handler appends an accepted entry to its own board. `rust_corpus_trace_invariant` preserves nullifier indices, tally counts, and the digest across arbitrarily many accepts and refusals. `CorpusClosure.builder_refines` shows that the actual closure builder records the counts from an independent recount of those entries, their full journal digest, the original attempt, and the jury decision for that tally. `RustRefinement.certificate_approves_journal` connects the stored Policy closure to the certificate and proves that this recount satisfies the approval rule. The proof takes the ballot verifier and the hash functions as inputs. |
| Stored attempt, closure and certificate bindings | `BindingRust.rust_bindings_refine` connects successful Core checks to the proposal fingerprint and the network, content and attempt of every closing jury. `CertificateRust.rust_confirms_refines` and `rust_public_finding_refines` cover fresh draws, exact endorsement counts, ordered distinct assignments and the checked finding root. `BindingRust.tier_refines` connects the recorded count, closing clock, outcome and narrow flag to the compiled jury decision. `CertificateRust.rust_raw_certificate_refines` proves that successful validation of the actual projected seal/payload rows yields the model's certificate, including every required body and the Confirmation decision. The identity provider can return failure. |
| Restored attempts and frozen policy | `RestoredEnactment.restore_checked` derives the original proposal bindings and both juries from Core's validation of the retained certificate. Core compares every field against a rebuild from its ordered results. `RestoreRust.substituted_packet_refused` excludes a different retained packet even if it independently validates. `CertificateHeaderRust.rust_header_checked` checks the attempt identity, retries, expected head and frozen policy. `SealRust.certificate_seals` ties each sealed body to its role, seat target and canonical request, with the request before its pulse and the pulse before its result. |
| Committed snapshot height | `SnapshotHeight.validate_iff` characterizes the height checks on qualifications, generations, bodies, results, rejection, certificate and execution. A future pulse can be booked while its election is pending. Once the draw occurs, the pulse must be at or below the committed height. `SnapshotHeight.world_attempt` proves that both passes over the World table check the same stored attempt under its key and use the snapshot's network when validating its structure. |
| Snapshot rollback | `SnapshotCuts.successful_cuts` proves that a successful snapshot check validates the current World at the committed height, obtains the rollback predecessor within the supplied budget and validates it on the same chain and network at height `h - 1`. At height zero the predecessor check also runs at zero. |
| Universal-root schedule admission | `ScheduleAdmission.native_schedule_refines` checks earlier scheduled changes in effective-height and change-ID order. Successful admission checks the candidate against the resulting selection and descriptors. Refusal to stage or verify a change preserves its error class. |
| G3 result custody and enactment | `ReceiptRefinement.admit_refines` and `elements_after` establish admission on all raw statuses and vector lengths, preservation on error and append of the complete input on success. `G3Rust.apply_refines` covers production authority, due time, comparison of the expected head, schedule/cancel, rollback of the rejected child and publication to the World tables. `available_refines_back` proves every successful model step can run when the host calls succeed. `RustRefinement.published_custody` uses the source-matched receipt program as the handler's admission decision. |
| Block-start activation | `ActivationRust.runRow_refines` covers committed change status, notice, the frozen support window, current committee support, immutable descriptor publication and the resulting selection and event. `completed_block` extends the store projection to an ordered list of rows and a successful final support check. `RustRefinement.activated_certificate` links the row scheduled by the handler to the row consumed at activation and the signed support for the certified successor. `AttestationRust.trace_recorded` carries updates from the actual attestation handler into this theorem. |
| Retained bootstrap authority | `BootstrapRust.creator_refines` checks that a direct, global submission has either the required account or role grant, or the proposer named by the retained and activated plan. `RustRefinement.bootstrap_publication` connects a successful G3 publication to this exact retained plan and both successful identity computations. The proof uses the certificate decoder, canonical encoders and signature verifier as inputs. |
| Permissioned data space administration | `ChildAdminRefinement.raw_authorize_refines` relates certificate verification, nonce consumption and schedule, cancel or administrator rotation to the ISI model in both directions. `cannot_reuse_nonce` excludes replay of a spent certificate even with a new outer signature. Successful verification requires the committed root, the threshold of distinct ordered signers and a spendable nonce. The projection assumes an ordered due index and the native identity, signature and successor checks. |
| Registered obligations | `ObligationRust.activation_preserves_live` derives preservation for every live World record when activation uses the registered-obligation check. The proof covers capture grouping, lookup of captured implementations, reconstruction of the execution context and rejection of a broken binding. It assumes canonical sorted tables, faithful descriptor classification and enough fuel for the finite dependency walk. |
| Constitutional voting | [EconomicRoll](ParliamentUpgrade/EconomicRoll.lean) proves the 24-person minimum, disjoint seat bounds across bodies and retries, the retained population test, whole-roll approval and the seven-day and 90-day boundaries. The [source projection](ParliamentUpgrade/Economics.lean) checks the actual filter, threshold, coverage and retry decisions under authenticated register and board observations. A closed election still requires its own certificate and production qualification. |
| Economic authority | `Economics.authority` and `unavailable` bind G3 admission to the release qualification and original certificate. `receipt_link`, `constitutional_chain` and `independent_draw` cover typed predecessor joins, unchanged text, both elapsed intervals and exclusions before the second draw. `succession` requires prior extinction and a new manager for transfer. `ParliamentSupport.supported_economic_activation` retains the handler for pending motions. |
| Economic proposers | `Iroha.Isi.Governance.Economics.proposer_checked` requires the signer’s own qualifying bond and excludes any economic attempt already due from that signer across all facilities. `no_second_proposal` rules out an immediate second opening even under a fresh ID. `SnapshotHeightRefinement.world_open_proposers` proves the corresponding uniqueness check on restore. |
| Administration consent | `Economics.new_consent` and `pause_cannot_clear_renewal` prevent an amendment, transfer or pause from carrying old funding consent into new work. `replacement`, `unpaid_service_blocks_exit`, `owner_exit` and `refund_destination` check the staged movements, the service hold and the original owner's refund under authenticated signing and atomic application. |
| Plant service | [PlantService](ParliamentUpgrade/PlantService.lean) checks the original signers, evidence, revision, maturity and transition to service or workout. `Economics.plant_review_window` derives a review height strictly between every claim deadline and maturity from the translated reservation and review rules. `original_authority` reserves the first window through that height to the inspector. Both the inspector and original appeal reviewer can certify afterwards through maturity. `plant_calendar` and `certified_plant_waits` use the translated admission, purpose and draw guards. The count projection checks sealed fills, a single filing and the unfiled count at expiry. The [instruction model](Iroha/Isi/Governance/Economics.lean) tracks separate facility and order revisions. `joined_plant` and `joined_reviewer_plant` carry a funded order through each certification path, repayment and fee closure. `final_refund_checked` relates discharge to retained protection. These results assume authenticated observations, complete journal ordering and a unique order per filing. Neither officer's availability nor physical completion follows from the calendar. |
| Paid-cost clearing | `Economics.paid_clearing`, `plant_seal_window`, `auditor_seal` and `reimbursement` check the signed seal, every requested amount, total backing, time to commission a positive plant award, expiry and rounded first-loss protection. Eligible applications and the rank-indexed allocation map are inputs. |
| New productive commitments | `Economics.current_guidance` and `auditor_seal` require a current positive quota for reservation and positive awards. `Iroha.Isi.Governance.Economics.fresh_risk_checked` covers subscription and reservation. `exact_budget` verifies one final floor across all five factors, and `reserve_stop` proves a hard breach yields zero credit. Calendar lookup, four path factors, checked balances, history continuity and the two map walks are input observations. The G3 projection checks the stored budget, brake state, reserve history and dated slot arithmetic. |
| Delayed draws and operator exit | `Economics.delayed_first_issue` bounds the first positive draw with the original carry, regardless of preceding empty quarters. `Iroha.Isi.Governance.Economics.workout_after_due` proves that the original custodian may record overdue principal only after sunset, without cash movements. The instruction examples exercise servicing during a dispute. |
| Restricted execution and unstarted orders | `Iroha.Isi.Governance.Economics.restriction_checked` checks every active restriction on both sides of the selected binding. Under closed admission only a recorded obligation can advance. Completion-only execution admits just its completion steps. `lapsed_settlement` limits external actions to cancellation once an unstarted reservation lapses. `lapsed_refund` requires a successful expiry to discharge all undrawn claims once external holds clear. These statements assume faithful record presence, height, mandate and settlement observations. |
| External settlement review | `review_terms_checked` binds each claim to the original appeal reviewer and the order's review height. `cancellation_checked` preserves titles and ledger balances. A reviewer can sign only when both the finding and cancellation postdate that height. `joined_reserved_cancel` follows a pledged title through cancellation and refund. `compensation_checked` and `joined_compensation_cancel` require independent findings for cancellation and compensation of a pending receipt, in either order. The host authenticates the selected claim and complete evidence history. A live pledge still needs a signer. |
| Origination and fee closure | `Iroha.Isi.Governance.Economics.order_cash_isolated` proves that posting an order preserves custody outside its original mandate, given a bounded reconciled opening balance. The source-derived `ParliamentUpgrade.Economics.origin_isolation` proves the same property for every one of the 16 order balance columns. `origin_identity` checks the identifier bindings and separation of the administration reserve. Outcome counts, row validation and case status depend on authenticated host data and have Rust reconciliation checks. `waiver_checked` requires the original payee, a repaid principal, the exact positive fee and sunset. It closes the order without changing the ledger. |
| Reserved payouts | `Iroha.Isi.Governance.Economics.payout_other`, `collection_supply`, `debt_retained` and `payout_keeps_custody` cover collection by the original owner, unchanged supply and retained balances. The model assumes authentic cash-leg identities and receiver decisions at the original execution. `ParliamentUpgrade.Economics.payout_coverage` checks the segregated reserves. `withheld_order_debit` uses custody net of reserved payouts for order attribution. |
| Financial balances | `Iroha.Isi.Governance.Economics.civic_preserves_financial_balance` proves that a successful civic transfer preserves the financial custody projection used for heads and non-civic receipts. This property covers the projected amount only. The signed journal and the asset ledger still record individual transfers. |
| Facility limits | `Economics.four_limits` proves simultaneous gross issuance, outstanding principal, lifetime release and loss bounds on the same validated book. `funded` proves zero issue, reservation and retirement for subscribed funding. `reservation`, `failed_reservation`, `junior_principal` and `serviced` separate funded junior money from senior risk and cluster exposure. `balanced_producers` checks that group totals include every producer and obey the concentration ceiling. `reservation_pins` and `producer_pinned` prevent a producer from changing groups while principal remains outstanding or undrawn. `serviced` removes each producer and group entry independently at zero. The model assumes distinct map keys and accurate identity disclosures and discharge lookups. `contention` and `loss_exchange` use ordered reservations in one denomination. `ObligationRust.activation_keeps_economic_completion` rejects an upgrade that breaks the observed servicing path. |
| Exact pulse holds | `Iroha.Isi.Governance.EconomicPulse` models the inactive C3 expiry proposal after admission and pulse verification. `expiry_is_final`, `preserves_budget_and_slot`, `exact_result_wins` and `other_still_holds` protect the original attempt, retry budget, available result and other claims. `installed_wait` preserves the current indefinite wait. Lean and the Rust test `pulse_observations_match_lean_boundary_cases` check the same 120 observations in `fixtures/governance/parliament_civic_pulse.tsv`. |
| Economic account retention | The instruction models `Iroha.Isi.Account.EconomicRetention`, `ControllerReplaceCatalog` and `AccountRemovalCatalog` use the authenticated reference counts and bounded due index. Successful removal and replacement exclude retained obligations. Releasing one owner's share preserves another's hold. |

The [civic servicing projection](ParliamentUpgrade/EconomicParticipation.lean) checks the
investigation shortfall, distinct bases for panel votes, a representable permissionless
close after the final inclusive block, exact pay or release of the reserve, fixed refund
destinations, the prohibition on renewing a released pool hold and native pulse alignment.
It checks fee sponsor provenance and recusal against a retained program revision.
Only invited substitutes contribute to the alternate denominator. Suppression of a
small cohort leaves the exact private payment liability in the cash reconciliation.
These results assume authenticated fee admission, immutable revision history,
correct classification of eligible cases, attested evidence, owners and duties.
Its Rust references are source review anchors. The generated G3 translation has separate scope.

The [instruction model](Iroha/Isi/Governance/Economics.lean) proves that release
against a named foreign counterparty requires all three consents and final cover.
This assumes the host authenticates the original commercial terms and signers.
The G3 translation checks positive award and quote windows, preflight lookups,
retained titles and invalidation of guidance after a path change. Global index
contents and correct assembly of independent per-facility histories remain inputs.

The [economic instruction model](Iroha/Isi/Governance/Economics.lean) assumes an exact projection of
the transaction’s current registry in distinct account order, including record owners, bond amounts
and the attempt’s frozen minimum in common units. It checks membership before voting recusals.
The due index and ID lookups must include earlier staged writes. Only nonterminal economic attempts
count. The host supplies identity and policy decoding, fresh attempt IDs, the remaining admission
checks including lineage and capacity, and atomic retention of nominee accounts. A local deferral
does not count as successful admission.

During confirmation, [`Anonymous.confirmationDecision`](Iroha/Isi/Governance/AnonSubmit.lean)
preserves a deferred read as an error. A missing required roll gives no decision. Only a successful
lookup can yield an actual capacity refusal. `retry_requires_history` rules out a successful retry
registration when required history is missing.

The economic projection takes the canonical account roll, checked role disclosures, original board
recovery, exact selection and currency checks, map scans and transaction isolation as inputs. It
assumes collectible, nonoverlapping claims valued in the facility's unit. It does not establish
identity independence, instrument collectibility, empirical policy outcomes or production ballot
qualification. The Rust checks in `parliament_g3_refinement.py` and
`parliament_obligation_refinement.py` regenerate the source projections for this proof.

`RestoredEnactment.restored_schedule_activates` derives the certified proposal for a runtime schedule from its row in the current World after both snapshot cuts pass. Its World key equals the retained certificate's attempt identifier. Every retained request, pulse and result, and every ballot opening, casting clock and closure, falls at or below the committed snapshot height. Scheduling requires an absent head for the canonical subject of that proposal. Given successful enactment and signed activation, the theorem derives admission on the replayed timeline, a fresh schedule row, the exact receipt and support from every current validator for that successor. The restore proof takes the World view and rollback primitive, structural equality on complete Rust values, remaining lifecycle checks, credential and authority services and canonical identity providers as inputs.

`GovernedProgress.restored_schedule_progress` proves the forward direction. Given a certified schedule in the restored World, an authorized and due G3 pass, a vacant subject, sufficient receipt capacity and successful native services, G3 publishes the schedule and appends its exact receipt. When a block inside the support window arrives after both notice periods, valid submissions from every current validator and an installable successor suffice for the Rust row handler to emit the activation event and select that successor. The proof constructs the vote vector from an empty schedule row in any relay order. `AttestationCoverage.covered_relay` accounts for refusals of older support. For each signer, retained evidence has at least the submitted expiry and, on a tie, at least the submitted checkpoint. Starting with earlier votes requires that the signatures of any that could prevail still verify. A journal in which every relay succeeds additionally requires nondecreasing pairs per signer. It assumes the later attestation state still contains the published schedule, the supplied blocks arrive and the validators participate.

Block start reads the current header's height and creation time in milliseconds. A scheduled row inside its window requires the validated Ready slot from the same World transaction. Expired rows still lapse and final release checks still run on idle heights. `BlockStart.ready_uses_committee` rules out using the idle branch for a ready row. `AttestationRust.submission_at` requires signer membership at the transaction's own height. Both callers use the slot's ordered public keys for membership and signature checks. A support statement names its validator and no committee, so a continuing member's statement survives a committee change (`AttestationCoverage.retained_across_rotation`, `rotated_support`) and a departed member's counts for nothing (`absent_validator`). The Rust translation checks exact-height lookup, pending-slot refusal and key projection. The model takes schedule validation, authenticated election results, surrounding block phases and cryptographic operations as observations.

`Worklist.keys` selects the scheduled World rows due by the block height and orders them by effective height, then change-set ID. An applicable row waiting for a current validator’s signature or elapsed notice can wait through its penultimate height. Waiting preserves the store and blocks later rows in the same pass. A blocked row that has reached its deadline lapses without clearing that barrier. Each lapse preserves the incoming store. `GovernedProgress.commits_of_authorized` proves that a ready target appears in the block-start transaction's event journal even when other upgrades share its effective height, provided no earlier row is still waiting. Its descriptors and all earlier descriptors survive later activations in that transaction. The final selection equals the target's successor if no later row activates. The proof assumes that installer callbacks on one row preserve other change-set rows, the catalog loads, and final support and storage checks succeed on the resulting store. Block finality is handled by Sumeragi.

`ActivationRust.activation_checked_ballot_capacity` shows that an activated row passed the ballot installation guard. The model takes the native capacity calculation as an input. A release that supports the successor checks the effective policy on first installation, including the default when no explicit policy exists. The `ballot_capacity_lapse_or_refusal` fixture distinguishes an infeasible policy, which lapses the row, from a local refusal to measure capacity, which stops block start before the row is written.

Block start also stops, without lapsing the row, when the successor does not fit the committed output capacity (`projected_output_support`). The translation folds this refusal and those of the activated branch's three fallible World writes into one observation, `Observations.installs`. `ActivationReadiness.RowReady`, `row_complete` and the progress theorems built on them take it as true, so they assume that the successor fits that capacity. Rust makes the same check before a validator signs support.

The positive fixture exercises a successful schedule and activation. Its controls cover allocation refusal, missing validator support and separate lapses for failed SCCP verifier or accounting checks. Verifier retention applies to every successor. Only a release that supports the successor can assess its SCCP accounting through the local catalog. `sccp_missing_release_stops` demonstrates the final block refusal when the staged selection remains unsupported.

The translation pins the SoraCloud, vault deposit query, private sponsorship, private settlement and SoraFS guards and the activated branch’s replication-index write. The vault deposit query check uses the release catalog, the scheduled change and both selections. The `vault_deposit_lapse` fixture distinguishes a rejected transition, which lapses the row, from missing release support, which stops the block. The projected store covers selection and definitions. Native guard results are observations, and the proof makes no claim about replication-index contents.

The G3 source check follows the change-set, attempt and receipt fields through their typed
`WorldMap` bindings. It matches the deferred map's journal creation, insertion and in-place
publication through the call to the ordinary transaction's `apply`. Journal isolation,
rollback on drop, ordinary transaction semantics and the unopened-slot counter remain
assumptions on normal returns. A separate replay compiles the production G3 publisher against
instrumented callbacks. It checks the call order and original refusal cause, and compares
the resulting World and receipts with Lean for all 64 callback combinations.

`WorklistIdentity.sort_projects` proves that sorting the original fixed-width byte IDs at equal heights gives the same order as sorting their big-endian numeric projections, including IDs with leading zeros. The worklist replay compiles the production filter, projection and tuple sort. It compares every ordered pair of height and change-set ID with Lean for 36 input tables, including equal heights, terminal rows and the maximum `u64` height.

The source checkers match complete production methods through Rust's tokenizer and translate
their control flow or render the program interpreted in Lean. CI rebuilds these inputs from the
checkout before accepting the proofs. The trusted translation includes the LLVM instruction
decoder, the source-to-Lean rules, the scalar and collection representations, and the semantics
assigned to library calls. The model treats canonical encoding, hashes, signatures, sortition,
release-specific native validation, the supplied World view and transactional storage primitives
as interfaces. The block proof starts with the unique-keyed World table and uses the callback
observations on each evolving store. Refusal to allocate or admit storage can
leave the operation pending. Kernel checking establishes the projected protocol behavior under
these interfaces. Full node execution, including cryptographic and physical storage internals,
remains outside this refinement.

Run from the repository root with the pinned toolchain.

```sh
(cd formal/lean && lake build ParliamentUpgrade && lake env leanchecker ParliamentUpgrade)
(cd formal/lean && lake env lean --run tools/ParliamentUpgradeVectors.lean --check)
(cd formal/lean && lake build --wfail UpgradeRehearsal && lake env leanchecker UpgradeRehearsal)
python3 -B scripts/formal/parliament_upgrade_contract.py --check
python3 -B scripts/formal/parliament_rust_refinement.py --check
pytest -q pytests/scripts/parliament_*_test.py
cargo test --locked -p iroha_data_model --test iroha_data_model_group_01 parliament_upgrade_formal::
cargo test --locked -p iroha_core --lib -- governance::parliament_anonymous::world_pass::runtime_upgrade:: \
  governance::parliament_anonymous::tests::restore_height_ governance::parliament_anonymous::tests::a_restored_state_ \
  state::deserialize::parliament_anonymous_restore_tests::a_corrupted_predecessor_cut_refuses_the_restore \
  state::deserialize::parliament_anonymous_restore_tests::restore_refuses_malformed_or_uninstalled_runtime_receipts
cargo test --locked -p iroha_core --lib -- runtime::change_set::tests::activation_needs_every_validator_and_the_notice \
  runtime::change_set::tests::block_start_activates_a_supported_change_set_at_its_height \
  runtime::change_set::tests::block_start_lapses_a_change_set_without_every_validator \
  runtime::change_set::tests::block_start_stops_a_release_that_cannot_execute_the_successor \
  runtime::change_set::tests::block_start_stops_a_release_that_cannot_install_the_successor_storage
```

The library root checks the transitive axiom dependencies of its theorems. The source manifest
pins the reviewed Rust items. Recheck the model against changed items before recording their
digests with `--refresh`. The native replay checks 147 results against Lean, covering 96 jury decisions,
14 signed-committee cases, nine frozen-notice cases and 28 stateful receipt admissions.
It compares the full retained custody after each receipt, including refusals. These finite comparisons complement the all-input theorems about the model.

## Sumeragi safety and liveness

Run the proof build and source checks from the repository root.

```sh
(cd formal/lean && lake build Sumeragi && lake env leanchecker Sumeragi)
python3 scripts/formal/sumeragi_contract.py --check
python3 scripts/formal/sumeragi_replay.py
python3 scripts/formal/sumeragi_driver_refinement.py --check
python3 scripts/formal/sumeragi_driver_replay.py
python3 scripts/formal/sumeragi_signing_refinement.py --check
python3 scripts/formal/sumeragi_arithmetic_ir.py --check
python3 scripts/formal/sumeragi_timeout_refinement.py --check
(cd formal/lean && lake env lean --run tools/SumeragiConformance.lean --check)
cargo test --locked -p iroha_sumeragi --features sim --test lean_conformance
pytest -q pytests/scripts/sumeragi_contract_test.py pytests/scripts/sumeragi_replay_test.py \
  pytests/scripts/sumeragi_arithmetic_ir_test.py pytests/scripts/sumeragi_pacemaker_ir_test.py \
  pytests/scripts/sumeragi_signing_refinement_test.py pytests/scripts/sumeragi_timeout_refinement_test.py \
  pytests/scripts/sumeragi_driver_refinement_test.py pytests/scripts/sumeragi_driver_replay_test.py
```

| Theorem | Result |
| --- | --- |
| `preparedAfterCommit`, `agreement` | A positive-view Prepare binds the preceding TC high unless a second verified TC permits a fresh proposal. Induction at both high views proves that every PrepareQC at or above a CommitQC's view certifies the same block hash and result. Any two CommitQCs in the same context agree, in either arrival order. |
| `honestAgreement`, `HonestRules.honestMember` | Two CommitQCs known only from their honest members agree under the signing rules stated for honest members (`HonestMemberRules`). For a learned PrepareQC, the preceding TC and any exclusion TC, only honest members must have recorded the corresponding events. The bound on the TC's highest reported view holds over every signer, as `verify_tc_inner` and `max_hq` check it. `HonestRules` implies these rules. The proof gives the faulty keys every event and reuses `agreement`. |
| `VoteOrigin.Witness.separates`, `RouteOrigin.Witness.separates` | Take a verifier that accepts every valid signature and a faulty key that signs two values. The idealised premise that every accepted signature was logged fails for every recorded log. The honest-key origin premise holds, and the two certificates agree. |
| `HybridOrigin.routeOrigin_of_pq`, `HybridOrigin.Witness.separates` | A certificate that carries a BLS aggregate and one ML-DSA signature per signer in signer order meets the aggregate origin premise when ML-DSA meets the individual one, whatever the BLS half accepts. In the witness, the BLS half is a complete forger and the receiver reaches a forged certificate of an honest key over a value that key never signed. The BLS premise fails, the ML-DSA premise holds, and two checked hybrid CommitQCs over keys 0, 1, 2 and 1, 2, 3 are authenticated and agree. |
| `BodyRetention.committedRetained`, `committedHeldByQuorum`, `liveCommittedHolder`, `releaseNeedsHigherLock` | At an unapplied height, every honest commit-view Prepare signer with a verified durable lock and a signing-view bound covering its vote is ineligible for the lock-superseded release (§7.4 body durability). Under the availability model's `PrepareGate`, any live quorum contains such an honest signer that durably held the body at signature exposure. Applying the result after restart requires the same view bound at the new decision. Continued retrieval depends on intact storage and available service. |
| `TimeoutExclusion.freshExcludesCommit`, `ExclusionTrace.timeoutRules`, `needsOverride` | If the preceding TC names a high at view `u`, an authenticated TC between `u` and the preceding view inclusive, with no high or a different block hash, excludes any commit through that preceding view. Both certificates belong to the same instance, epoch, height and committee. The four-member trace requires an override at view two. Its empty-high TC at view zero supplies the witness without additional votes. |
| `TimeoutExclusion.Record.beforePressure`, `driverRelease`, `clearPrefix`, `committedRetained` | Given the pressure threshold for this height, a verified durable TC and 64-bit bounds, filtering signing views covered by the TC before the lock test is equivalent to the two release branches. Before the threshold only the lock rule applies. Once reached, all unpinned bodies with known signing bounds through the TC are reclaimable. Unknown views stay protected. With tracking and checked locks, honest commit-view Prepare signers retain the committed body at that decision. |
| `TimeoutExclusion.Pair.afterInsertions`, `Pair.relay`, `recover`, `progress` | Two retained TCs preserve coverage for all blocks under arbitrary insertion and delivery order. A delayed high has a protected signer, an override, or a responder with a higher lock. Progress requires one synchronized eligible turn, a high covering the responders' locks when present, evidence delivery, service of retained bodies, work that fits after reclamation and the existing timing and voting hypotheses of `Liveness.Run`. This result does not prove convergence to that turn, file durability or the native implementation. |
| `Durability.historyFollows`, `Durability.visibleHasSource` | Every reachable history of the persist-before-send model satisfies the honest voting guards. Each visible signature traces to its original durable reservation, including across retransmission and intact restart. |
| `Chain.prefixAgreement`, `Chain.commitValidity` | Ledgers from one anchor agree through their common length, including when the agreed prefix selects new validators. Every commit has a nonempty hash-bound payload, extends its agreed parent, carries the deterministic execution result and traces back to a proposal signed by its origin leader. |
| `ChainGrowth.reachesHeight`, `ChainGrowth.reachesBy`, `ChainGrowth.agreesWithLedger` | For any finite stretch of serviced heights, every current online member installs each certified block. The agreed prefix selects each next committee. With height bound `B` and handoff bound `H`, `k ≥ 1` blocks settle within `k × B + (k − 1) × H` from readiness. Other certified ledgers agree throughout their common prefix. |
| `Recovery.priorSigningBound` | After an honest key loses its record and completes the fresh probe at tip `t`, every earlier signing height is at most `t + 2`. The proof includes responders who also lost their records. |
| `Synchronization.catchUpToView`, `Synchronization.noPrematureJoin` | A retained TC or PrepareQC advertised by a live holder brings peers to at least its target view or a commit. An honest timeout triggered by a join traces back to an honest deadline or fault indication. |
| `Liveness.height_progress`, `boundedFinality` | Starting at a fresh synchronized view, one exact live quorum can complete both voting phases after timers become long enough. With work at each eligible leader, at most `f` more failed views precede an eligible turn. Every modeled honest running member commits the same value by the derived deadline. |
| `Bootstrap.firstFresh`, `boundedFinalityFromCut` | Begin at one height with different local views at a finite post-GST cut. Timeout collection, retained certificates and bounded Status delivery force either a decision or a first entry beyond the initial frontier. The timed voting rules then give common finality. |
| `Liveness.sparse_height_progress` | If one non-demoted live leader retains admissible work, it obtains a turn within one full rotation once timers suffice. |
| `Demotion.evidence_iff`, `honest_of_rejected`, `used_of_faulty`, `demoted_append_rejected`, `demoted_of_rejected` | A committed header is demotion evidence exactly when its skipped leaders could all be faulty (at most `f` distinct members). A rejected header names an honest member; when only faulty leaders are skipped every header is used; rejected headers (an all-honest idle period) never demote or displace anyone. Work arriving within the first `f` views of an idle height is indistinguishable from a crash of those leaders in committed data and is still demoted. |

`PqBeacon.openingAgreement`, `frozenAgreement` and `eventualRecovery` concern the
[cross-point beacon](../../docs/source/sumeragi_pq_beacon.md#limits-of-the-evidence) for one frozen
committee and parent. The source contract pins the reviewed Rust items. The following premises are
not derived from them:

| Assumption | Meaning |
| --- | --- |
| `Interpolation` | Rows have degree at most `f`. Interpolation from `f + 1` distinct nonzero seat points exists, is unique and commutes with fixed Lagrange weights at zero. |
| `Table.binding` | At most one value opens a committed cell. |
| `Authenticated` | Every dealer in the frozen set signed its table, and every listed incumbent signed a receipt for that exact table. |
| `custody`, `delivery` of `eventualRecovery` | An honest receipt implies a checked stored row. Every such row eventually arrives and stays available. |

Secrecy, unpredictability, erasure and the hardness behind the commitments are outside the model.

`sumeragi_contract.py` compares Rust only with the models in its `MODELS` table, whose Rust digests
are in `sumeragi_anchors.json`. The table lists 116 of the 330 modules under `Sumeragi/`. Lean checks
the proofs of all of them, because the imports of `Sumeragi.lean` reach every module. The table
`UNREGISTERED` in the same script gives the reason for each of the other 214, and `--check` fails if a
module is in neither table or in both, or if an entry has no file.

| Reason | Modules | Meaning |
| --- | --- | --- |
| compared by `sumeragi_driver_refinement.py` | 30 | The script matches Rust text in the module with the source tree. See [quoted and rendered rules](#quoted-and-rendered-rules) for what a match shows. |
| compared by `sumeragi_signing_refinement.py` | 3 | The same, for the signing decisions. |
| compared by `sumeragi_timeout_refinement.py` | 3 | The same, for the timeout table and deadlines. |
| generated program | 45 | A translator writes the file from compiler output, and its `--check` compares the two. |
| witness or fixture | 42 | Closed instances, controls, readers of replay transcripts and the axiom audit. |
| composition of registered modules | 13 | Every statement is about definitions of registered, compared or generated modules. |
| design only | 5 | `Exclusion`, `ExclusionFormation`, `ExclusionRecovery` and `ExclusionTrace` model a separate quorum statement, distinct from the two ordinary TCs in `TimeoutExclusion`. `RetentionLowerBound` bounds retention when every later timeout high must be honored without an override. |
| rule without its own Rust pin | 73 | The module defines, interprets or assumes a Rust rule, and **no script compares that rule with Rust**. |

The 73 modules of the last kind are proved in Lean, and nothing more. If the Rust code that such a
module describes changes, no check reports it, unless a registered model or another checker pins the
same item. `DriverFileWorker` (the record branch of `persist::perform`), `CertifiedStore` (storing a
locally certified block through Kura), `ApplyHeader` (the block header preimage and its hash) and
`NoritoChecksum` (CRC-64/XZ) are examples. Compare such a module with the current code
before you rely on it. The kind also covers the interpreters that give the generated instruction
tokens their meaning (such as `DispatchSemantics` and `InputMachine`), the `ProfileSites` verdicts,
whose hypotheses state Rust facts, and every module whose kind was in doubt.

All names above are under `Sumeragi`. Safety permits arbitrary message ordering and delay.
The signing model counts genuine original signatures under the authenticated committee,
uses exact `q = n − f` signer sets, and requires honest keys to preserve their effective
record or abstain. Hash binding, signature authentication, deterministic application
execution and persist-before-effect ordering are interfaces to the protocol theorem. The
[node driver proofs](#reducer-and-node-driver-persistence) discharge the ordering obligation
for the modeled Prepare, Commit and Timeout publication paths at a fixed height.
Heights, views and times range over naturals within the implementation's representable range.

The progress proofs require an exact live signing quorum, admissible work at the specified
turns, and bounds for payload acquisition, execution, persistence, timer service, vote
delivery and Status processing. From different local views, the cut also requires monotone
view floors while the height is undecided, live custody of certified view evidence, and a
frontier covering pre-cut evidence and fences. A fresh entry must give the live voters
enough overlap to execute and exchange both phases before their individual deadlines.
`Pacemaker.timedWindow` checks when the integer timeout table reaches each voter's cap.
The bound ends at consensus installation of the height. Execution of a lagging node's
backlog, durable application, and establishing the timing and custody premises across
concrete driver restarts remain separate obligations.

Across heights, the progress theorem requires a serviced fresh view at each reached
prefix and a finite handoff to the next committee whenever another block is requested.
Handoff includes making the applied configuration and parent available to the next
live quorum. Each height has its own budget and running members. The last installation
requires no further work. A configured bound on one view alone supplies no bound
on application, committee handoff, or submission of future work.

The target instantiates the proofs on four-validator executions with one silent key and
audits transitive theorem axioms. The source checker pins the Rust items reviewed for each
protocol rule. After a pin changes, review its model and assumptions, update the proof as
needed, then run `python3 scripts/formal/sumeragi_contract.py --refresh`. Full Core and driver refinement and whole-node timing remain open. [Protocol specification](../../specs/sumeragi.md#126-verification-discipline)

### Rust rule correspondence

The two-TC agreement theorem uses `HonestRules.justified` and its honest-member
form. `VerifierContracts.exclusion_sound` derives the override from two sound
TCs and the projected view and block comparisons. `exclusion_justified` supplies
those TCs from two ordinary compiled verifier calls using the same settings.
The received-proposal projection checks both verifier calls. A leader rechecks
the actual alternate at reservation. The high-following and exclusion paths
have separate proofs. The translated comparisons, verified heads in a common
history, cache observations and exact attachment handoff remain explicit.
The retention proof assumes authenticated durable records and ordered writes.
It does not prove that the network delivers a missing witness on time.

`python3 -B scripts/formal/sumeragi_reducer_refinement.py --check` compiles the
production `iroha_sumeragi` library and regenerates Lean programs from the
pinned compiler's mid-level intermediate representation (MIR). Both library
gates use the default features and dev profile, with overflow checks and
debug assertions enabled.

| Rust path | What Lean checks |
| --- | --- |
| `Core::handle` and `commit_height` | Every event's clock update, halt check, handler arguments and final action-vector take. An eligible CommitQC reaches installation with the original certificate. The cached verifier is called on the routes that require it. See `CompiledDispatch.handle_eq`, `terminalReturn`, `finish_eq` and `CompiledCommitHeight.install`. |
| `install_commit` and `signer_keys` | The new tip retains the old value and QC, carries the matching execution result or pending request, and appends the original QC behind older entries. A missing body triggers a call to `want`. For the projected committee and bitmap, the requested sources are the set bits in committee order. Exact quorum size follows for a verified certificate. See `CompiledInstall.runWith_eq_install` and `CompiledSignerKeys.certified`. |
| `flush_pending_apply`, `on_body` and `put_body` | A ready prefix emits the original bodies and QCs in order. The first missing or inconsistent entry stays at the front. Delayed admission requires the requested height, both allocation pools, the instance and the active configuration. The compiled path returns the original hash, preserves the first body owner and flushes the same pending FIFO. See `CompiledFlush.refines`, `CompiledWanted.key_eq` and `CompiledCycle.lateDelivery`. |
| `applied_config_updates` and `pacemaker::validate_height` | The validation loop checks candidate slots in order and returns the original vector on success. For each ready slot it runs the compiled chain-parameter, transport-budget and availability-layout checks at the maximum budget. Parameter and layout identities must encode the native values. Pending slots skip this call. The candidate planner still uses its epoch membership, authority equality, succession and full-slot equality contracts. See `CompiledValidateHeight.run_eq`, `fields_encode`, `planRun` and `CompiledPlan.candidate_eq`. |
| `on_block_applied` | The watermark can advance only by one, for the committed tip or parent with the matching header height and hash. Repeated notices cannot advance it again. The planner's successful update vector is installed in order and pruned at the saturating tip floor. The post-anchoring dispatch checks the live configuration before requesting late height entry. See `CompiledApplied.firstWrite_iff`, `stale`, `CompiledWindow.consume_eq` and `CompiledResume.enter_iff`. |
| `enter_height`, `select_keys` and `take_restore` | The ready-slot entry tests epoch membership and predecessor application. On a normal late entry it writes the new height, view zero and configuration before restore. A successful BlockApplied callback supplies the height assertion bound. The target committee must fit the checked cache allocation. See `CompiledEnter.outcome_eq` and `callback_eq`. |
| `prune_probe`, `select_signer` and `restore_round` | The compiled selection, consistency scan and selected-record take determine the next call. The fresh receiver proof preserves the instance and identifies its updated topology, stage, key and awaiting projections. A matching signing record reinstates its lock and advances the view at the restore checkpoint. Subsequent descendant calls can alter the receiver and append actions in the order of `restoreOps`. See `CompiledEnter.select_eq`, `receiver`, `restore_effects` and `receiver_restored`. |
| `Core::restore`, `read_record`, `RestartPlan::classify` and `restore_round`'s restoration writes | A corrupt or R5-inconsistent record halts the Core with no signing-state write and no height entry. Otherwise every local key's abstention floor, anchoring flag and restore record are the compiled classification of its record against the tip after any R5 recommit (R2, R3, R4, R6), and `enter_height(t + 1, true)` runs once, last. `restore_round` installs the record, its lock and timeout fence, and the recorded own Prepare only when its signature is retained; all of this precedes the first post-restart signing call. The restored state matches the durable prefix of the pre-crash history, so every post-restart trace extends one following history. The raw stream with unacknowledged reservations does not match, so for a restarted key the signing rule is read over the durable history. The restored lock was learned before the crash and is verified at restart. Persist-before-send and the record handed to `Core::new` are driver and store premises (`DriverInterface`); the driver is not compiled. See `CompiledRestore.classified`, `halt_only`, `enter_last`, `RestartSigning.restore_from_entry`, `crossCrash`, `Raw.raw_entry_fails`, `restoredLockHonest` and `RestartSigningWitness.restartInstance`. |
| `SafetyRecord::check_consistency`, `decode`'s tail, and the producers of a restored record | `CompiledRecordCheck.checkConsistency_ok_iff` characterizes the key and signature checks, parent CommitQC, lock, timeout and round certificates. The timeout's QC cannot exceed its view. The latest, alternate, justification and exclusion TCs must match the record's height, instance and epoch. An alternate may be older than the latest high QC, but it must disagree with that high and be no newer than its TC. A recorded proposal at view zero has neither attachment. At a later view it follows the preceding TC's high when present, unless it proposes a different block with a covering exclusion. See `RestoredRecordRulesWitness.excluded4_ok`, `oldExclusion_rejected` and `finding2_inconsistent`. The key, certificate format, envelope and signature checks remain observations. The translator inventories the callers and writers that supply `LocalKey.restore`. See `decode_ok`, `restoreDecode_consistent`, `restore_setRestore` and `takeRestore_slots`. |
| `record_round_certificates_verify`, `record_matches_tip` and resending a restored proposal | A decoded record that passes the tip check supplies the carried QC, lock shape, latest TC, alternate and original proposal attachments. The round verifier repeats the consistency check and verifies the round certificates. Each certificate needs its own `QcBridge` or `TcBridge` observation, even when two TCs share height and view. The resend assumes the read still refers to the restored record. The MIR template checks that `send_proposal` receives `recorded.exclusion`. The Lean read projection omits that field, so the signed attachment handoff remains an observation. `CAccepted.resendRestored` follows the original high in the absence of an exclusion. `CAccepted.restoredFresh` uses the original signed exclusion independently of the current alternate. See `RestoredRecordRules.recordCarried`, `restoredStep`, `restoredLockSound`, `restoredHighTcWrite`, `restoredAlternate`, `resendRecorded_rule`, `restoredExclusion` and `CompiledRules.CAccepted.accepted`. |
| `on_vote`, `pool_insert` and `try_form_qc` | A receiver that starts from an empty pool and processes the delivered votes forms a certificate from exactly a quorum of shares. The signer bitmap sets exactly those members' bits with correct padding, and the shares are aggregated in signer order. A receiver that does not sign keeps its vote custody through the compiled stage raise. When the receiver signs while the certificate forms (the stage raise can run `try_prepare` and `try_commit`), this interface does not apply; the next row covers it. See `CompiledPool.stableFormation`, `tryFormExact`, `formedBytes`, `raiseCustody` and `Witness.successorCounterexample`. |
| Callers of `commit_height` and `install_commit` | The translator collects every function on a call chain from `Core::handle` or `Core::new` to `commit_height` or `install_commit`, accepting only direct calls from `Core` methods, and records the `via` and the QC argument at each of the eight call sites. That table's completeness is a check on the MIR, not a Lean theorem. Each site is a route of `RouteInstall.Route` or one of the local formation entries (own cast, retry, restored share) that `CompiledFormationRoutes.LocalRoute` covers. The compiled `on_qc`, sync loop and restart recommit paths, with the compiled `commit_height`, give the hypotheses of the matching route constructor. The verifier's verdict, the certificate-cache history for these routes and the restart candidate are derived in the next row, which lists what remains assumed. See `CompiledIntake.complete`, `formation_entries`, `wire`, `buffered`, `restored`, `route` and `Witness.wireSyncAgreement`. |
| Writers of `cert_cache`, and the verifier behind the compiled intakes | The translator requires the certificate cache translator's site inventory. It then checks: every reference to a cache writer (`verify_qc_cached`, `verify_tc_cached`, `cache_cert_qc`, `try_form_qc`, `try_form_tc`, `restore_round`, `enter_height`) is a direct call from a reviewed caller; `enter_height`'s reset lies on every path to `restore_round`; the templates of `Core::config` and `Core::verifier`; and no statement writes a whole `Core`. The compiled `verify_qc_cached` over the compiled `verify_qc` is `Validator.cached` of the projected `Core` reads and cache, and a miss that returned true ran the aggregate verification. The sync and restore verifier calls are `RouteCertificate.verify`. After the reset, every compiled insertion keeps a cache history: verified QCs are `checked` or `outside`, TC digests are `timeout`, a fresh high PrepareQC is verified by `verify_tc`, and `restore_round` caches only certificates that `record_matches_tip` verified at this start, so a later cache hit never installs a certificate this node has not verified since it started. QCs formed from own, retried or restored shares have no `VoteOrigin.Formation`; the extended history `CacheHistory'` covers them, and the restated intakes (`Intake'`) still use the unextended one. `recommit_candidate` over the compiled record scan gives the restore `candidate`. What remains assumed: the digest bindings, the committee schedule, the reached aggregate calls and the projections of the values read; that the cache changes between resets only by the modelled run is the two translators' inventories, not a Lean theorem. See `CompiledIntakeCache.verdict`, `seen`, `trust`, `admits_tc`, `restore_verified`, `candidate_eq`, `route'`, `agreement'` and `CompiledIntakeCacheWitness.agree`. |
| `cast_vote`, `retry_certificates` and `restore_round` | A certificate the node forms when its own share completes the quorum, on a retry after an aggregation refusal, or from a restored Prepare is formed from exactly a quorum of distinct shares, each verified by this receiver or signed by this node's key. An own share counts by its signing event, not by the verifier. The certificate is therefore honestly certified and agrees with every other formed or installed CommitQC. The stage raise may sign, form and enter the next height; it is modelled as a chain of writes that keeps custody at the formation height. That the compiled `try_prepare` and `try_commit` bodies form such a chain is a premise. A refused aggregation leaves the pool unchanged. A restored share counts under the restart obligation `RestoredSignature`. See `FormationReentry.Formation.certified`, `commitAgreement`, `Formation.ofOrigin`, `CompiledFormation.ownFormation`, `retryFormation`, `restoredFormation`, `Witness.nestedOwnCommit` and `CompiledFormationRoutes.mixedAgreement`. |
| `on_vote`'s verification and the node's own shares at a local formation | A share that the compiled `on_vote` passes to `pool_insert` is at `Core.height`, valid for the receiver's configuration, and its verification ran: the translator reads the guards on the path to the `verify_vote` call and to the insert, and fails on any other path. The node's own share counts by its signing event: under the signing log derived from the histories, the vote `record_vote` returns is logged once the key's history has its event, which the run proves (the stretch's own event for a new Prepare reservation or a Commit, an earlier release otherwise), with the signature observed at that index. Only the returned signature matters: the signer's answer to a question `record_vote` does not ask is not constrained. A Prepare cache hit reuses the signature the record retains; that it is the signature of the reservation's event is a premise. `FormationReentry`'s own step still asks every retained signature to be logged for the call's fields, which no honest log satisfies at a Commit cast whose record holds the matching Prepare reservation (`retained_commit_refuted`). A four-validator receiver forms a PrepareQC from its own share and two verified shares, and the certificate is sound. See `CompiledOnVote.remote`, `VotePoolShares.logged_of_event`, `recordVote_trim`, `released_event`, `FormationReentry.Step.own'`, `Step.ownPrepare'`, `Step.remote'`, `CompiledRules.FormedQc.ofCompiled`, `VotePoolSharesWitness.sound` and `VotePoolShares.retained_commit_refuted`. |
| `try_prepare`, `try_commit`, `sign_timeout`, `record_vote` and `build_timeout` | For one key at one height, a fresh Prepare signature, a Commit signature on the current lock and a fresh Timeout signature each satisfy the honest signing guards and update the safety record as the signer model does. The record snapshot is queued for persistence before the vote is routed or pooled. A chain of such calls extends an honest signing history. Each step assumes that the safety record at the call matches the history so far. A Timeout retry sends the lock report it reserved, even when the lock has changed since. `record_vote` alone does not check the lock for a Commit; its caller `try_commit` does. The whole-trace and restart rows below extend this. See `CompiledSigning.follows`, `originalStep`, `timeoutRetry_changedLock` and `uncheckedCommit_counterexample`. |
| Signer writes reachable from `Core::handle` before the next `enter_height` | For one key at one height, any finite sequence of the compiled writes to the signing state extends an honest signing history: `try_prepare`, `try_commit`, `sign_timeout`, the lock store in `on_qc`, `persist`, the proposal writes and `advance_to`. The start state must match the history so far; a fresh height entry with a clean record does. An event sits where its reservation is written. A cached retry, a retry through a Timeout reservation and a first signature after a refusal add no event. Every vote or timeout handed to `route` or `broadcast` has an event with the same view, value and reported lock at or before its release. The lock store only raises the lock. The translator computes the call graph of `Core::handle` and fails unless every function that writes the tracked state is one of the modelled eight; that frame is checked on the MIR and is not a Lean theorem. Two Core invariants are premises in this row and derived in the next: the lock view does not exceed a fresh Timeout's view, and a resent message is the round's stored copy. See `CompiledSigningTrace.follows`, `released_seen`, `locked`, `store_observation` and `Instance.fourValidators`. |
| Writers of `Core.view`, `high_pqc` and `awaiting`; the six `sign_timeout` call sites; `raise_stage`, `retransmit_tick` and `rebroadcast` | `high_pqc.view ≤ Core.view` holds after a compiled fresh height entry and is kept by every step that changes the view or the lock, and every `sign_timeout` call site passes a view at least the current one, so the whole-trace signing theorem needs no bound premise on a Timeout. After a compiled fresh entry with no restored record due, the signing state is the clean one the trace theorem starts from. Every vote that `raise_stage` or `retransmit_tick` routes and every Timeout that `rebroadcast` sends is the copy stored in `Core.mine`. The translators fail closed on an unlisted writer, call site or caller, and check on the MIR that no `sign_timeout` can run between `on_qc`'s lock store and the advance that follows it. Two premises remain on the timeout-certificate route: the attached certificate's view does not exceed the certificate's (the verifier contract of the rows below) and `tc.view + 1 < 2^64`. `VStep.verifiedTc` needs the second: `tc_overflow` shows that a lock step at view `u64::MAX` without an advance breaks the invariant. The compiled `on_verified_tc` drops a certificate of view `u64::MAX` before any effect (spec `6.7 rule 1): it stores no `high_tc` and runs no lock step, so a compiled call is a `VStep` without the premise (`CompiledVerifiedTc.effects_overflow`, `TcOverflow.compiled_noRaise`, `compiled_vstep_any`, `TcOverflowWitness.dropped_vstep`; `python3 -B scripts/formal/sumeragi_verified_tc_mir.py --check`). The whole-trace theorems below still state it as a premise. The restored entry is the next row's. See `CompiledViewInvariant.site_ge`, `timeout_bounded`, `project`, `follows'`, `fresh_follows`, `SigningTraceEntry.entry_matches`, `CompiledResend.raise_held`, `retransmit_held`, `rebroadcast_held` and `SigningTraceInvariantsWitness.fourValidators`. |
| `restore_round`'s view write, `record_vote` re-sign and `build_timeout` rebuild | After a restart inside a height the restored lock's view never exceeds the restored view, for every record and every prior view: `resume_view` is a maximum that includes the lock view and the view write only raises the view. So the whole-trace signing theorem applies from a restored entry with no bound premise: every post-restart trace extends the durable pre-crash prefix to one history that follows the signer rule. The re-sent recorded Prepare takes `record_vote`'s cached branch: at the call the record is installed, the phase is Prepare and the candidate is the kept reservation at the restored view, because `restore_round` runs at view zero. The rebuilt Timeout carries the recorded view and certificate and is requested with the original's preimage arguments, except possibly the key slot. The two generated programs read one record: that identification is checked by the translator, not proved, and the record still has to summarise the durable prefix (`RestartSigning.Summarises`, a store premise). The calls `restore_round` makes after the restoration writes (`propose`, `pool_insert`, `timeout_insert`, `try_commit`) are mapped to trace steps, not compiled at that call site. See `CompiledRestoreView.restored_inv`, `restore_vote`, `rebuilt_built`, `rebuilt_preimage`, `RestoredViewInvariant.restored_follows`, `entered_restored_follows` and `RestoredViewInvariantWitness.fourValidators`. |
| `on_qc` (PrepareQC arm), `on_timeout`, `on_tc`, `verify_qc_cached` and `verify_tc_cached` | When `on_qc`'s own body replaces the lock, the certificate is a PrepareQC of the current height, the Core is not awaiting, the new lock's view is strictly above the old one, and on the wire route the cached verifier returned true. The rule is about that store, not the whole call: `try_commit` after the store can enter the next height, which clears the lock. A true result from either cached verifier is a cache hit or a verifier call that returned `Ok`; after the `enter_height` reset a hit traces to an earlier guarded insert in the same height, including the `restore_round` inserts and a TC's high PrepareQC. With the verifier contracts below, a lock store on the wire, timeout, TC or formed route gives the honest-member PrepareQC that `HonestMemberRules.learned` asks for; the cache may also hold certificates of other heights, and the stored QC's height is the call's `Core.height` by the compiled height check (that this is the run's height is an observation). See `CompiledLearn.lock_rule`, `timeout_learned`, `onTc_enters`, `CompiledCertCache.verifyQc_true`, `verifyQc_accepted`, `covered_run` and `CompiledJustify.learned`. |
| `on_proposal`, `check_justify`, `accept_proposal` and `justify_defect` | At view `w + 1`, a Prepare for an accepted proposal has a verified TC for view `w`. Without an exclusion, the value follows that TC’s high if present. With an exclusion, the second TC must match the context, cover the high QC’s view, be no newer than the preceding TC, and have an absent or different high block. `CompiledJustify.WitnessCall` observes the second verifier against the cache returned by the first. `justified_general` derives the disjunction in `HonestMemberRules.justified` using cache coverage, digest binding, the Core height and the verifier contracts. These contracts are derived below under the signature origin and verifier observations. See `CompiledJustify.accepted`, `justified_value`, `exclusionChecked`, `TcContract.sound`, `Example.justified_example` and `Example.fresh4_accepted`. |
| `propose`, `try_repropose`, `request_authoring`, `on_payload_authored`, `propose_block`, `send_proposal` and `resend_recorded_proposal` | At view zero there is no TC. In later views the plain branch binds the preceding TC's high when present (`CompiledOwnProposal.own_rule`). On a fresh override, `authoredAttachments` checks the contrary slot at reservation. `authored_override_sent` and `override_justified` use the two sound heads and establish the honest override. The local admission and execution path receives no expected result from the previous high. The original signature commits to both attachments. The MIR inventories cover callers, writes and clones. The frame and verifier observations are assumptions of the projection. `request_authoring` passes the original payload borrow and no Core reference to [`Crypto::hash_payload`](#signed-rs16-payload-availability-darbc). |
| `aim_proposal`, `request_build`, `retry_excluded_high`, `build_tick`, `wait_for_work`, `on_payload_built`, `on_control_witness_built`, `on_payload_ready`, `reset_view`, `advance_to`, `on_verified_tc`, `enter_height`, `restore_round`, `put_body`, `on_body` and `prune_bodies` | Only round entry and a qualified retry can start a build from idle (`CompiledBuildState.busy_created`). A timing hint can retime a scheduled build. It leaves an outstanding request and the wakeup of an `IdleWait` unchanged (`step_waiting`). At a positive view, the previous timeout certificate either has no high PrepareQC or permits an exclusion. A newer certificate can replace it while the Core awaits height entry (`reach_inv`, `gate_of_reach`). The retry requires a pending re-proposal, an idle builder, the elapsed fetch delay, the requested hash and a contrary timeout certificate (`retry_allowed`). Authoring checks the current alternate again before proposing. The build proof treats certificate contents as observations and leaves authentication to the verifier. Both insertions into `Core.blocks` recompute the body hash (`storeReach_keyed`). A deferred authoring wait keeps its original wake time (`step_waiting`) and ends on the first delivered tick at or after the deadline (`deferred_wait_bounded`). The deadline adds the smaller of `payload_retry_interval` and `LocalParams.build_timeout` to the current time with saturation. The new request's outcome remains open. The translator checks the writer inventory and that the only caller of `restore_round` resets the view first. Run `python3 scripts/formal/sumeragi_build_state_mir.py --check`. |
| `Verifier::verify_qc`, `key`, `verify_commit_qc`, `verify_tc_inner`, `verify_tc`, `verify_tc_with_verified_high_qc`, `TimeoutCert::max_hq`, `form_tc`, `try_form_tc` and `verify_timeout` | `verify_qc` returns `Ok` exactly when the instance, epoch and epoch context match, the bitmap is well formed, it selects exactly a quorum of committee keys, and the backend accepted the aggregate over those keys and the vote preimage of the certificate's fields (the kind is bound through the preimage); for a committee of at most 1024 that is the model verifier of the certificate's packet. An `Ok` from `verify_tc_inner` gives an exact quorum of strictly increasing signer indices in range, reported views bounded by the certificate's view, an attached certificate present exactly when a view is reported, of Prepare kind and of the certificate's height at the highest reported view, and, with `check_high_qc`, accepted by `verify_qc`. From these the two contracts of the rows above are built (`VerifierContracts.qcContract`, `tcContract`), so `learned` and `justified` hold with no verifier hypothesis. A certificate that `try_form_tc` forms from a pool reached by the compiled writers of `Core.timeouts` (`on_timeout`, `sign_timeout` and `restore_round`, from the fresh pool of `enter_height` or `Core::blank`) is sound in the same sense, and every certificate that reaches `on_verified_tc` (from `on_tc`, `check_justify` or `try_form_tc`, the only callers) has its attached QC at a view not above its own. The pool property is stated over reachable pools because `on_timeout` does not re-run `verify_qc` on a carried QC that equals the lock or is in the certificate cache (`CompiledTimeoutPoolWitness.gate_not_pooled`); those routes rest on the lock's and the cache's soundness. What remains is stated in `QcSetting` and `TcSetting`: the verifier and committee of each height, the backend's verdicts as observations, the two signature-origin premises (aggregate vote signatures and timeout signatures), the single timeout-signature origin premise for a formed certificate, that logged signings are history events, the premises of the timeout pool's writer steps (`CompiledTimeoutPool.PoolStep`: the lock's soundness and the cache's height at `on_timeout`'s carried-QC test, the own and restored timeouts' carried QCs, and the restored timeout's durable origin), that `tc.view + 1` does not overflow, and the bytes of `tmo_preimage`, whose encoder is not compiled. See `CompiledVerifier.verifyQc_ok_iff`, `verifyQc_ok_iff_route`, `CompiledTcVerifier.quorum`, `bounded`, `upper`, `attained`, `highKind`, `highOk`, `VerifierContracts.learned`, `justified`, `tc_sound`, `CompiledFormTc.formed`, `CompiledTimeoutPool.formedReach`, `reach_ok`, `TcRouteBound.verifiedTc_sound`, `verifiedTc_formed`, `VerifierContractsWitness.learned_witness`, `justified_witness`, `CompiledFormTcWitness.formed_sound` and `CompiledTimeoutPoolWitness.formed_step`. |
| `HonestMemberRules` from the compiled runs, the callers of `Core::sign`, and the writers of the vote pool | If every honest key's history is the stream of a compiled run at one height (for every `N`, an evidenced trace from a compiled entry agrees with it below `N`), the three honest-member rules hold: the key follows the signer rule, every learn event has an honest-member PrepareQC, and every Prepare above view zero has an honest-member timeout certificate of the view below whose PrepareQC, if any, carries the same value. The entry is the compiled fresh entry, the compiled restored entry after a crash of such a run (restarts nest; the events before the crash use that run's own evidence), or a general entry with the premises of `follows'`. Each learn stretch carries its `on_qc` call and route, each Prepare stretch its held proposal; the evidence is recovered from an event index. The two generated programs for `on_qc` agree on every input. Certificate soundness inside the evidence (cache, entered and formed TCs, pool steps, the lock and timeout reservations) is derived by one induction; the timeout pool is the compiled `Reach`, a TC route's view bound is derived, and the lock's kind comes from the storing `on_qc` call or the restored record. A safety record that the compiled `decode` returned and `record_matches_tip` accepted supplies, with the verifier's `Ok` on each certificate, the restored lock, the restored reservation and rebuilt timeout (whose height is the compiled `build_timeout` result's), the restored `high_tc`, the resent proposal's justification, and `restore_round`'s cache insertions, including the record's parent CommitQC of the height below. Pool custody at a local QC formation is derived from the fresh vote pool of `enter_height` through `FormationReentry` steps. Every top-level agreement theorem is restated with the compiled history in place of the rules. The signing logs are defined from the histories, so `recorded` and `timeoutRecorded` hold by construction and the three signature-origin premises are stated against those logs: an accepted, reached signature under an honest committee key has its vote or timeout event in that key's history. This is the weakest origin premise any recorded log allows (`voteLog_largest`); it combines unforgeability with the statement that an honest key signs a `TAG_SIG` vote or timeout preimage only at a compiled site that writes the event. Two translators support that and the pool inventory, and no Lean hypothesis cites either: one fails unless `Core::sign` is called exactly from `answer_probe`, `send_proposal`, `build_timeout` and `record_vote`, and `Signer`'s signing methods exactly from the listed sites, with distinct kind bytes after `TAG_SIG`; the other fails unless `Core.votes` is written only by `enter_height` (a fresh `Pools::new`), `advance_to` (the removal-only `retain_views`) and `pool_insert`, called from `restore_round`, `on_vote` and `cast_vote`. Key use outside `iroha_sumeragi` and overrides of `sign_prepare` or `sign_proposal` are not covered. The certificate cache may hold certificates of any height (the parent CommitQC that `check_parent` and `restore_round` insert, a QC seen during sync): only a certificate of the run's height must be sound, and a hit on one of the run's height is sound because the cache digest commits to the certificate's height (`Qc::digest` and `TimeoutCert::digest` hash the height after distinct tags). The height of each lookup comes from a compiled guard (`on_qc`'s, `verify_tc_cached`'s, `check_justify`'s and `on_timeout`'s height checks, and `verify_tc_inner`'s check of the attached QC's height) or is the observation that the call ran at the run's height. Still premises: digest binding and the digest's commitment to the height, that each cached lookup ran at the run's height, the bytes of `tmo_preimage` as a setting of `Base` (`TmoEncoder.TmoBase.toBase` supplies the compiled encoder), `tc.view + 1` not overflowing, the link between a verified TC and the trace's `on_qc` input, the own timeout step's `selected`, `asPooled` and the lock's view bound, and the restored timeout's `asPooled` and durable origin, as premises of `Ev` (each derived at a construction site from the compiled value flow and the run's position by `TimeoutPoolLinks.poolOwn'`, `recordedOwn'` and `poolRestored'`), that own and remote shares entering the vote pool were logged or verified (`FreshLogged`, `RetainedLogged`, `Remote`; derived at a construction site by `FormationReentry.Step.own'`, `Step.remote'` and `CompiledRules.FormedQc.ofCompiled`, except that a Prepare cache hit's retained signature is the one of its reservation's event), and the per-certificate observations of the restored-record row. One instance enters through the restored entry after a pre-crash run from the fresh entry, with the record whose evidence the restart witness builds. See `CompiledRules.rules`, `voteLog_recorded`, `timeoutLog_recorded`, `Ev.sound`, `CLock.sound`, `CLock.kind`, `FormedQc.held`, `toLock_changed`, `CompiledSafety.agreement`, `CompiledSignSitesProgram.coreSignSites`, `CompiledVotePoolWritersProgram.mutations`, `CompiledRulesWitness.run_witness`, `CompiledRulesWitness.hit_sound`, `CompiledRulesRestartWitness.cache_restored` and `CompiledRulesRestoredWitness.run_restored`. |
| `sign_timeout`, `build_timeout`, `timeout_insert` and `restore_round`'s value flow into the timeout pool | The carried QC `sign_timeout` passes to `build_timeout` is the same-view reservation's QC, else the lock (`selected`); the vote `timeout_insert` receives is `build_timeout`'s result unchanged, with `Core.height`, the requested view, the carried QC and the member index (`asPooled`); `restore_round` inserts `build_timeout(me, t.view, t.high_pqc)` of the record's timeout only after `same_height(h0)`. At a `sign_timeout(w)` call that a trace step models, whose argument and lock read are the trace state's (observations), the lock's view is at most `w` (`Inv`, `site_ge`). A restored timeout's event is in the durable prefix of the key's history when the key restarted through `Entry.restored` on that record. The signing program's carried candidate is the projection of the compiled carried QC. See `CompiledTimeoutLink.ownCarried_selected`, `own_pooled`, `restored_pooled`, `TimeoutAtV.lockView`, `restored_durable`, `own_step`, `own_recorded`, `TimeoutPoolLinks.carry_proj`, `TimeoutAt.lockView`, `RestartRead.toDurable`, `poolOwn'`, `recordedOwn'`, `poolRestored'` and `TimeoutPoolLinksWitness.pool_own'`, `pool_restored'`. |
| `tmo_preimage`, `prop_preimage`, `echo_preimage` (`signing_prefix`, `put_epoch`, `enc_view`) and every `tmo_preimage` call | The timeout signing bytes are `TAG_SIG ‖ 0x04 ‖ instance ‖ be64(epoch) ‖ context ‖ be64(height) ‖ be64(view) ‖ enc(hq)`, read from the MIR; the only callers are `verify_tc_inner`'s group closure, `TimeoutVote::preimage` and `build_timeout`, each passing the arguments the Lean programs pass to `tmo`. The encoder is injective, and its bytes differ from every vote, proposal and echo preimage (byte 12) and from every availability statement (byte 9), so `Base.origin` and the two timeout origin premises never constrain one signature twice. `TmoBase.toBase` builds `CompiledRules.Base` with `tmo :=` the compiled encoder, and every `Base` with that encoder arises so (`toBase_ofBase`). See `TmoEncoder.tmo_injective`, `tmo_ne_vote`, `tmo_ne_availability`, `origins_disjoint`, `timeout_origins_agree`, `TmoBase.toBase` and `EntryCasesWitness.TB`. |
| `enter_height`'s `take_restore` cases | Every compiled entry is fresh (no record due), halting (a due record fails `record_matches_tip`), unclaimed (records are due and match, but the signing key, if any, has none of this height: an observer, or a record of another slot) or restored. An entry that takes no record has an `Entry` with every premise derived. With the observations that every slot record is a value the compiled `decode` returned and that the abstract tip check is the compiled `record_matches_tip`, the record a restored entry takes is `RecordIn`, and `Entry.restored` applies to its compiled projection `recOf` with `agree`, `signs` and `entered` derived from the compiled entry. See `EntryCases.cases`, `entry_unrestored`, `restored_recordIn`, `entry_cases`, `Entry.restoredCompiled` and `EntryCasesWitness.unclaimed_example`. |

`python3 -B scripts/formal/sumeragi_commit_route_ir.py --check` compiles the
production `iroha_core` library. Lean follows an admitted CommitBlock or one
released by a covering persistence completion into the execution scheduler
with its original body and QC. A failed write skips the barrier release.
Publication recovery and a halted scheduler suppress new commit work.
`CompiledCommitRoute.queueOrder` gives the FIFO position under a covering
durable watermark. With an active executor, `conservation` preserves commit
occurrences across finite barrier histories.

`python3 -B scripts/formal/sumeragi_exec_queue_mir.py --check` compiles
`iroha_core`, slices the `sumeragi/driver/` bodies (`slice_driver`) and
regenerates `ExecSched::done`, `commit`, `commit_step`, `take_events`, `new`
and `Kernel::collect`. Use `--mir-core FILE` to read an emitted crate MIR
or `--mir FILE` for a driver slice. The formal workflow runs
`--mir-core FILE --slice OUT` on the same checked emission and sets
`SUMERAGI_DRIVER_MIR=OUT` for the execution queue mutation tests.
An explicit missing or empty slice fails those tests. On every normal return `done` pushes
at most one `BlockApplied`, only for a `Committed(Ok)` completion of a running
Commit stage with a front job. The notice carries that job's height, block hash
and header, the job is popped and `applied` becomes its height. Every other
completion keeps the front job. `collect` appends the drained events to `local`
in order, except the recovery event (`CompiledCollect.refines_exact`,
`refines_notices`). Over any sequence of these compiled calls and other calls
that add no notice, starting from `ExecSched::new`, the j-th notice appended to
`local` is the notice of the j-th commit completion for the j-th accepted job
(`NativeNoticeOrigin.streamAt`, `queueAt`, `selectedAt`). `commit_step` issues
`Prepare`, `Append` and `Commit` for the front job in that order, each after
the previous stage completed successfully (`NativeNoticeStages.issue_order`),
and every publication's record names only its job and contains a matching
`Prepared` and a durable `Appended` (`published_order`). The scheduler prefix
of each derived step is the `CommitApply` trace built from that compiled run
(`published_trace`, `StageProv.stepFrom`, `inputsStaged`). `front_refines`
states how far the compiled run refines `CommitApply.run`: retry timing,
backoff counters, halts and the queue tail are not refined. When the compiled
`next_input` returns a local event, `local` loses exactly its front
(`compiled_local`); `InputIR` carries event identities only, so this holds
under any labelling of the events. `NativeNoticeOrigin.inputsLocal` and
`NativeNoticeStages.inputsLocalStaged` derive `FeedbackAgreement.Inputs` from
that and per-job provenance (the formation, installation site and available
body, which the driver does not determine). The translator checks on the MIR
that no other driver body constructs `BlockApplied`, writes `commits` or
`applied`, pops `local`, stores a stage operation in `running`, or calls
`Kernel::deliver` outside the tests; those frames are not Lean theorems.
`StageProv.result` (the completion's result is the available certificate's) is
assumed. `done`'s `Committed(Ok)` arm checks neither `halted` nor a cancelled
run, so a notice can follow a recovery halt; the refinement does not exclude
that.

`python3 -B scripts/formal/sumeragi_input_ir.py --check` compiles
`Kernel::next_input` and `Kernel::handle` against symbolic queue, clock and custody
interfaces. The compiler-derived wrapper reads the applied height and checks body
admission before dispatch. A refusal ends the turn. On acceptance it forwards the
returned event and routes the reducer's complete action vector. The worker-notice
proof uses the admission rule that returns each scheduler event unchanged.
`CompiledCycle.progress` derives an acknowledgement within the stated worker and timer bounds, then follows the next committee's serviced quorum to its
installed successor tip. The same predecessor QC, body, queue occurrence and
worker notice witness the configuration change. The emission index counts
CommitBlock actions in FIFO order. Other Core actions may share the returned
vector.
That theorem covers one case: an epoch-boundary update handled while the Core
is awaiting height entry. `CompiledContinue.continuation` covers ordinary
continuation inside an epoch with the Core not awaiting and in the height after
its tip (`Active`): the same FIFO occurrence reaches the compiled callback, the
applied watermark advances to the notice, `CompiledResume.dispatch` takes its
`maybeExecute` arm, the current height's ready configuration survives
publication, the next height's slot is published, and the successor quorum
installs the current height's CommitQC. `CompiledProgress.progress` covers every
reachable combination of update kind and awaiting flag by case analysis
(`Outcome`): its boundary case is `CompiledCycle.progress`, a boundary notice
never reaches a Core that is not awaiting (`boundaryActiveUnreachable`), and an
awaiting Core with a continuation either enters at view zero
(`CompiledContinue.entered`) or waits. In every case the predecessor body and
every older queued body are already available and the time bound ends when
the driver selects the predecessor's `BlockApplied` notice. In every case
except waiting, an exact quorum of signed Commit shares from the successor
committee has already reached one eligible receiver.
`CompiledCycle.lateDelivery` covers a delayed predecessor body separately.
The window model admits one awaiting state at the tip that the Rust Core does
not reach; its case is proved and not excluded.

`CompiledProgress.Chain` and `Realize` state the facts that would replace the
Commit-share premise by a proposing leader and a live honest quorum:
synchronized entry, a `Liveness.Run`, a good view, the shares at the collector
(`sharesOrDecided`, proved from `Liveness.Run`) and their realization as a
`CommitteeCycle.Round` (not derived; `Round` fixes view zero). Only the
collector's entry, the pacemaker clock and parts of signing and vote pooling
have compiled counterparts. `CompiledProgress.secondPeer` shows that any
CommitQC a second honest validator installs at that height by any modelled
route carries the same value. `wireSecond` shows that one in the same height,
not awaiting, that accepts the wire packet installs it through the compiled
guard. Its delivery (the proxy tail's broadcast in `commit_height`), its own
height entry and its aggregate verification remain premises.

`CompiledAgreement.agreement` starts from two observed acknowledgement
writes in the same consensus domain. It recovers each worker job and proves
the same applied height, block hash and certified execution result across
views, under the historical committee and the honest signing rules, with
certificates counted from their honest members (`HonestMemberRules`). This
safety statement has no timing premise.
Each acknowledgement comes with a recorded worker step whose certificate the
node formed locally from a delivered remote vote.

`CompiledRouteAgreement.agreement` proves the same conclusion when each
certificate arrives by any modelled route (`RouteInstall.Route`): local
formation from a remote vote, a verified wire, proposal-parent or Status QC,
a verified sync entry, or a restart recommit. On every route the certificate
passed the compiled `commit_height` guard or the restart recommit check. The
installation is the compiled `install_commit` with the compiled flush loop,
and the window step is the compiled `on_block_applied` with the compiled
height validator. `localAgreement` derives `CompiledAgreement.agreement` as
the local-formation case. `agreementAt` states the result for positional
receipts: the published notice is the selection at a run index of a queue
built from worker batches. The proof returns the arrival index of the worker
step, its FIFO rank and the compiled `Core::handle` dispatch of that
occurrence. Selections at different run indices never share an arrival
(`distinct`).

A certificate that a node forms on its own cast, on retry or from restored
shares is not a modelled route. The route trust, certificate-cache, binding
and intake premises, the worker and queue correspondence, the honest signing
rules (`HonestMemberRules`, implied by `HonestRules`), the signature origin
premise and the recorded provenance are hypotheses. The origin premise
(`VoteOrigin.HonestOrigin`, `RouteOrigin.HonestOrigin`) says that a signature
or aggregate which the receiver verified and accepted under an honest
committee key is a logged signing. Faulty keys may sign anything, and
certificates are counted from their honest members (`HonestCertified`). Lean does
not yet derive them from the compiled reducer and driver, so the theorems
are about executions with that provenance and not yet about every reachable
execution of the node.

The premise names no signature scheme: backends and aggregates are opaque
functions of keys, bytes and a signature value. `HybridOrigin` models the
post-quantum design of [`specs/sumeragi_pq_finality.md`](../../specs/sumeragi_pq_finality.md),
in which a signature or certificate is accepted only when its BLS12-381 half
and its ML-DSA-65 half both verify over the same bytes. The premise for the
hybrid follows from the premise for either half at the events that half saw
(`voteOrigin_of_left`, `voteOrigin_of_right`, `routeOrigin_of_left`,
`routeOrigin_of_right`), and the hybrid accepts no certificate the BLS half
rejects (`hybridAgg_left`). An ML-DSA half made of one signature per signer,
checked in signer order, meets the certificate premise from the individual
one (`routeOrigin_of_list`). So `checked_of_pq` authenticates a checked hybrid
certificate from the ML-DSA premise alone, whatever the BLS half accepts. The
Rust obligations behind the list model are that roster ML-DSA keys are
pairwise distinct and bound to their seats, and that each signature is
verified against the key of its own position. `PqRoster::new` and `PqVerifier`
in `crates/iroha_sumeragi/src/pq.rs` implement these two rules, and the paired
verifier that `HybridAccounting` and `HybridGroups` describe is in
`pq/hybrid.rs`. No script compares these three modules with that code. No `Core`
path calls the code either: until unit R3b of the specification selects the
hybrid suite, its only callers are tests. R3b must add the comparison.

`CompiledAgreementWitness.applied`, `CompiledCycleWitness.progressServiced`
and `progressCooldown` apply the two top-level theorems to closed data with
no hypothesis left open, so neither theorem is vacuous. `CompiledProgressWitness`
does the same for `CompiledContinue.continuation` (both service
alternatives), each case of `CompiledProgress.progress`, `continueOrDecided`,
and `wireSecond` with `secondPeer` for a second validator. The data are a
four-validator committee with one faulty key, two receipts formed and
applied independently in views zero and one, and a boundary cycle in which a
queued parent job drains, the target's first append is refused and retried,
and the next epoch's committee forms the successor certificate. The
signature backends in these instances accept exactly the logged signatures,
so they meet the origin premise through `honestOrigin_of_original`.
`VoteOrigin.Witness` and `RouteOrigin.Witness` meet it with a verifier that
accepts every valid signature.
`CompiledCycleWitness.boundaryParentUnreachable` shows that under the
hypotheses of `progress` a boundary update is consumed at the live tip
itself, so the parent branch of `CommitteeCycle.choose` never applies.

These results cover normal returns. They trust rustc and the MIR translators,
ordinary Rust collection semantics, hash and signature implementations, and
the planner's authority, succession and full-slot equality contracts, and the
custody interfaces. Height entry uses the same Core's topology and probe data,
the actual record-to-tip authenticity check and the native budget and pacemaker
values. A restored round can enter signing, timeout, pool, proposal and commit
subcalls. Their post-call values and emissions remain explicit inputs. The
handoff still requires its receiver and serviced vote burst from one consensus
instance. Durable storage and worker service enter the liveness theorems as
premises. Whole-node reachability, timing and machine-code execution remain open.
The MIR comes from the dev profile with overflow checks and debug assertions
enabled. Release builds leave both off, so a path that ends in an overflow
panic here wraps and continues there; release-profile MIR is not yet checked.
For `signer_keys`, `wanted_body_hash`, the candidate planner and its
validation loop, the header window and the resume dispatch, the checker
compares the MIR with a reviewed template and emits a fixed Lean program.
The vote-pool, signing, height-entry and height-validation translators lower
guards, comparisons, data flow and call order from the MIR, and match
reviewed instruction patterns for straight-line code and standard-library
scaffolding. The remaining programs are translated symbolically. Every
translator rejects a MIR shape it has not been taught.

| Rule | Result for all inputs in scope |
| --- | --- |
| Prepare reservation | Once `try_prepare` reserves a view, an accepted attempt in that same view has identical bytes in both 32-byte digests, even after intervening attempts or signing failures. A cached signature kept across a reservation remains bound to its original vote. `PrepareReservation.sameViewBytes`, `survivingSignature` |
| Commit selection | The Commit call carries exactly the current-view high PrepareQC's block hash and execution result. Given the restored lock and timeout floor, this selection and the timeout fence discharge the signer's Commit rule. The certificate itself requires authentication. `CommitSelection.cast_iff`, `restoredCommitAllowed`, `castHasPrepareQC` |
| Intact restart and timeout fence | The resume view is the least upper bound of the four recorded views and the saturating successor of the retained TC view. Prepare and Commit both fence the timed-out view and every earlier one. A timeout at `u64::MAX` fences all representable views. An admitted Prepare is an exact retry or meets both model floors. `SigningRefinement.resumeView_le_iff`, `restoredVoteGuards`, `PrepareReservation.recoveredPrepare` |
| Committee threshold | For every 64-bit unsigned count, the compiled functions return `(n − 1) / 3` with saturating subtraction and `n − f`. Two Commit certificates with this signer count agree on the block hash and execution result across views, given a valid committee, authenticated original shares and the honest signing rules. `QuorumArithmetic.thresholds`, `commitAgreement` |
| Pacemaker level | For every `u32` start and cap and every `u64` view, the compiled level is `min(cap, start + view)` with the sum interpreted mathematically. It reaches the cap exactly when `view ≥ cap − start` with natural subtraction. `PacemakerRefinement.level_exact`, `level_at_cap_iff`, `timeout_at_level` |
| Timeout duration | For every positive `u64` base, effective cap up to 2⁴⁰ ms and `u32` level L, the duration equals `min(cap, ⌊base × 3ᴸ / 2ᴸ⌋)`. The checked integer products suffice up to the cap. Initialization and each cap update refresh the cached level. Every valid timer reaches its cap by view 69, and a 1 ms base with a 2⁴⁰ ms cap attains that bound from start level zero. `TimeoutTableRefinement.viewTimeout_closedForm`, `levelCap_69_attained`, `TimerConfiguration.duration_exact` |
| Timeout on Tick | At the view-deadline branch, Core requests a timeout for the current view exactly when it has a signer, the view exceeds any retained timeout, and the saturated deadline is due. With tick and signer service within their budgets this yields the timeout event used by the height-progress theorem. A mature view with decision slack keeps the branch closed through the decision bound while the clock is below `u64::MAX`. `ViewDeadline.request_iff`, `computedTimeoutBy`, `decisionWindow` |

The signing checker follows the Rust file modules and locates the unconditional inherent
methods in their owning types. It uses rustc token matching on the complete `SafetyRecord::resume_view`,
`timeout_view`, `Core::try_prepare` and `try_commit` methods. The relevant projections
and comparisons are [rendered](#quoted-and-rendered-rules) from the Lean terms used in the proofs. The enclosing
method tokens fix the local bindings and the position of each return, write, persistence
request and vote. The proofs interpret the named decisions under ordinary production
configuration. Helper calls, physical persistence, cache authentication at restore and
the rest of the reducer still depend on their specified behavior.
Rust also checks the actual types of the Prepare and QC fields, the execution
admission result and structural equality for the 32-byte digest.

The timeout checker matches the iterator, its callers, the cap assignments and
the deadline and Tick methods in the Rust file modules. Lean interprets their
integer and iterator operations and the selected decision inside Tick. The
timeout budget assumes the round observed after the preceding Tick handlers is
eligible, the host services a due tick in time, and the signer services its request.
At the terminal timestamp, saturating addition can make a deadline due before
the corresponding mathematical sum.

The arithmetic checker needs the pinned rustc and its `x86_64-unknown-linux-gnu`
standard library (`rustup target add x86_64-unknown-linux-gnu`). It compiles the two quorum functions and a scalar projection of
`Pacemaker::level` twice at optimization level 2, with overflow checks enabled and
disabled. It translates the emitted integer instructions, range constraints and
unsigned no-wrap flags into width-indexed Lean terms. Lean proves the results are
defined throughout the stated domains. These proofs trust rustc, the source extraction
and the interpretation of the supported LLVM operations. The target is 64-bit and
the pacemaker proof takes the current start level and cap as inputs.

### Quoted and rendered rules

`sumeragi_driver_refinement.py`, `sumeragi_signing_refinement.py` and
`sumeragi_timeout_refinement.py` take Rust text from Lean modules and match it, token by
token, with the source. What a match shows depends on the kind of rule.

* **Quoted.** The Rust text is a string beside a separate Lean definition, and no theorem is
  about the string. A match shows that the Rust text is still the text that was quoted. It
  does not show that the Lean definition means the same. That rests on a review of the two side
  by side, which must be repeated whenever the quote is refreshed. For example, `routeVerifyQC`
  stands beside `RouteCertificate.verify`, `initialRange` beside `TipWindow.rangeOK` and
  `poolGet` beside the function type `VotePool.Pool`.
* **Rendered in part.** Some tokens of the text (an operator, a field name, a constant, a list or
  an order) are printed from the same Lean term that the proofs interpret. For these tokens a
  match does compare the model with Rust. The rest of the text is a quote, as above.

The table names every rule that is rendered in part. Of these only `actionInventory`, the list of
action names, has no quoted text. Every other rule that the three scripts match is quoted.

| Script | Rules rendered in part |
| --- | --- |
| `sumeragi_driver_refinement.py` | `actionInventory`, `applyStep`, `backoffDelay`, `buildTimeout`, `castVote`, `commitFlushPending`, `commitWitnessLimit`, `completeAck`, `deadlineTable`, `delayedMaxWants`, `droppable`, `fileOrder`, `gated`, `hold`, `idleWait`, `ingressPop`, `installHighQC`, `kernelWake`, `kuraAuditRestart`, `kuraCleanRestart`, `kuraStageRestart`, `kuraSyncSequence`, `kuraWrite`, `messagePayloadBytes`, `nextInput`, `outputLimit`, `poolFormQC`, `prepareArm`, `pushRecord`, `queueDone`, `queuedRecord`, `queueNext`, `queuePush`, `receiveCommitKind`, `receiveEpoch`, `receivePreimage`, `receivePrepareKind`, `receiveSigningPrefix`, `receiveSigTag`, `receiveVerifyKey`, `release`, `superseded`, `timeoutAttempt`, `transportGateConstants`, `tryCommitVote`, `voteRoute`, `windowsFileOrder`, `wireClassOfTag`, `wireInstance`, `wireTag` |
| `sumeragi_signing_refinement.py` | `cast`, `fence`, `reservation`, `resume`, `select`, `store`, `timeout` |
| `sumeragi_timeout_refinement.py` | `allowance`, `anchorFormula`, `deadline`, `eligible`, `initialize`, `levelCap`, `maxTimeout`, `tick`, `uncapped`, `update`, `viewTimeout` |

### What the compiled theorems say about a release build

The compiled (`Compiled*`) programs are translated from MIR emitted with
`-Copt-level=0 -Cdebug-assertions=yes -Coverflow-checks=yes`, and their
theorems describe normal returns. A release node turns overflow checks,
`debug_assert!` and the compiler's UB checks off, so wherever the dev build
stops at such a check the dev theorems say nothing while the release build
continues. `scripts/formal/sumeragi_profile_sites.py --check` runs every program
registered with the reducer gate on a recording copy of the MIR and lists
every such site (overflow `assert`s, `debug_assert!` expansions, UB checks,
and direct calls to library functions that inherit the caller's overflow
checks) in every item whose body text a program inspects. Slices, lines,
characters and `re` match groups of the MIR are recorded when inspected; a
span inside an item's header line (its signature) is not a read, and a
program that runs another program's checks reads what they read. A call
stack that inspects at least 90% of the function bodies is a whole-crate
search whose reads are not attributed: it checks a property of every
matching statement, which the release build shares. Searches of the whole
text (`find`, `in`, a `re` search) only locate or test. Any other use of the
whole text, a read spanning several items that is not a prefix or suffix, or
a program that inspects no recorded text fails the check, and the search
stacks and each program's kinds of whole-text search are pinned. The script
compares the list with `formal/lean/sumeragi_profile_sites.json`, where each
site has a verdict with a class and its Lean theorems in
`formal/lean/Sumeragi`. A verdict that rests on a MIR shape (that two
lengths are the same vector's, that operands are constants, which programs
read an item) is re-established at each of its sites. The table lists 220
sites in 806 items read by the 40 reducer programs and 2 sites in 14
`iroha_core` items read by the node translators, and no site is without a
verdict. After that work:

* Hold for the release build as stated: every compiled theorem whose program
  reads only sites with verdict `unreachable`, `unreachable-validity` or
  `same-in-both` (among them the quorum subtraction `n − f`, by
  `QuorumArithmetic.quorumChecked`/`quorumUnchecked` for every 64-bit count;
  `restart::blank`'s `headers.len() − skip`, by
  `ProfileSites.recent_headers_capacity` for every length and window; and the
  `16 MiB` defaults of `LocalParams` and `ChainParams`, by
  `ProfileSites.default_sizes_fit`), given the Rust facts those verdicts assume (allocations
  within `isize::MAX`, committee elements of at least 8 bytes, the `u16`/`u32`
  types of the sync limits, and two single-field write disciplines read from
  the source: `Want::cursor` is written only as `0` or a remainder, and sync
  buffer admission bounds the entry count and each charge). At those sites
  both builds take the same edge: the check cannot fail, a Box is aligned and
  non-null, or both builds panic. One such fact is not established by any
  compiled program: the enter program treats `Bitmap::ones` on a restored
  record's lock (`restore_round`, no width check) as an opaque call that
  returns normally, and its `byte_index * 8` cannot overflow only because that
  bitmap is below 2^61 bytes (`SafetyRecord::decode` accepts at most 2^20).
* `enter_height`'s `debug_assert!(new_h <= applied + 2)` (`reachable-harmless`):
  the `CompiledEnter` theorems still hold for the release build as stated,
  because their `t ≤ sat a 2` premise keeps the dev gate off the panic edge
  (`ProfileSites.release_gate_agrees`). `ProfileSites.outcome_eq`, over
  `ProfileSitesEnterReleaseProgram` (the enter translator's output on the
  release edge), extends the initial-cut observation to every target in the
  release build: it equals `HeightResume.enter` with no height premise. The
  later `CompiledEnter` theorems that assume the dev gate is `.admitted`
  (`receiver`, `restored`, …) do not cover the release inputs with
  `t > sat a 2`, which the release gate also admits; the operations after the
  gate are identical (`ProfileSites.release_entryOps`), but those theorems are
  not restated over the release gate.
* Read only for a syntactic fact (`syntactic-read`):
  `PayloadAuthoring::prepare`'s table arithmetic (author.rs:146, 174–175, 181, 183). Its
  only reader, the sign-site translator, takes from it the signing call
  and the provenance of the signed bytes and executes none of it. The
  release build's MIR differs at these sites only by the `assert`
  terminators, which add or remove no call or write, so the sign-site
  table is the same in both builds. No compiled program establishes that
  this arithmetic stays in range.
* Unchecked: optimised MIR, LLVM and machine code (release builds use
  `opt-level=3` or `1`); the bodies of library and dependency callees beyond
  the first call; `iroha_core` code no translator reads; items that only the
  pinned whole-crate searches read. The `node` section
  is checked only with `--core-mir FILE` or `--compile-core`.

### Reducer and node driver persistence

For one validator, instance and undecided height, `DriverPublication.pollTimeout`
connects the exact signed Core timeout to the node's outbound `Op::Send` and the
newest acknowledged file for that key at release. Decoding that file establishes
the voting fence, even if another same-key write superseded the original.
`DriverCoupled.Trace` routes the reducer's ordered outputs into the node kernel.
It accounts for each same-key write from the initial reservation through subsequent
attempts and ordinary safety-record writes. Its intact Core restore reads the newest
acknowledged file when that file agrees with the current timeout field, within one
kernel lifetime. Reopening those bytes preserves the timeout floor. Prepare and
Commit remain fenced at every view up to and including the published timeout. If the record still has that view, its entire
carried PrepareQC agrees, including the case where the timeout carried no QC.

| Rust boundary | What Lean checks |
| --- | --- |
| Prepare publication | `DriverPreparePublication.polledPrepare` follows the reservation, fresh execution admission or authenticated cache hit, signed-record write and routed packet. Coalescing may replace the unsigned write with the signed one. The newest acknowledged same-key record has the original block hash, execution result and signature if it still has that view. |
| Commit publication | `DriverCommitPublication.polledCommit` traces a network output to successful signing of the value of the current-view high PrepareQC. Its newest acknowledged same-key lock is certified at that view or higher. An equal view preserves the whole QC. Given a CommitQC for the original value and the protocol's honest voting rules, a higher certified lock agrees on both digests. |
| Vote routing | At stages 0 and 1 the Core addresses a send to the proxy tail if it is remote. At stage 2 it broadcasts to other committee members. Every successful cast also calls the local vote pool. A signing refusal produces no network or pooling call. `DriverVoteRoute.servicedRouteToPoll` bounds the writer cycles and subsequent outbound polls under the service and capacity hypotheses. |
| Timeout signer | After any finite number of eligible signer refusals, the first successful exact-view retry broadcasts the original reservation, even if the live lock changed. The signing request uses the carried QC view and the wire vote carries the full QC. |
| Persistence queue and publication barrier | Same-key record replacement redirects pending effects to a covering write. Each modeled signed-vote release has a covering same-key receipt. A failed write or stale completion leaves the durability watermark unchanged. Under queue pressure broadcasts can be evicted. Commit, evidence and halt effects retain order and multiplicity. |
| Worker and file store | The worker must report the outcome of its own write. The file model distinguishes a rename that makes bytes readable from a successful parent-directory sync. After the retry deadline, a finite queue with no new writes drains in at most its initial number of outstanding writes under successful poll/completion service. The bound includes work already in flight. |
| Node timer | A due Core timer wins over queued local and ingress events. `DriverTickService.dueViewToEffect` gives two bounds for a persistent, eligible view deadline. The tick is selected within one service gap after the deadline. With a successful signer, intended recipients, a free effects slot and retained bytes within the limit, the driver reaches its effect handler within the number of outstanding writes after admission once successful writer service starts. This is at most one more than the number outstanding before routing the reservation. `DriverTick.parkBound` bounds requested idle sleep. |
| Outbound operations | Outside terminal publication recovery, the driver filters local keys, preserves the intended peer order and queues the exact signed packet. With `m` operations ahead of the vote, the send occupies index `m` across the first `⌊m / 64⌋ + 1` serviced polls. Older identical packets and later arrivals preserve this index. Entering publication recovery removes outstanding sends. |
| Local transport | Once dispatch reaches a send, an open operation gate and successful encoding produce one frame with the signed instance, the declared Control traffic class and the encoder’s exact bytes. With open per-peer gates and normally returning calls, the underlying transport sees the same frame for every destination in order, including repeated destinations. Encoding failure produces zero calls. A closed per-peer gate skips that call. A caught transport panic ends that send at the affected peer. Backpressure, closure or rejection by the backend does not stop iteration. See `DriverVoteFrame.polledVoteFrame` and `DriverTransport.unwindPrefix`. |

The source check matches Rust text held in the Lean modules with the corresponding Rust
items and pins their surrounding callers. For most of these rules a match shows only that
the Rust text is unchanged, not that the Lean definition means the same. See
[quoted and rendered rules](#quoted-and-rendered-rules). The coupled proof assumes the full-record codec
round-trips the relevant signed field or QC and sequence allocation fits in `u64`.
Each publication theorem identifies a retained vote in a worker release and follows
it through enough polls under normal publication, with a nonlocal recipient after
filtering. The round supplies its committee order and signing-slot mapping. Packet
identity assumes a codec round trip. The Commit and Timeout proofs preserve the
signature returned by the backend. Prepare also assumes authentic signing and cache
verification and takes the current proposal, execution custody and admission as
inputs. Commit requires authenticated PrepareQCs at the selected height. Other
validators' writes, body writes and prunes can interleave. Worker inputs identify
their dispatched jobs and the OS supplies the observed filesystem outcomes. The
liveness bound assumes the loop reaches the deadline with bounded gaps between samples
and the finite write queue receives successful service after its retry deadline.
Which file survives a machine crash between rename and directory sync is an OS
obligation. The publication theorem ends at the local transport call. The receiver
proof below starts when those bytes arrive. Arbitrary record loss, height transitions
and the remaining Core handlers are open implementation refinements.

The fresh replay starts one Rust validator in a four-member committee, signs a timeout
with the production BLS implementation, and injects one parent-directory sync error
after rename. It checks the exact record bytes while visible, at the successful retry,
and on reopening in a new kernel. Lean checks the signed packet bytes and ordered
peer indices returned by the node, the retry deadline, the restored view and its
inclusive voting fence. Rust also checks the instance and control traffic class on
the production transport frame and decodes it back to the signed timeout. The test drives the kernel and the production persistence
operation directly with a controlled clock. To check an existing trace, run
`python3 scripts/formal/sumeragi_driver_replay.py --capture FILE`.

### Incoming votes and local quorum formation

`PublishedVote.prepare` and `PublishedVote.commit` start from the sender's reducer
and covering same-key file and identify the exact encoded packet at its outbound
poll index and destination occurrence. Given arrival of those bytes and a successful
bounded codec round trip, the receiving driver checks its instance, local keys,
admission gates and lock. `VoteIngress.drainFIFO` proves that a quiet drain preserves
the exact sequence from each peer within each traffic class, including identical
packets. A due tick and pending local events have priority. The bounds count turns
that actually reach ingress. Both service counters saturate at `u32::MAX`.
A non-empty ingress always serves a message (`VoteIngress.pop_some`), and a due
bulk turn serves bulk (`VoteIngress.bulkServed`). When the bulk period is at
least two, a waiting proposal or manifest can miss at most nine consecutive
turns, even as new messages arrive (`VoteIngress.proposalBound`).

Between the instance guard (`intakeGuard`) and round dispatch, `on_message` runs the own-history
check SR46 (`machine::history`, spec `12.5), which no Lean model translates. The signing-trace
frame check walks it and finds no write to the signing state. It looks only at signatures of the
receiver's signing key that the receiver's safety record does not cover, and verifies the first
one a message claims. If it verifies, the instance halts. Otherwise the message is a forgery and is
dropped. An honest receiver records every signature before sending it and never rolls its record
back, and honest peers send only verified signatures, so the check never halts an honest receiver
and never drops a message an honest peer sent. A dropped message is a lost one, which the models
already allow. The theorems here assume the check never halts. The reviewed hash of `on_message`
in `sumeragi_anchors.json` pins its three calls to the check before status, sync and round-message
dispatch. The native driver's `feedbackLoop` source check places the contradiction guard before
the next poll. The reviewed anchors cover the key binding, marker creation and sync, and key
check at startup. The driver theorem assumes live input turns. Refusal durability and the
crash boundary in `7.4 rule 6 have filesystem tests and remain outside the Lean proof.

The driver's reviewed Rust anchors also bind lane creation and eligibility, the startup
height captured before live reconciliation, and the serialized decision to initialize a
missing record (`7.4 rule 2, HC839). The log and file provenance are driver premises.
The compiled restart proof starts with the supplied record state. A missing record takes
R2. Native tests check which state the driver supplies after a log restore.

| Theorem | Result |
| --- | --- |
| `VotePreimage.encode_eq_iff`, `VoteOrigin.authenticated` | Two 165-byte signing preimages agree exactly when all their fields agree. This covers the vote phase, full instance identifier, epoch number and context, height, view and both digests. An authentic share that the receiver verified is in the domain and, under an honest committee key, is the corresponding event in that key's history. |
| `ReceiveVote.pooled_iff` | A current-height vote reaches the pool only at an eligible view and an empty signer slot, with a valid signature under the installed committee key for the claimed index, instance and epoch. The forwarding peer can differ from that key. A proxy can reply with an existing QC before authenticating the incoming vote. |
| `ReceivedQuorum.formed`, `VoteOrigin.commitBytes` | A locally formed QC contains exactly `n − f` distinct committee indices. Every selected share covers the triggering vote's phase, instance, epoch, height, view, block hash and execution result. Its signatures reach the aggregator in committee order. Two receivers forming CommitQCs at the same instance, epoch and height agree byte for byte on both digests, even across views, under the honest-key signature origin (`VoteOrigin.HonestOrigin`) and the honest signing rules (`HonestMemberRules`). |
| `VoteOrigin.burstCertificate` | Starting with empty ingress and vote pools, a quiet burst of exactly `n − f` compatible, authentic votes from distinct signers, each verified by the receiver (`arrivals`), forms its first QC on the quorum-th serviced vote. The theorem connects admission of the frame bytes, the actual drain order, and the resulting certificate in the honest members' signing history. A per-peer cap of at least the quorum suffices even when one peer relays every vote. The receiver must stay eligible as the current proxy at any stage or at stage two or higher. The retained high QC must permit formation, and aggregation must succeed. |

For a single serviced vote the caller supplies the receiver state and pool at that
turn. A stage change during insertion must preserve verified votes in their proper
slots. The burst theorem derives custody from an empty pool and counts every
serviced vote. It assumes open receive gates, successful decoding and aggregation
of the actual batch in signer order. BLS authentication, original signing history,
network arrival and scheduling are interfaces.

Delayed Prepare recovery keeps the first acknowledged local view and, for
a committee with a positive fault allowance, the latest newer one.
The driver can attach the first local vote to the outgoing record at dispatch.
`PrepareReplay.retainedHead` and `dispatchPreserves` describe its origin and
preservation of the signing reservation. `DriverPrepare.loadedRecordBound`
checks any earlier signature with the same key and domain, requires a strictly
later reservation and leaves the latest signature check in force. On an
eligible R4 restart, `PrepareReplay.validRevive` and `packedRestart` cover
independent filtering of each original vote and the resulting collector order.
They assume an intact store, correct verification of the signed fields, an
unchanged local seat and the per-vote body and certificate checks.
`CompiledRecordCheck.decodedPrepares` instantiates the compiled decoder’s
signature check with the two exact Prepare preimages. Cryptographic
verification remains an input. The driver check matches source tokens
for these methods and the dispatch branch.
`PrepareReplay.packedSeed`, `packedIntake`, `packedReplace` and `packedFilter`
relate the interleaved vote vector to two separate collectors. `flatGlobal`
bounds the vector at 42 votes for the largest global committee, plus one
dispatched write. `pairQuorum` requires exactly one view and one value.
If both collectors are short, `pairCadence` alternates eligible local votes.
With a pending request, a short first collector, an eligible full newer
collector and successful aggregation and verification, `latestProgress`
shows that the next rebroadcast can send the newer QC without a restart.
Delivery and the survival of a common signed quorum remain assumptions.

`CertificateBitmap.checked` starts with the original signer bytes. For a
supported committee of up to 1024 members it checks width and padding,
derives signer positions in committee order and connects them to the key
lookups used to verify the aggregate. The global committee sizes of 4 through
31 validators in steps of three are within this representation bound.
`verifiedCount` relates byte population
to the compiled exact-quorum threshold. `honestBit` identifies an honest
member whose bit occurs in both accepted certificates under the fault bound.

The native replay uses separate fresh seven-validator kernels for Prepare and Commit.
Each proxy receives nine encoded votes, including a duplicate, a wrong-key signature,
a valid vote for a different execution result and an equivocation. Rust verifies the
BLS shares and resulting QC. Lean checks the observations after each input and
reconstructs each complete Norito Vote and QC frame for this fixture, including its
advertised layout, checksum, signer or bitmap, and the original signature bytes.
Generating a fresh capture runs BLS verification. To recheck a saved capture, run
`python3 scripts/formal/sumeragi_driver_replay.py --vote-capture FILE`.

### From a formed CommitQC to BlockApplied

The reducer records the certified height, block hash and execution result before
it has to possess the body. `CommitInstall.flushSafety` proves that each emitted
`CommitBlock` consumes a FIFO entry with its original QC and a stored body at
the expected height, parent hash and parent execution result. A missing head
retains the suffix. A mismatched head halts application. Given an available
prefix with distinct hashes, `flushProgress` identifies every emitted body.

`CertifiedApply.installedAgreement` lifts cross-view certificate agreement to
two receivers' installed tips. `CertifiedApply.applied` follows the original
body and QC through the persistence barrier and the node's FIFO to a matching
`BlockApplied` event and the Core's next applied height. It requires the
protected effect to be released, older heads to be serviced, and the live Core
to accept the worker's header and configuration.

The node routes each released `CommitBlock` to its execution scheduler.
`CommitApply.onlyAfterDurable` orders the matching local preparation, durable
append acknowledgement and publication for the same head. A publication retry
requires fresh preparation and preserves the durable append. `successfulTrace`
constructs the successful path for one head with arbitrary queued successors.
It requires service of the head and matching successful worker replies.
`CommitWorker.applyHead` derives those replies from successful backend calls
on the issued body and QC. `CommitWorker.appendRetry` shows that a failed
append retains the original head and queue suffix. When its retry becomes
ready, that same head advances if the new store call succeeds. The executor
thread processes its received operations
in order while its gate and completion channel remain open. The global worker
proof below derives all three replies from the executor and store models.
After a successful publication the thread first sends the clock floor of the
next block, a scheduling hint. `CommitWorker.messages_replies` proves that the
replies and their order are those of the plain sequence, and `hint_iff` that
only a published head sends a floor, for the height after it. A reply needs
the executor's answer about the floor to return.

`AppliedNotice.accepted` checks the next applied height without wraparound,
the header hash and height, and commitment at the tip or its immediate parent.
`atomic` proves every configuration write passes validation before publication.
A boundary update checks both ready slots and their authority. `rejected`
preserves the old applied watermark and configuration window when validation fails.

#### Agreement and progress through node feedback

`RouteFeedback.agreement` proves that two accepted notices at the same height
agree on the block hash and on the execution digest of their worker jobs.
It covers certificates formed locally from a delivered remote vote, wire, parent and status certificates,
checked sync entries and checked restart recommit. `RouteOrigin.checked`
recovers the honest members' signing history (`HonestCertified`) from the
aggregate preimage and bitmap under the scheduled committee, for an aggregate
verification the receiver ran (`RouteOrigin.HonestOrigin`). A cached
certificate is trusted through `RouteOrigin.CacheHistory`. A cache hit requires the same validated digest and
certificate kind. Starting with empty pending applications, `RouteInstall.Run.fifo`
proves that the installed certificates are exactly the emitted jobs followed
by the pending entries, across arbitrary modeled installations and body arrivals.
`RouteFeedback.Application.bound` identifies the selected worker event, its
check, durable acknowledgement and accepted header.
`CompiledRouteAgreement.feedbackOccurrence` gives the positional form: the
notice selected at a run index is the output of the worker at a specific
arrival index, and a route admitted the job's certificate at a reachable
state with exactly `k` earlier installations, where `k` is a position of the
job in that worker's delivery log (`RouteOccurrence.Run.deliveredAt`). The
model's validator is a free field. For an application whose validator is the
compiled `validate_height`, `feedbackAt` adds that the compiled window
accepted the notice. These results assume an
authenticated committee schedule, the honest-key signature origin, honest voting, faithful
body and worker observations, and the route-specific validation inputs.

`NodeApplication.immediate` and `NodeApplication.delayed` prove conditional
progress through the following transitions.

* A locally formed CommitQC installs the tip. On the delayed path the request
  must fit or already exist. Pruning retains the pending hash. Arrival of
  the matching authenticated body releases the original job. The proof
  assumes the pending entry and request survive other handlers until arrival.
* A covering persistence completion releases the protected action. Given
  service of the earlier worker queue, `WorkerEmission.emitted` produces the
  actual completion event and preserves the tail, including after finite
  append and archive refusals. The final calls must succeed on the same
  owner and enabled retries must run.
* Collection and selection pass that event to Core on the first local
  opportunity after the older local items. A due tick takes priority. The
  loop must reach enough turns without a due timer, with open gates and no
  intervening halt or publication recovery. `DriverFairness.eventually`
  proves dispatch if local opportunities recur. With one such opportunity
  in each group of `g` turns and `m` older local items, `bounded` proves
  dispatch within `(m + 1) * g` turns after collection. This counts loop
  turns, excluding time spent waiting for the body, persistence or workers.
* `TipWindow.Run` tracks outstanding QCs across all stages. It starts before
  restart recommit, with application at the checked tip. Each installation
  needs the consecutive ready height. Each earlier acknowledgement consumes
  the matching front. After exactly the older notices have been accepted,
  `headAfter` proves that at most one was outstanding before installation,
  the target is next, and its hash is still the tip or parent. The worker's
  store predecessor and Core watermark therefore coincide.
* Given faithful header and configuration projections, `AppliedWindow.Plan`
  characterizes validation in terms of epoch ranges, authority, slot
  compatibility and checked arithmetic. Acceptance advances the watermark
  once, preserves the window invariant and rejects a duplicate. At a boundary
  an awaiting Core selects the new configuration at view zero for the next
  height after the live tip. `HeightResume.pendingThenBoundary` covers
  reservation followed by rotation. The callback proof stops before restore
  and leaves the effects of anchoring and execution requests to their handlers.
  `CommitteeHandoff.successor` takes the committee, epoch, height and view
  chosen by entry. In a stable eligible receiver with empty pools, a serviced
  burst of distinct valid Commit shares forms its first QC at quorum, installs
  the certificate and extends the outstanding FIFO. The epoch identity binds
  its number and complete context bytes. Peer delivery, aggregation, restore
  of that receiver and service at the new height remain environment inputs.

`PipelineTiming.appliedFromInstall` bounds elapsed milliseconds starting at
installation. The caller bounds acquisition of the matching body, the covering
file acknowledgement, service of each older worker job, preparation, each
append or archive retry including its wait, final publication and collection.
The bound counts the actual older jobs and refusals. The local queue then
requires at most `13 * (m + 1)` turns for `m` older items. This follows from
the twelve timer slots when each due tick clears a slot and no new slot
becomes due before the next sample in the busy interval. Alternatively,
`appliedFromInstallCooldown` permits newly due slots when each busy turn
services a due slot and its rearm interval exceeds twelve maximum poll
latencies. Both bounds require an open loop, an unsaturated clock and a
latency bound per turn. A continuously due slot can starve the local queue.

`CommitteeCycle.boundaryCycle` and `boundaryCycleCooldown` connect the
timed application to the next committee. At the exact FIFO position for the
worker's notice, the callback selects the successor configuration for the
live tip or for its parent. The new receiver forms and installs a CommitQC
at view zero on its quorum-th serviced vote. The elapsed-time bound ends at
the predecessor's notice. Progress of the next round is measured in serviced
votes.

The native replay forms two CommitQCs from canonical BLS vote packets in fresh
seven-validator kernels. Both initially report committed height 1 and applied
height 0. The matching signed RS16 body reaches prepare, append, publication and
Core acknowledgement. The other body has the expected parent hash and a different
parent result. Its kernel halts with `SafetyRecordInconsistent`. Lean replays the
captured packets and operations, including request removal, the post-admission
body transition, the collected feedback head and rejection of repeat application.
Rust supplies body admission and the observed input selection. The capture
does not contain the individual deadlines. Lean reconstructs
the canonical header hash preimage and computes its marked BLAKE2b-256 digest
to bind both parent fields to the actual CommitQC. The native observation after
application reads the parent hash, execution result and epoch used for the next
proposal. The Rust harness
supplies successful execution-worker replies and checks the complete emitted
header, configuration, body and QC. Recheck a saved capture with
`python3 scripts/formal/sumeragi_driver_replay.py --apply-capture FILE`.

### Global Kura append, retry and recovery

`NativeApply.applied` follows a locally formed CommitQC across the persistence
barrier, the older FIFO entries, the forward execution worker and the live
Core. It derives the three worker replies on the same job. The prepared owner
retains the certified frame placed in the staging slot. Kura acknowledges a
fresh durable slot, State publishes that execution and Core advances the
applied height on the matching notice. The proof allows any finite number of
earlier refused appends. It assumes service of the older entries, a ready
retry, successful primitive operations and delivery to a receptive Core.

* `StoreAuthority.signers` derives the exact quorum and canonical bitmap index
  order from the receiver's vote pool. Historical membership, raw bitmap
  validation and aggregate verification connect this list to the store.
* `ExecutorPrepare` covers cold execution and matching retained execution,
  including reuse of partially encoded certificate parts.
  Fresh preparation assumes admission of a charged journal of network input
  hashes. `journalRefusal` and `journalRetry` show that failed admission
  preserves the encoded parts for a retry.
  `certificateRetry` reuses an admitted journal after a certificate refusal.
  The model takes allocation outcomes as inputs.
  `KuraAppend.appendIdentity_exact` proves that an eligible measurement
  retained through certificate attachment yields the same certificate-free
  projection as measuring during append. The proof assumes attachment
  preserves that projection and a shared pointer identifies one immutable
  frame. Metered, ineligible and unrelated frames use the original projection.
  `SealBound.original_from_install` characterizes the additional evidence for
  the ordered input root and routing context. Both the ordinary and staged
  installations check the proposal on the same exclusive borrow. That check can
  read the input root and routing hash from the owner's private cells, filled by
  the static checks of the same borrow. `inputVerdict_exact` proves that the
  verdict stays the one of the full traversal. The seal
  must retain the certificate-free attachment, and the lookup immediately
  before certification must return the witness measurement under the current
  cap and meters. Clone and mutable access discard that attachment.
  `certify_invalidated` shows that remeasurement can supply a wire identity
  while leaving the original-input bit clear.
  `certify_skipInputs_iff` also requires the same certified allocation,
  eligible wire lookup, unmerged external inputs and an unmetered root
  without a layout guard or prepaid validation. The correspondence relies
  on stable memoized external intent hashes and the fixed routing codec on
  this domain. `appendCommitments_exact` keeps all auxiliary checks live.
  `validate_without_preparation` proves equality of the complete validation
  result, including preimage refusals and a separate later wire lookup.
  `KuraAppend.restageIdentity_iff` characterizes when repeating prepare can
  keep a successful append measurement. The slot must retain the same key
  and allocation, and the eligible prepare must agree with its receipt.
  `restageIdentity_sound` traces that receipt to a fresh successful write
  of the same frame under the original QC's block hash. An already stored
  answer cannot create a receipt. Publication still checks durable custody.
  Forward preparation can submit the certified allocation to the parent
  cache before staging. This leaves the staged key, owner, reply, State
  visibility and notifications unchanged. Each decoder mode needs its own
  successful strict check. A reader independently obtains the durable source,
  checks funding and registry identity, and compares the entire image including
  the certificate. Reusing the published graph requires the same allocation.
  A miss uses the original decoder. `ExecutorPrepare` leaves cache scheduling
  and retained charges outside the model. Progress assumes that a reader
  waiting for an in-flight check returns.
  `KuraAppend.appendOutputMerkle_exact` proves that append may reuse the output
  Merkle check from the eligible receipt. Witness verification establishes
  validity of every cached leaf and internal node (`PreparedIdentity.nodes`),
  and certificate attachment preserves the checked tree. Append still checks
  output structure and compares the certified input and output commitments.
  Both unmetered paths read the input commitment from
  the checked header root and entrypoint count. Metered append runs the full
  Merkle validator.
  `KuraAppend.SealBound` covers the seal-bound route of the output checks
  (`StateBlock::bound_seal`). Finishing, the prepare witness check, commit
  authorization and the attachment check may skip the complete
  `validate_execution_outputs` when an unmetered measurement of the very block
  equals the locally minted seal's proposal and certificate-free identity within
  the frozen wire limit. `bound_complete` derives the complete verdict.
  `verified_exact`, `verifyWitness_exact` and `sealAfterAttach_exact` prove each
  Rust order returns exactly the original result, refusals included.
  `fromValid_measures` proves that the original attachment measurement
  satisfies the measurement law under the current archive cap, including
  when the cap has changed. The Rust correspondence assumes the same
  immutable block. Clones and mutable borrows discard the measurement.
  Witness verification keeps its separate identity across certificate
  attachment and still checks the State seal, World and captured witness.
  `validatedSealWith_receipt` covers the append-receipt revalidation.
  `verifyWitness_nodes` supplies `PreparedIdentity.nodes` on either route. The
  laws assume a single seal mint after the output setter accepted the value
  under write-once limits, and checks that read only certificate-free wire
  values. The driver checks pin the block-start capacity capture and both C10
  helpers. When a signed runtime foundation selects lifecycle output,
  coverage starts with the first ordinary block. The original genesis
  overlay omits it. The proof treats the frozen limits as given
  and assumes the producer and validator use the same limits throughout.
  The frozen limits must cover C10 results while the service is
  selected or any registered C10 contract profile or trigger remains.
  The laws also assume a measurement that rechecks every cached internal
  node and the current archive cap, and collision resistance of the executed
  wire hash.
  `NativeApply.Ready.checked` derives the frame checks from
  encoder consistency, the executed commitment and the original proposal.
  On a divergent local result, `NativeApply.divergence` preserves the previous
  staging slot and halts dispatch before append.
* `ExecutorPublication.publicationAgreement` proves that two successful
  publications for locally formed CommitQCs in one authenticated domain agree
  on block hash and execution result under the honest signing rules. This
  holds across views and arbitrary prior calls on each retained owner.
  `atMostOnce` bounds metadata finalization, State visibility and notification
  separately for that owner.
* `ArchiveRetry.appliedAfterCaptures` covers any finite sequence of recoverable
  archive failures after State becomes visible. Each retry waits for its own
  release signal or deadline. `ExecutorPrepare.pendingMatches_iff` requires a
  published live execution with the same header, availability, source and QC.
  Its staged block must share the event block's allocation. Successful capture
  reaches Core acknowledgement with one durable append, one State publication
  and the original queue suffix.

`CertifiedStore.applied` specializes the CommitQC-to-Core proof to the global
block store. `durable_iff` characterizes the worker's successful append reply.
`durableSource` traces that reply to an existing certified body, matching wire
bytes or a newly confirmed marker. An existing height must restore the same
body and full QC. At the next height,
`KuraAppend` checks custody, historical authority, the original proposal,
the execution commitment and the certificate on the staged block. The disk
adapter receives that checked frame. A concurrent append can move the disk
lookup onto the retry path even while the outer check selected a fresh append.

The driver source check follows `install_source_outputs` into both setters.
The staged setter joins indexed leaf construction with validation of the
actual rows, policy and limits. Lending a projection requires the original
collections, all slots and the checked tree cache. Missing transcript storage
can retain the validated tree and retry result encoding. Other misses return
to the ordinary setter. Both paths must measure the same canonical
certificate-free execution wire.

Witness preparation may borrow the ordered map entries during that measurement.
Each entry supplies both framed bundle fields. Staging adds the vector count
and element lengths. Reuse requires the untouched recorder copy, the same
inventory and quota owner, matching count, archive limit and address domain,
and a complete compact encoding. The hash still covers the actual reads,
completed writes and batches. A miss uses the typed writer. A worker may
compute this hash while State reads the same immutable wire. The witness exists
only after both threads joined and the source check passed.
`SealBound.verifyWitness_exact` takes the witness observation as given.
Equality of the two encodings remains a native codec obligation.

The ordinary proposal writer encodes the original external prefix. A fresh
unmerged transfer proposal can reserve four contiguous ranges. Each must be
filled from its typed entries at the measured width under the same codec
bindings before the writer completes the header and checksum. A miss uses
the ordinary writer. Comparison checks each borrowed range against its typed
encoding and the entire versioned frame including both absent options.
These are native premises of `NativeApply.FrameInputs.payload` and
`KuraAppend.matchesProposal_iff`.

At append, `storeWithComparison_exact` covers reuse of the compared payload.
`storeWithResult_exact` covers the result bytes kept since installation, and
`proposalVerdict_exact` the comparison made at that time on the same pinned
payload. That the kept bytes equal the typed result encoding is a codec
obligation, checked by native tests.
`StoredTranscript.render_exact` proves the compact singleton value has the
ordinary bytes when the writer reuses the first value's enclosing lengths.
It takes the canonical field spans from the codec. The Rust checks establish
the fixed account and hash widths, matching asset and witness bytes, and
equal total extent of the five framed quantities. Extraction of the spans
and the correspondence of typed fields to Norito remain codec obligations.
The enclosing writer emits each original ordered key, the certificate and
the complete block checksum.

`KuraDurability.store_existing_bytes` proves retry identity given a binding
wire digest. It checks both index observations, length, count and header hash,
including the sidecar read for an evicted slot. A fresh append takes the next
writer-locked slot. Ordinary publication synchronizes data, hashes and index
before the marker. On Apple platforms `fsync` hands these writes to the drive,
the staged marker's `F_BARRIERFSYNC` orders them before its name and its
directory sync flushes the drive, so a visible marker implies
durable block data and success implies both. A staged marker found from an
earlier attempt is flushed to the drive before its rename instead. A marker write's file barrier is an observation that the
published data is durable. A fresh Unix write discharges it with the barrier
already issued on the same single-link inode before the rename, unchanged
since. A retried temporary, restart and stage recovery repeat it. If
publication reports an error, a matching marker must survive file sync, parent
directory sync and a second read. Strict writable
reopening also confirms an existing tip before adopting it. `KuraReopen`
renders the same statement sequences it interprets for the clean tip, prefix
audit and staged replacement. `unconfirmed` rules out even starting promotion
on failed confirmation. `recoveredTip` connects a recovered append to a later
successful reopen when the marker remains stable. The source gate checks
these sequences and pins their enclosing Rust branches.

A large body can be in the journal before its certificate exists.
`KuraDurability.finish_exact` proves that the append then leaves the header, the
body and the certificate field in the file, with nothing in between.
`finish_own_frame` identifies this body with the certified execution. It takes as
a hypothesis that the certificate-free length and hash bind the two frames in
question. `early_body_unreadable` proves that readers see the same data file as
without the early body. The Rust owners in `kura/early_body.rs` are checked by
hash and not translated: the reservation above settled journals, the comparison
before the append, and the refusal of every later append after a failed sync.

`CertifiedStore.freshProgress` derives append success from a checked staged
frame, consecutive height and successful journal, marker and index operations.
`scheduleRetry` ties retry readiness to the original State writer's release.
`appliedAfterRetries` follows any finite sequence of refused appends. Once a
ready append succeeds and State publication returns the expected configuration,
the original head reaches Core application and the queued successors survive.

These proofs assume serialized normal worker returns, faithful projections
of immutable owners and configuration, authentication, codec and digest
binding, a consistent initial prefix, exclusive writer observations and the
platform's sync guarantees. Execution, State visibility, archive operations
and staged body promotion supply native observations. Panic recovery, lost
replies and indefinite refusals are outside the progress result. Rust token
comparisons and reviewed caller hashes tie the models to the implementation.
Whole-program Rust refinement remains open.

`NativeApplyControls` supplies a concrete model witness for the worker
premises, including a failed first directory sync and successful confirmation.
Changing the QC bytes, result digest or confirmation prevents append.

`CrashApplication.acrossCut` covers process loss before the new marker, after
durability, after State visibility and after notification. Restart from an
authenticated State image skips its existing prefix and replays the missing
strict Kura suffix. A second restart recovers the same logical prefix and a
stale application notice is rejected at the recovered watermark. The proof
assumes a consistent image, confirmed stable marker and faithful historical
reads. The restart source checks cover both the signed-genesis identity
and the original Taira testnet adoption identity in `node.rs`. For Taira,
`anchorOk` assumes that the historical and current decisions, adoption
checkpoint, snapshot root and original tip have already been authenticated.
An adopted store cannot restart from genesis. Isolated Taira replay uses
temporary storage with its own lane frames, without FASTPQ extraction.
The snapshot must be newer than the last archived block and have a certified
successor in the copy. The source checks bind these guards in
`prepare_genesis`, `prepare_restored` and `IsolatedSource::admits_archived_suffix`.
The executor source checks bind instance selection and the physical archive
checks in `certified_chain/taira_resume.rs`. The theorem assumes that the
successor is available and authenticated. It does not certify a migration
or any validator store.

`CrashFeedback.beforeMarker`, `acrossDurable` and `visiblePending`
tie the cuts to the actual worker append or archive refusal. `notified` ties
stale refusal to the specific event the driver selected. Replay may repeat
physical execution or notifications.

The joined native replay takes a fee-paying settlement from Queue through
signed availability. Rust signs and verifies the proposal and first Prepare
with their original admissions and refuses a one-bit change to the result.
The Lean trace starts with canonical BLS Commit votes and carries
the locally formed QC through delayed body delivery, refused and retried
append, Kura readback, State publication and Core acknowledgement. Lean
re-encodes the votes and QC, derives the signer bitmap, hashes the QC and
header, and checks the captured storage and feedback identities. Recheck one
capture with `python3 scripts/formal/sumeragi_driver_replay.py --joined-capture FILE`.

The separate crash case repeats the worker commit before Core receives feedback.
It requires the same applied configuration without increasing the execution
reservation, then discards the Kernel before it consumes `BlockApplied`.
Strict Kura opens a copy of the stopped journals and selects the durable prefix.
Rust checks each frame against that prefix and cold-replays it into a new State.
Core starts at the paid tip after the production installer verifies the reopened
safety record, installation log and store identity without a fresh-key assertion.
The reopened body store still holds the paid body. The driver restores custody,
reissues the lost prune at the applied height and releases the body while Kura
retains the same signed frame. Rust checks the original transaction, receipt,
balances, burned fee, roots and next parent. A saved trace omits this restart case.

The separate Core library test
`funded_queue_payment_survives_kura_crash_cuts_refusal_and_replay` takes a
Strict copy after the payment is durable at height 2, while State remains at
height 1 and Queue retains the admission. It finishes the original publication
for comparison, drops the worker and replays the earlier copy. The signed
frame, fee, balances, membership and roots must agree. This earlier crash cut
is a Rust test outside the joined Lean trace.

The storage replay prepares one certified execution, holds a State writer to
refuse the first append, releases it, appends, repeats the append and publishes
State. Rust reads the stored bytes through an independent journal handle. Lean
checks the three heights and the block, result, QC and complete wire identities
at each step. Recheck a capture with
`python3 scripts/formal/sumeragi_driver_replay.py --store-capture FILE`.

### Rust consensus trace conformance

The replay runs two deterministic executions of the sans-IO Rust Core at height one.
In the first, a validator persists a timeout and restarts. It executes a delayed
view-zero proposal, preserves the timeout fence, and subsequently installs the view-one
commit with the other three validators. In the second, the first leader is silent for
the whole execution. The three running validators form their own exact quorum and install.

The Rust observer records original Prepare, Commit and Timeout shares, verified QCs and
TCs, the intact restart and each installation. It compares the shares against the
fixture signer's complete log for the height, and checks the installed block hash and
execution result. The Lean decoder turns the captures into literal event lists.
The kernel checks each signer's history, certificate signer bitmaps and causal order,
then instantiates `Trace.verifiedFinality` and `Trace.verifiedSilentFinality`.
Agreement between installations follows from the general certificate agreement theorem.
Each live peer must have its own installation row within 60,000 simulator milliseconds.
The observer, trace decoder, simulated cryptography and instant persistence are the
implementation interfaces exercised by these two examples. To recheck saved exports,
run `python3 scripts/formal/sumeragi_replay.py --captures RESTART SILENT`.

A separate Lean generator computes quorum sizes, signer-set acceptance and eligible
leader rotation, including demoted slots and views at the unsigned counter boundary.
The Rust conformance test compares these vectors with the topology and each of the
Prepare, Commit and Timeout certificate verifiers. The cases cover all ten supported
global committee sizes and additional development sizes.

### Public multilane consensus

| Theorem under `Sumeragi` | What Lean checks |
| --- | --- |
| `Lanes.commitMergeValidity`, `Lanes.rangeAgreement` | With execute-before-vote at the global height, every global CommitQC has ordered, checked lane references. Independent authenticated reads of a range agree on every native block hash and result, including intermediate frames. |
| `Lanes.globalPrefixAgreement`, `Lanes.noRepeatedHeight` | From common global and native anchors, honest global histories agree on each global value and its expanded sequence of inputs through their common height. Subsequent merges of one incarnation have disjoint native height ranges. |
| `Lanes.staleHasNoInputs`, `Lanes.oversizedHasNoInputs`, `Lanes.admitUnique` | Stale frames, and fresh frames whose input-slot cost fits no global block, supply no execution inputs. The appended suffix preserves the first admissible carrier of each work identity and excludes work already present among the direct inputs. |
| `LaneLiveness.certifiedLaneMerged`, `LaneLiveness.frontierBy` | A live native committee installs the target height. After handoff of its readable prefix, the global frontier reaches the target within `gap × lanes` global commits under the finite service assumptions below. |

Each lane incarnation has its own authenticated genesis and Sumeragi execution.
The safety proof uses unique hash openings, deterministic routing and admission on
the parent state, and an authenticated live record per lane number. A four-validator
witness certifies two distinct native batches and merges them under a third, global
CommitQC. The batches share a transaction which occurs once in the expanded block.

For `Lanes.admitUnique`, a successful expansion seeds the duplicate index with all
direct work. Rust skips hashing a refused direct input. In that case
`Expansion::apply` retains the original proposal and its refusal, and static
validation stops before execution or a vote. The partial index therefore supplies
no replay witness. The Rust tests `merge_never_hashes_a_refused_global_input`
and `merge_retries_the_original_alignment_fault_after_a_local_refusal` check
this boundary. A lane candidate that fails its own checks before hashing
contributes no identity and cannot suppress a later admissible carrier.
A local refusal defers the merge. The Rust tests
`merge_never_hashes_a_lane_candidate_before_its_own_checks` and
`merge_identity_index_preserves_first_admitted_work_without_rehashing_carriers`
check these cases.

For the progress bound, `gap` is the number of native heights still to merge and
`lanes` counts the active entries in the builder's rotation. The target incarnation,
its slot and the active order must remain stable for the window. Global heights must
have work and satisfy the per-height consensus assumptions. At each still-needed
first slot, the winning proposal must originate from the rotating builder, its next
contiguous frame must be readable and fit the full input-slot capacity, and the per-lane
merge limit must allow a frame. A frame's cost is its input slots: its inputs or its executed
bytes in slots, whichever is larger. Rust merges a fresh frame whose cost exceeds the capacity
without effect, so every readable frame meets the fit obligation; that correspondence is
checked by tests, not proved. Rotation alone cannot force a winning proposal to
include a lane. A stale frame moves the frontier even when it contributes no inputs.

`LaneLiveness.packed` takes the slots that the local builder reserves for direct
work in one proposal request. `LaneLiveness.directReservation` is the larger of
two queue samples: ready work routed to the global chain, and `b + 1` slots for
a positive number `b` of ballots. The first positive-cost frame can use the full
block. With a reservation of `r` slots, later positive costs must keep cumulative
use within `max(0, capacity − r)`. Sampling ordinary work never reduces the
reservation for ballots (`LaneLiveness.keepsBallotPartition`). Zero-cost frames
can still advance when the first frame exceeded the reduced target, as
`LaneLiveness.firstThenStale` proves. `Liveness.Witness.ballotReservation` covers
a two-ballot sample in an eleven-slot block, alone and with ordinary work. The
model assumes both samples and the readable frame list after the view's read
limit. The progress bound holds for every reservation and gives no inclusion
guarantee for ballots or ordinary work.

The bound starts after handoff and is measured in committed heights. Storage and
network timing, Rust refinement, transaction acceptance and consensus of independently
signed data space roots lie outside these multilane theorems. [Multilane protocol](../../specs/sumeragi_lanes.md#44-why-this-is-safe)

### Signed RS16 payload availability (DA/RBC)

The broadcast under verification is the signed `PayloadManifest` / `PayloadChunk`
path in §12.8. Each receiver starts from an independently selected block hash and
height configuration. Its first delivery event is the local issuance of
`AvailableBody`. A durable body write and consensus certification are later events.
The results below use the namespace `Sumeragi.Availability`.

`Primitives.payloadHash` is `H(b"sumeragi/payload" ‖ payload.as_slice())`.
Each scheme's `Crypto::hash_payload` must agree with `preimage::payload_hash`
on both cold and warm owners. Only the native hash of the admitted immutable
bytes may fill the memo. Clones share those bytes. Decoding and detached
mutation start without a memo. The author checks funding and length separately.

`ordered_rows` assigns independent checks to the same verifier. Workers join
before the caller consumes each window in signed order, computing any missing
result locally. A failure stops new assignments. Earlier checks can still
finish and the lowest failing index determines the error. A successful window
drains every slot it used before reuse. This assumes deterministic operations
and returning workers. While workers check the row signatures, the calling
thread may hash the payload. `verify_table` returns that digest uncompared, so
every table error still precedes a payload error.

| Theorem | Guarantee |
| --- | --- |
| `Acquired.authenticatedRow`, `Frontier.cached_guard_iff_ready` | Every counted row came from an actual admitted chunk matching the original author's signed coordinate, length and digest. On every such history the receiver's cached readiness check succeeds exactly when **each** stripe has at least `k` distinct rows. |
| `NativeFrontier.calls_guard_iff_ready`, `NativeScan.scan_bound` | For any validated layout and interleaving of fresh rows, duplicates and refusals, the Rust-derived guard on the flat buffer passes exactly at per-stripe readiness. Across one acquisition the suffix scan inspects each flat slot at most once. |
| `NativeBroadcast.eventuallyEnabled`, `NativeBroadcast.eventuallyDelivered` | Sufficient authenticated row service eventually enables the Rust-derived guard on every remaining collecting state. A correct decoder, funded reconstruction when that guard passes, and funded sharing then yield eventual delivery of the original payload. |
| `Delivered.regeneratedRow`, `Delivered.zeroPadding`, `payloadAgreement` | Reconstruction checks even the missing data and parity rows against the ordered table, verifies terminal zero padding and binds the exact payload bytes to the header. Two receivers completing the same requested block agree under header and payload hash binding. |
| `Custody.integrity`, `Custody.agreement` | Network acquisition, original authoring and storage restoration bind the same bytes for a given block hash. A single mismatched re-encoded row prevents restoration. Signing retries preserve the original payload and every completed signature. |
| `Interpolation.nativeRowRecovers` | For every field and every polynomial of degree below `k`, the Lagrange coefficient formula used for a missing symbol recovers its original value from any `k` distinct consistent evaluation points and their correct inverse-product weights. |
| `SystematicWeights.weight_correct`, `WeightBasis.geometric_combine` | On distinct geometric points in characteristic two, the systematic weight recurrence computes every inverse denominator. Using those weights to replace erased data coordinates with the first available parity coordinates gives exactly the symbol combination used by the decoder proof, including an all-parity basis. |
| `WeightWorkspace.replace_ready`, `WeightWorkspace.recover_with_workspace` | Starting with arbitrary weight-buffer contents, the indexed seed and compaction writes put the correct weight in every selected slot. Reading the resulting buffer recovers each missing systematic symbol from its stripe's polynomial samples. |
| `Encoder.fits_shape`, `packed`, `codeword`, `rows_eq` | For every positive payload that fits the checked protocol geometry and funded buffers, the producer packs contiguous systematic bytes and fills the terminal suffix with zeros. Each symbol column of the resulting data and parity rows lies on a polynomial of degree below `k`. Scalar, NEON and AVX2 produce identical rows. |
| `Backend.last_row_recovery` | If one stripe is one row short and all others suffice, the decoder returns no payload. After admission of one fresh original row in that stripe, its next funded reconstruction returns the original bytes on the scalar, NEON and AVX2 models. |
| `Backend.totality` | Once any receiver delivers, every peer in a finite group eventually delivers those same bytes when it receives enough authenticated rows and funded worker turns. Each peer can use a different decoder backend and receive a different set of rows. |
| `Broadcast.interleavedRow`, `Broadcast.burstLossBound`, `Broadcast.boundedLossOfBurst` | Sending each column across all stripes places successive rows of a stripe exactly one stripe count apart. A single burst of up to `parity × stripes` lost row messages fits the per-stripe repair budget. The surviving sends must reach funded receiver turns. |
| `Broadcast.boundedLossRowService`, `Backend.certifiedRepair` | A CommitQC identifies a live honest historical holder under the Prepare and persistence rules. If such holders retain and successfully reopen the original codeword, each requester may miss up to the parity count of the holder's sends **per stripe**, including systematic rows. With funded worker service, receivers using scalar, NEON or AVX2 each issue the restored payload and all hold it by a common finite cut. The holder re-encodes the retained bytes with its own scalar, NEON or AVX2 backend. |
| `Neon.combine_eq_scalar`, `Avx2.combine_eq_scalar` | With the modeled intrinsic semantics, vector loads, shuffles, stores and scalar tails return the same whole row as the portable implementation. This includes shorter-than-vector rows, zero coefficients and partially filled final vectors. |
| `ScalarDecoder.checked_iff`, `ScalarDecoder.eventual_delivery`, `ScalarDecoder.totality` | The two-pass portable model computes each missing systematic row, then regenerates parity from those results. Its successful return is equivalent to the custody output predicate. Eventual delivery uses the concrete decoder and requires authenticated row service and funded worker turns. |
| `ScalarWrites.combine_writes`, `ScalarWrites.kernelWrites` | For any protocol-sized basis, the portable kernel writes the expected little-endian word at each column. Both scalar loop orders handle arbitrary initial destination bytes and zero coefficients. |
| `WorkPartition.write_isolated`, `WorkPartition.selected_coefficients`, `WorkPartition.parity_coefficients` | The native workspace splits into three disjoint k-word slices and an m-by-k parity matrix. All scratch writes stay inside their region, preserve any caller-supplied suffix, and supply the proven coefficient computations. |
| `DecoderReturn.payload_offset`, `DecoderReturn.validOutput_iff` | The stripe visitor copies the same offsets as Rust. `RowSlices.chunk_at`, `row_bounds` and `data_slice` prove that flat chunk indices address bounded, correctly sized rows and that the first k rows are exactly the systematic slice, including in a short terminal stripe. It returns the specified payload exactly when every regenerated commitment and received row agrees, the requested bytes exist, the remaining bytes are zero, and the caller accepts the payload hash. |
| `KernelLookup.byteMul_correct`, `KernelLookup.nibbleMul_correct`, `WordProduct.referenceMul_eq` | For every pair of 16-bit words, constructing and reading either native table layout gives the same product as the widened bit-serial reference. This includes the high bit that triggers polynomial reduction and every little-endian nibble position. |
| `KernelRow.combine_correct` | For a complete symbol column and correctly represented interpolation coefficients, reading the selected rows' little-endian byte pairs and XOR-accumulating either table product gives the decoder's `Codec.combine` value. The field interpretation must preserve one, XOR, the multiply-by-`x` reduction and byte packing. |
| `KernelDecoder.returnedCodeword`, `KernelDecoder.eventuallyDelivered` | Given the native copy, shape, coefficient, word-write and return obligations, any successful decode at threshold produces a codeword, even for a faulty author. An authentic original encoding, binding row hashes, sufficient row delivery and fair worker service give eventual delivery of the original bytes. |
| `FieldCycle.covers`, `FieldArithmetic.initialized`, `field_mul`, `field_inv`, `field_pow` | The generator visits every nonzero 16-bit word exactly once per period. The constructor initializes both 65,535-entry exponent slices and all logarithm addresses. Every native reader agrees with the concrete word field, including zero branches and indices crossing into the second slice. |
| `FieldWeights.compute_selected`, `FieldWeights.compute_parity` | The checked lookup operations and the ordered weights from a correctly sized workspace produce every interpolation coefficient for a missing systematic or parity row. Previous scratch contents are arbitrary. |
| `FieldDecoder.ready_of_return`, `returnedCodeword`, `eventuallyDelivered`, `totalityAfterDelivery` | Over the concrete word field, a successful decode implies at least `k` distinct rows in every stripe and yields a codeword. A fairly served receiver of an authentic encoding delivers the original bytes. After one valid delivery, every peer in a finite group with sufficient rows and worker service eventually delivers the same bytes, even with a faulty author. |
| `Codec.recovers`, `Codec.eventuallyDelivered` | The model checks distinctness of all 32 native evaluation points and injective little-endian byte packing. The first `k` occupied coordinates form an interpolation basis. Under the native per-symbol operations specified in `Codec.Decoder`, both decoder passes recover the original byte rows. This discharges the erasure-recovery premise for receiver progress. |
| `Progress.eventuallyDeliveredWhileRunnable`, `Progress.issuanceUnique` | Given a verified original encoding, sufficient authentic rows in each stripe and service for enabled reconstruction and sharing, a retained acquisition issues the original bytes exactly once. Delays and temporary resource refusals can be arbitrarily long. |
| `CompletionQueue.no_second_acquisition`, `batch_retirement`, `retry_eligible_iff` | An authenticated body completion retires queued acquisitions for its complete source. A subsequent request is suppressed while a matching local completion passes Core’s current want, height, instance, configuration and funding-pool checks. Once the last acceptable completion leaves the FIFO, a fresh request is eligible for ordinary scheduler admission. |
| `NativeBroadcast.totalityAfterDelivery`, `NativeBroadcast.pairTotalityAfterDelivery` | Even with a faulty original author, one successful acquisition establishes a codeword matching the entire signed table. Every receiver in a finite group eventually delivers those bytes if it receives enough distinct rows per stripe and its worker serves the native guard and sharing step. The two-data, one-parity theorem supplies its own concrete decoder. |
| `Broadcast.commitHolders`, `Broadcast.certifiedPayloadAgreement`, `Broadcast.certifiedRepair` | Under the honest Prepare and ordered persistence rules, a certificate for a non-genesis block implies at least `n − 2f` distinct honest validators had durable custody. Certified deliveries agree across views. A live quorum intersects those holders. If a retained holder fairly serves the systematic rows and the receivers get worker service, all requesters in a finite group eventually obtain the certified bytes. |

At the receiver, progress requires funded access to the original job and actual row
delivery. A certificate establishes custody **at signing time**. Later retention,
repair bandwidth and worker admission are separate premises. Under selective withholding
one receiver can finish while another polls forever. `NativeBroadcast.withheldGuardClosed`
proves that if one stripe permanently receives fewer than `k` distinct coordinates, the
receiver's native guard stays closed at every turn, however many rows the other stripes
receive. The checked executions
`Sumeragi.AvailabilityExample.eventualRetryDelivery` and `selectiveDelivery` use the
same signed table and include parity-only recovery, duplicate input and resource refusal.
The model provides eventual delivery with these premises. A wall-clock bound for
consensus still requires the timing assumptions above.

Run the focused proof target, check the native rules and replay fresh acquisitions
from the repository root.

```sh
(cd formal/lean && lake build Sumeragi.Availability && lake env leanchecker Sumeragi.Availability)
python3 -B scripts/formal/sumeragi_contract.py --check-availability
python3 -B scripts/formal/sumeragi_availability_refinement.py --check
python3 -B scripts/formal/sumeragi_weight_refinement.py --check
python3 -B scripts/formal/sumeragi_workspace_refinement.py --check
python3 -B scripts/formal/sumeragi_encoder_refinement.py --check
python3 -B scripts/formal/sumeragi_return_refinement.py --check
python3 -B scripts/formal/sumeragi_scalar_refinement.py --check
python3 -B scripts/formal/sumeragi_avx2_refinement.py --check
python3 -B scripts/formal/sumeragi_neon_refinement.py --check
python3 -B scripts/formal/sumeragi_kernel_refinement.py --check
python3 -B scripts/formal/sumeragi_field_refinement.py --check
(cd formal/lean && lake env lean --run tools/AvailabilityFieldTables.lean)
python3 -B scripts/formal/sumeragi_availability_replay.py
```

The [whole-daemon test](../../integration_tests/tests/support/rs16_last_row.rs) exercises
the service hypothesis on a certified transaction. An observer receives exactly one
row fewer than its terminal stripe needs and then receives a single parity row.
The audit binds both observations and the applied result to one process and acquisition.
[Run the daemon tests](../../integration_tests/README.md#signed-rs16-data-availability)

Run `python3 -B scripts/formal/sumeragi_daemon_replay.py` to check the observed
order of admissions in the nine retained last-row recoveries. With
`--transcript FILE`, the same command reads a fresh exact passing daemon test
captured with `--show-output --color never --test-threads=1`. Replay requires
one matching successful test result, its captured output, its name in the
success list and a consistent summary. The clean exit count must follow
the final recovery in that output. The nightly proof passes ten files after
`--transcript`, starting with the four-validator hold and ending at 31.
Each hold must identify the expected committee and account for every validator
and both observer boots. The replay compares the observer's original JSON audit
events with the independent certificate, payload and result expectations. Log
offsets identify which admissions preceded release. For each capture the Lean
kernel evaluates the Rust-derived readiness counter through every admitted
coordinate. It must stay closed through the entire held prefix and open on the
single terminal parity coordinate. This replay uses slot occupancy. The native
test verifies row authentication and the applied State, and the separate
signed-acquisition replay checks byte-level reconstruction.

The source check uses the pinned Rust compiler to match the constructor,
preparation, admission, completion and reconstruction methods. It translates
the cursor constants, index arithmetic, increments and comparisons into Lean.
The proof checks the flat slot address and the suffix slice used to count each
subsequent stripe. Even a stripe at which the loop stops early is scanned at
most once. This bounds the readiness scan alone. Authentication, allocation
and decoding are separate operations. Index arithmetic assumes the slot table
fits in `usize`, as checked by the Rust layout constructor. The proof takes
signature verification, row binding, and allocation outcomes as inputs.

The Rust fixture uses test signers and the production acquisition and allocation
paths. Its 19-byte payload spans two stripes, each requiring two distinct rows.
Four admitted rows split one and three leave the first stripe short. Retrying
one refused systematic row brings the first stripe to its threshold.
The subsequent funded reconstruction returns the original payload using a parity
row to recover the missing data. Lean computes all six row openings from the
original bytes, including parity and terminal padding. In the other direction,
Lean recovers the missing first data row from its surviving data and parity
rows. `CompactPair.recoverWord_correct` proves that recovery inverts the
encoder's parity formula for every pair of 16-bit symbols.
The elaborator parses the trace into literal observations. The Lean kernel
checks the result and both native counters after each push. At every poll it compares
the extracted guard on the flat buffer with a separate count of distinct coordinates in each stripe.
`Trace.checkedRepair` proves that the admitted rows satisfy the general `Ready`
predicate and reconstruct the 19 delivered bytes followed by one zero padding byte.
The same command checks a second native capture with all nine ways to omit one
row in each stripe. Each acquisition polls after three admitted rows, then
receives the fourth row and returns the original bytes. Lean checks the nine
choices, the actual row bytes, both poll outcomes, all six regenerated rows and
the terminal padding.
For this two-data, one-parity layout the concrete recovery proof also covers
arbitrary-length rows of complete 16-bit symbols. Receivers reconstruct the same
two data rows from any two distinct coordinates of the same encoded stripe.

`PairRecovery.ready_of_decode` proves that successful decoding requires two
occupied coordinates in every stripe, even for untrusted input.
`PairRecovery.eventuallyDelivered` uses the same concrete decoder as the
nine-case replay. For any number of stripes, authentication of the original
encoding, binding row hashes, sufficient row delivery and fair worker service
give eventual delivery of the original payload. Each stripe may lose a different
coordinate. After one valid delivery, `PairRecovery.totalityAfterDelivery`
proves that any finite group of fairly served receivers of the same broadcast
eventually delivers those bytes, even for a faulty author. The first delivery
establishes the original codeword by checking every signed row commitment.
The Rust decoder uses its own interpolation and backend kernels.
The native replay checks correspondence for the captured layout and inputs.
Use `--capture FILE` for a saved retry trace or `--pair-capture FILE` for the
nine erasure patterns.

The field proof covers interpolation, the systematic seed and ratio recurrence, and the weight
update after erasures. It proves that each accepted decoder candidate forms a codeword. Applying
the weight proof to the compact decoder uses the source-derived seed, read and write indices.
Each retained row reads its original weight before another write can replace it. An all-data
stripe copies its systematic rows and skips weight setup.

For symbol products the source checker matches the complete Rust table constructors, scalar
lookup methods and test-only reference multiplier. Lean proves that each populated entry
is the XOR of its selected coefficient powers. Reading two byte entries or four entries
per result byte yields the same reduced 16-bit word.

For coefficient generation, the Rust source checker matches the table constructor,
its three readers and the complete `interpolation_row` fold and zip. Lean proves
the generator's exact period from its return at 65,535 and the four proper-divisor
checks at 65,535 divided by 3, 5, 17 and 257. This gives a concrete field for the
decoder proofs. The executable check walks both halves of the exponent table and
verifies every nonzero inverse against the bit-serial product.

The compact workspace proof uses the source-derived splits for the node, weight,
coefficient and parity regions. The byte-range proof connects the flat buffer to
the per-stripe row views. The return checker matches the complete Rust reconstruction
function and extracts its row rejection and padding predicates. A successful return
checks all rows, including parity that never arrived. It copies the payload and verifies
the zero suffix against the same reconstructed bytes.

The two-pass decoder uses the proven field coefficients and scalar byte writes. It copies
the selected inputs, fills missing systematic rows and then regenerates parity. The NEON
and AVX2 proofs derive the byte position and value for each vector store and scalar tail.
Replacing the scalar kernel in both passes preserves the checked payload. The proofs assume
the modeled machine intrinsics, Rust slice ownership and pointer behavior, and correct
compilation on the selected CPU. Signature verification and hash
binding are cryptographic assumptions. The source gate tracks reviewed Rust items,
and native tests exercise acquisition, withholding and erasure patterns. [Protocol and custody rules](../../specs/sumeragi.md#128-payload-availability-mandatory-signed-rs16-custody)

## FASTPQ and native AMX safety and liveness

Run from the repository root with the pinned toolchain.

```sh
(cd formal/lean && lake build Fastpq Amx && lake env leanchecker Fastpq && lake env leanchecker Amx)
(cd formal/lean && lake env lean tools/FastpqSecurityAudit.lean)
python3 -B scripts/formal/fastpq_amx_contract.py --check
python3 -B scripts/formal/fastpq_public_replay.py
python3 -B scripts/formal/fastpq_degree_replay.py
python3 -B scripts/formal/fastpq_concrete_air_replay.py
python3 -B scripts/formal/fastpq_challenge_replay.py
python3 -B scripts/formal/fastpq_decoder_refinement.py --check
python3 -B scripts/formal/fastpq_schedule_refinement.py --check
python3 -B scripts/formal/fastpq_merkle_refinement.py --check
python3 -B scripts/formal/fastpq_walk_refinement.py --check
python3 -B scripts/formal/fastpq_payload_refinement.py --check
python3 -B scripts/formal/fastpq_frame_refinement.py --check
python3 -B scripts/formal/fastpq_sampling_refinement.py --check
python3 -B scripts/formal/fastpq_composition_refinement.py --check
python3 -B scripts/formal/fastpq_arrays_refinement.py --check
python3 -B scripts/formal/fastpq_policy_refinement.py --check
export FASTPQ_TEST_MIR="$(mktemp -d)"
python3 -B scripts/formal/fastpq_verifier_mir.py --emit "$FASTPQ_TEST_MIR"
python3 -B scripts/formal/fastpq_verifier_mir.py --check --mir "$FASTPQ_TEST_MIR"
python3 -B scripts/formal/fastpq_norito_replay.py
python3 -B scripts/formal/fastpq_statement_replay.py
python3 -B scripts/formal/fastpq_sampling_replay.py
python3 -B scripts/formal/fastpq_composition_replay.py
python3 -B scripts/formal/fastpq_transform_replay.py
python3 -B scripts/formal/amx_reservation_replay.py
python3 -B scripts/formal/amx_decision_replay.py
python3 -B scripts/formal/amx_relay_replay.py
pytest -q pytests/scripts/fastpq_amx_contract_test.py pytests/scripts/fastpq_*_refinement_test.py \
  pytests/scripts/fastpq_sampling_replay_test.py pytests/scripts/fastpq_composition_replay_test.py \
  pytests/scripts/fastpq_norito_replay_test.py pytests/scripts/fastpq_statement_replay_test.py \
  pytests/scripts/fastpq_concrete_air_replay_test.py pytests/scripts/fastpq_mir_extract_test.py \
  pytests/scripts/fastpq_verifier_mir_test.py pytests/scripts/fastpq_export_test.py
```

The MIR commands use the pinned compiler, Cargo’s development profile
and the default FASTPQ library without tests. The companion Norito build
uses `base-codec,json,simd-accel`. The check reads the production call
sites, checks result branches and compares the normal instructions of
each reviewed function, including operands, with its stored digest.
It also compares the [captured text](Fastpq/Security/MirCapture.lean)
and the [register programs](Fastpq/Security/MirBlocks.lean) with the
selected basic blocks from the same compiler run.
The `FASTPQ_TEST_MIR` test variable selects this pair of files for the
compiler mutation tests. Running the checker with just `--check` emits
both libraries in a temporary directory.

The [native comparison](../../scripts/formal/fastpq_native.py) takes an
unlinked arm64 Mach-O object or a single-object FASTPQ library archive.
On Apple silicon, use the pinned Rust 1.99.1 development profile to
attempt to reproduce the [captured image](Fastpq/Security/NativeImage.lean).
The comparison includes the mangled symbols and relocation targets.
Build options that change the crate disambiguators can change these names.

```sh
native_dir="$(mktemp -d)"
CARGO_PROFILE_DEV_CODEGEN_UNITS=1 CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$native_dir" \
  python3 -B scripts/formal/fastpq_verifier_mir.py --emit "$native_dir/mir"
export FASTPQ_TEST_RLIB="$native_dir/debug/libfastpq_prover.rlib"
python3 -B scripts/formal/fastpq_native.py "$FASTPQ_TEST_RLIB"
python3 -B scripts/formal/fastpq_codegen.py "$FASTPQ_TEST_RLIB"
python3 -B scripts/formal/fastpq_link.py "$FASTPQ_TEST_RLIB"
python3 -B scripts/formal/fastpq_storage_replay.py
pytest -q pytests/scripts/fastpq_{native,link,storage_replay,counter,authority}_test.py
```

With an existing archive, start at the three comparison commands.
The [storage replay](../../scripts/formal/fastpq_storage_replay.py) runs
independently after `lake build Fastpq` on a 64-bit target. It compiles
the actual checked limb methods and compares 106 pairs at scales 0 and
28 with Lean and exact integer arithmetic. It also checks 49 reservations
on empty vectors, including zero-size elements and the minimum capacities.
For 30 effect examples it compares `EffectExecution.check` with the extracted
`check_effect_arithmetic` function. The harness supplies typed fixtures
for the asset comparison and amount check.
The linker uses the Apple SDK to make a temporary Mach-O bundle. It
never loads the bundle. To check a saved bundle instead, pass
`--bundle PATH` to `fastpq_link.py`. Set `FASTPQ_TEST_BUNDLE` to use
the same file for the instruction mutation test. Without the archive,
the tests exercise the Mach-O parser and branch rules on fixtures.

Each target audits its theorems' transitive axiom dependencies. The source checker follows imports from the two targets, checks every proof module is included, and pins the Rust items listed in its `-- Rust:` comments. After a relevant change, review the model and its assumptions, then record the review with `python3 -B scripts/formal/fastpq_amx_contract.py --refresh`.

The transform replay compiles the Rust FFT and checks every bit-reversed index and every forward and inverse output on nine domains of 1 through 8,192 rows. The AMX reservation replay compares the compiled shape, quota and unsigned Prepare deferral checks on 17,268 inputs and tests nine mutations. It checks handoff admission when ordinary capacity is full and tests all six native progress variants before another admission. The carrier search replay varies the status locator and the applied height independently across 14,820 inputs, including pending, stale and failed observations. It compares each search bound and retry decision with Lean and tests HC880 and HC897.

The same relay replay compares 16 boundary observations and 845 signed handoff
windows with Lean. The observation inputs stand for the live lease, handoff
binding, completed workflow and verified effect. The window cases start with a
verified negative prefix and assume a successful checkpoint write on growth.
They cover corrected heights, unreadable status and the upper `u64` limit.
DAMX106–108 test the scheduling and proof sharing rules. Native restart tests
exercise the real proof reads and signed checkpoint publication.
DAMX109 checks the extra lookup of an unchanged ambiguous Settle within the
original observation budget. DAMX110 checks repeated queue refusal before any
possible admission and after an ambiguous send. The delivery proof tracks
selected identities and native execution. Dispatch counts and HTTP response
classification are checked by the Rust controls.

DAMX111 checks the signed lifetime boundary. The relay replay compares 3,456
expiry inputs with Lean and distinguishes the equality mutation on 120 cases.
The model assumes a contiguous authenticated destination history, correctly
identified external and sealed inputs, monotonically increasing certified time,
and the original block-time admission rule. Replacement requires successful
publication of the negative prefix and a distinct, funded identity. The old
identity remains recoverable across an interrupted publication. DAMX112 checks
the native zero-admission path after queue refusal. A root that remains idle
at or before the signed deadline supplies no expiry progress assumption.
The AMX workflow reserves five journal increments before each dispatch.
`retransmission_needs_sequence_space_through_finality` checks refusal after
exact absence without losing the original identity. Private Prepare and
recovery use separate accounts. The delivery hypothesis still requires
funds for the selected signer and capacity for the next durable write.

The decision replay compares Rust and Lean with an independent enumeration of required heights on 7,872 histories. It checks the restore coverage verdict and the exact list of retained epochs across gaps, changes of witness, settled votes and saturating deadlines. It also runs the original Prepare capacity check and hold method against the Lean guards on 144 cases around the 4,096-row limit. `prepare_space_iff` and `hold_space_iff` characterize exactly when the incoming certificate frees a slot. A deadline at the watermark or an open Yes stays protected. DM61 restores the premature full-table refusal.

For 256 combinations of No, open Yes, Abort and Commit, the decision replay runs
the native `observe`, `entry` and `retain_escrow` functions. It compares the surviving
vote identities and escrow identities and outcomes with `Resident.rows` and an
independent calculation. Cases cover deadlines before, at and after the authenticated
height, including a higher prior observation. HC1064 keeps obsolete closed records.

The same replay checks 32 handoffs from the current and previous epochs. It compares
the native code following certificate verification with Lean's `participantHandoff`
and an independent verdict. It covers early blocks, missing or invalid boundaries,
the installed successor and conflicting successors. DM62 accepts any prior-epoch
certificate as a stale replay. Certification and successor validation are inputs to
these cases. The signed Rust tests exercise those checks with actual certificates.

The [AIR replay](../../scripts/formal/fastpq_concrete_air_replay.py)
captures the Rust compiler's 3,682 instructions and the expression selected
for each of 680 hash slots in every one of 512 phases. It reconstructs
the mask pool and ordered terms, then [loads the graph in Lean](tools/FastpqConcreteAirReplay.lean)
and compares every register and slot on three Goldilocks inputs. It checks
that the loader rejects invalid column, operand and phase references.
Reversing the operands of a subtraction preserves its degree and passes
the loader. The value comparison detects the change. Pass `--work DIR`
to keep the emitter and its `graph.txt` in a dedicated directory.

The degree replay compares 3,682 compiled Rust registers and 680 hash slots
with Lean. It grades the honest masked trace, an arbitrary low-degree
candidate, and dependence on private next-row cells. The maximum slot
widths are 196,803, 327,551 and 2 coefficients respectively. Six negative
controls change one register or slot width in each grading. The challenge
replay compares all ten q77 tapes, 3,720 limbs, 77 positions and 46 boundary
cases with Rust. It builds `fastpq_isi` offline with the locked `zeroize`
dependency in Cargo's cache. The [regression test](../../pytests/scripts/fastpq_amx_contract_test.py)
counts the distinct prefixes in the seven trees independently. The reference
transcript needs 5,630 calls including the ten tapes.

The public-column replay compiles the checkout's Rust projection and SMT constructor. It compares both index tables and all 512 phases to Lean and checks the schedule across 65,536 physical rows. Two distinct statements exercise all 704 stored addresses and all 49 values per address. Clearing each of the six digest markers independently checks the rejection path. The field fixture checks six scalar operand pairs, six full-width reductions and five quartic products. The protocol fixture pairs six q77 tapes with their expected outputs and 27 AMX block closures with their expected decision writes and row retention. It exercises both signed boundaries and prior Commit, Abort and pending states. Check the expectations in Lean and replay the checked-in fixtures against Rust with the following commands.

```sh
(cd formal/lean && lake env lean --run tools/FastpqAmxVectors.lean --check && lake env lean --run tools/FastpqFieldVectors.lean --check)
cargo test --locked -p fastpq_prover --lib field::tests::cpu_arithmetic_matches_lean_field_vectors
cargo test --locked -p iroha_data_model --test iroha_data_model_group_01 fastpq_amx_formal::
```

### FASTPQ

| Theorems | What Lean establishes |
| --- | --- |
| `Effects.batch_conserves`, `Effects.replay_telescopes` | For each asset incarnation, net changes to balances equal net changes to supply across any ordered list of valid transfer, mint, burn and retirement effects. Repeated updates of one key agree with its first and last values when chronology checks succeed. |
| `Bundle.complete_output`, `Bundle.accepted_chain`, `Bundle.honest_bundle_completes` | An accepted ordinary or caller-bound AXT artifact matches the expected claim and has a checked frame at each ordinal. If each child establishes its root transition, adjacent children compose from the declared old root to the new one. If every honest child verifies, the whole correctly formed bundle verifies. |
| `QuerySampler.exact_result`, `QuerySampler.accepted_geometry` | For every round-ten tape, the first 87 canonical words must yield at least 77 distinct eligible positions. Success returns exactly the first 77 discoveries, sorted and in range. The decoder terminates on all tapes, including duplicate and insufficient-candidate inputs. |
| `Quotient.accepted_at_every_point`, `Quotient.recover_quotient`, `Quotient.masks_preserve` | Descending coefficient division with zero remainder establishes the vanishing-polynomial identity at every point. Exact numerator coefficients recover their quotient. Paired quotient masks preserve reconstruction, and trace masks preserve subgroup evaluations. |
| `Algebra.fiberAgreesWithProducer`, `Algebra.profilePassesTerminal`, `Algebra.Terminal.acceptedIsAffine` | On a complete distinct coset, interpolation agrees with the producer's coefficient fold. The five profile folds reduce 131,072 coefficients to two for any challenges. `Geometry.profile_terminal_iff` establishes that the inverse Fourier check accepts exactly affine evaluations on the actual 128-point terminal coset in a field of Goldilocks characteristic. |
| `Field.reduce_wide_correct`, `Field.mul_base_correct`, `FieldExtension.mul_correct` | For all input words, the CPU carry and borrow corrections give canonical Goldilocks addition, subtraction and multiplication. The four-limb product equals convolution reduced modulo both the prime and `u⁴ − 7`. |
| `FieldInverse.base_inverse_correct`, `FieldBasis.basisAt`, `FieldBasis.inverse_at_root` | The CPU binary-power loop inverts nonzero base elements. At any fourth root of 7 in a field of Goldilocks characteristic, the four canonical limbs are independent. The quartic norm algorithm returns a canonical two-sided inverse for every nonzero canonical input. |
| `RootTables.request_read`, `RadixSchedule.transform_eq_radix`, `CyclotomicFFT.fft_eq_dft`, `CyclotomicFFT.ifft_eq_coefficient` | The scalar CPU transform on an exactly sized word slice computes the Fourier sum at every output. The proof covers bit reversal, the 4,096-row cache blocks, whole-slice stages and arbitrary 64-bit input representatives. Lookup, fresh construction and concurrent retention return the same roots. The inverse-generator pass and length scaling recover the Fourier coefficients. `RadixSchedule.transform_terminates` gives the exact loop counts and bounds every width shift for a valid slice. A forward singleton preserves its input word and the inverse reduces it modulo the prime. |
| `QueryPaths.q77_accepted_paths`, `HonestVerifier.algebraic_completeness` | Every original query in an accepted q77 walk agrees with each authenticated fiber it enters, including when paths merge. From the original valid witness, the same three masks pass the out-of-domain quotient check and give the verifier the producer’s value at every initial coset coordinate. All five bit-reversed butterfly rounds, compressed openings and the full terminal pass for any fold challenges, provided the tape yields 77 queries and the honest openings authenticate. |
| `HashLedger.compiled_slot`, `AirEvaluator.graph_correct`, `AirEvaluator.numerator_eq` | The hash compiler's grouped phase masks preserve each selected expression. Base and extension evaluation agree on all 597 local hash slots, 83 hash transition slots and 243 SMT slots, including packed input bits and old/new root and carry equations. Each of the 923 slots receives its own transcript coefficient. |
| `GraphDegree.graph_sound`, `GraphDegree.represented_graph` | Given bounded input polynomials, every register of the five-operation hash graph has a polynomial that agrees with execution at every point. Its coefficient count fits the width returned by the checked degree pass, including products with zero and sums that cancel. |
| `QuadraticLedger.hash_slots`, `SmtSlotDegree.slot_represented`, `ProfileDegree.bounded` | Each masked trace column has at most 65,698 coefficients. Substitution into a degree-two hash graph gives at most 131,395 coefficients per register. A 65,409-coefficient phase mask raises the hash-slot bound to 196,803. The 243 SMT slots need at most 131,233 coefficients, and mixing all 923 slots preserves the larger bound. |
| `FixedColumnGeometry.physical_cell`, `SmtFixedRows.rows_from_writes`, `SparsePublicTable.prepared_eq_table`, `FixedAirInputs.source_agreement` | The 41 omitted columns recover their physical row values and have degree at most 65,408. Reducing the producer's public row index modulo its 2,048-entry cache preserves both row openings. Interpolation of the 49 fixed columns at the 704 stored positions, with zeroes elsewhere, agrees with the verifier's sparse table. |
| `NumeratorDomain.scatter_bijection`, `AirNumerator.valid_remainders`, `AirNumerator.quotient_identity` | Four stripes and 32 jobs per stripe cover all 262,144 coset points exactly once. For a valid source trace and a hash program that passes the compiler’s quadratic check, inverse Fourier interpolation gives the verifier's AIR value at every point. All coefficients above the bound and all 65,536 division remainders are zero. |
| `StripeTransform.column_at`, `StripeTransform.sample_eq`, `StripeTransform.witness_numerator` | For every row of all 128 stripes, masking the first 162 coefficients, twisting and running the scalar FFT gives the masked trace polynomial at that row’s point. Stripes 0, 32, 64 and 96 supply the numerator’s current and next rows, including wraparound. Given words encoding the trace and pads and a quartic buffer encoding the compiled AIR mix on these rows, the inverse transform recovers the witness numerator. |
| `QuarticTransform.evaluate_horner`, `NumeratorTransform.coefficient_at`, `NumeratorTransform.witness_numerator` | Twisting, zero padding, four scalar transforms and recombination evaluate the supplied quartic polynomial at its coset points. For a word buffer encoding the masked AIR samples, the four inverse transforms and inverse-offset multiplication recover the numerator at every field point. From coefficient index 196,803 through 262,143, all four output words are zero. |
| `CompositionEvaluation.native_evaluation_eq_reference`, `CompositionPolynomial.q77_complete` | The optimized CPU point evaluator agrees with the 606 ordered DEEP terms. For 301 bounded trace columns, two bounded quotient chunks and distinct out-of-domain (OOD) points, the three checked synthetic divisions succeed. Off those points, evaluating the resulting 131,072 coefficients gives the mask opening plus the verifier's weighted relation. |
| `AirQuotientView.split_identity`, `FixedAirInputs.compiled_honest_view`, `FixedView.Translation.uniform_counts` | Beginning with the original trace coefficients and zero-remainder division of the masked AIR numerator, Lean derives the quotient identity and constructs a bijection on all three sets of pads for two honest witnesses. At fixed verifier coins it preserves every disclosed trace, quotient and composition-mask answer and the entire coefficient vector passed to FRI. Every event on those answers has the same count over the finite set of pad tuples. |
| `Worker.trace_invariant`, `Worker.fair_completion`, `Worker.fresh_manifest_completes` | Every advanced ordinary manifest entry has a verified artifact at its durable source position. A finite admitted job finishes under recurring successful service. With every child provable and storage writable, there is a fresh run of exactly two successful worker operations per entry plus one to advance the height. |

Names in this table are under `Fastpq`. The arithmetic starts with correctly decoded, typed, common-scale quantities. The bundle proofs assume canonical decoding, resource admission, the expected statement from the caller, and the indicated child verification contract. An AXT envelope's own claims cannot establish finalized source execution. For the worker, service includes access to the original source, successful proving or verified recovery, persistence and a representable next height. Polls that always encounter resource refusal can leave the job pending indefinitely.

With independent uniform pads, the bijection gives identical distributions of the honest witnesses' algebraic answers for each fixed choice of independent verifier coins. The proof uses the quartic Frobenius and fixed-field laws. The compiler checks that its graph has total degree two. Lean derives the masked degree bound from that check for every pad and challenge. Trace validity requires each of the 923 equations to vanish on every unmasked base-field row. `FixedAirInputs.valid_of_rows` carries these checks into the verifier field for every choice of the 923 challenges. Both witnesses use the same compiled hash ledger, checked SMT statement and public challenges. The two statement updates determine all 49 fixed-column values at each of the 704 stored positions. The model derives agreement between the sampled numerator and this evaluator on the whole field. Lean derives the off-subgroup and distinct-point conditions from the LDE constants and a non-base OOD challenge. It covers overlapping current and next rows and quadratic OOD challenges. The five-round FRI completeness result assumes authenticated openings and exact field laws. The CPU fiber transform is checked for arities 2, 4, 8 and 16. The correspondence between the BLAKE2b specification and the gadget’s generated hash equations remains open. The scalar CPU transform proof follows the Rust loops on a representable power-of-two domain with a generator of exact order and invertible length. The [concrete field model](Fastpq/Security/FieldRealization.lean) supplies the base and quartic fields, the embedding and both enumerations. Compiler and machine-code correspondence, accelerator equivalence, source entropy and side channels remain open. The following section covers adaptive queries and numerical bounds in the ideal-oracle model. Concrete hash security and wall-clock proving time remain open. [FASTPQ DEEP protocol](../../specs/fastpq_deep_protocol_contract.md) · [Masking construction](../../specs/fastpq_deep_hiding_construction.md)

The native checks below exercise the scalar, quartic and masked transforms, including the opt-in 8,388,608-point run. The final diagnostic runs the complete q77 witness, prover and verifier and reports proof size, elapsed time and verifier work.

```sh
cargo test --locked -p fastpq_prover --lib -- cyclotomic::tests:: backend::polynomial_transform::tests:: backend::deep_masked_replay::tests:: backend::deep_masked_quotient::tests::
cargo test --locked -p fastpq_prover --lib -- backend::polynomial_transform::tests::explicit_deep_transform_full_four_lane_fft_matches_coefficient_oracle --exact --ignored
cargo test --locked -p fastpq_prover --lib -- backend::compact_transfer_air::tests::complete_smt_prover_diagnostic --exact --ignored --nocapture
```

#### FASTPQ security reductions

[Appendix C](../../specs/whitepaper/sora_nexus_whitepaper.tex) uses the
q77 transfer profile. The following theorems are in `Fastpq.Security`.
The [audit](tools/FastpqSecurityAudit.lean) prints their inputs alongside
their transitive axiom dependencies. The results are conditional on the
models below. An upper bound applies to one proof at the stated query
budget. A whole raw tape counts as one oracle call.

| Experiment | Bound | Lean theorem |
| --- | --- | --- |
| False AIR acceptance with ten independent challenges | $<2^{-198}$ | [`Concrete.indexed`](Fastpq/Security/ConcreteExecution.lean) |
| Classical Fiat–Shamir, $t=2^{40}$ calls | $<2^{-157}$ | [`ByteVerifier.classical`](Fastpq/Security/ByteVerifier.lean), [`Linked.classical`](../fastpq_ark/Linked.lean) |
| Quantum Fiat–Shamir, $t=2^{40}$ calls | $\le 2^{-114}$ | [`DeepEndToEnd.quantum`](Fastpq/Security/DeepEndToEnd.lean), [`Linked.quantum`](../fastpq_ark/Linked.lean) |
| Sampling failure in one independent attempt | $<2^{-139}$ | [`SimulatorLaw.stream_bound`](Fastpq/Security/SimulatorLaw.lean) |
| Absolute difference in output probabilities for one simulated reply at $t=2^{40}$ | $<2^{-72}$ | [`RawOperations.layout_request`](Fastpq/Security/RawLayouts.lean) |
| Adaptive schedule of $m$ replies at $t=2^{40}$ | $\le\min(1,m2^{-72})$ | [`RawOperations.layout_sequential`](Fastpq/Security/RawLayouts.lean), [`Linked.coherent`](../fastpq_ark/Linked.lean) |

The `Linked` and `Machine` results belong to the [combined ArkLib build](../fastpq_ark/README.md).
The standalone Lean project exposes the coding premise separately.

**Soundness.** [`Compiled.Satisfiable`](Fastpq/Security/Compiled.lean) asks for base-valued
rows that make all 923 constraints vanish on the trace subgroup. When this
is impossible, every low-degree candidate has a violating row. The proof
bounds the candidate list by 12 before drawing the next challenge. It
counts the mixing coefficients that can cancel a violation, then bounds
the out-of-domain, batching and five folding exceptions. A surviving
path must also pass the [93-word sampler](Fastpq/Security/Sampling.lean).
Adaptive choices may depend on all earlier raw words, including rejected words.

[`Agreement.profile_bounds`](Fastpq/Security/Agreement.lean) checks the
reduced rates, ceiling and exact squared threshold at all six lengths.
[`Agreement.reindex`](Fastpq/Security/Agreement.lean) sums the surviving
starts by domain point, preserving multiplicity at every merged position.
The cap $1/n$ on point mass turns each successful match set into at least
$n/6$ distinct positions. On the four larger domains, the standard-library
build uses the given-set result of [Ben-Sasson et al., Theorems 4.2–4.3](https://www.math.toronto.edu/swastik/rs-proximity-gaps-2025.pdf#page=27)
via `Agreement.Correlated`. Using the same match set when restoring
multiplicities is essential. An arbitrary set of size $n/6$ can have no live starts.

For $(n,b)=(512,8)$ and $(128,2)$, [`Agreement.small`](Fastpq/Security/AgreementSets.lean)
proves the result directly. After choosing $j<b$ shared interpolation
positions, each surviving set still has at least $n/6-j$ unused points.
Since $42(b-1)\le n$, some point belongs to at least a seventh of the
remaining sets. After $b$ choices we retain more than $nm$ scalars,
where $m$ is the largest batching exponent. At most $nm$ scalars can
touch a point covered by at most $m$ sets. On every point of one
remaining set, more than $m$ evaluations therefore identify all $m+1$
coefficients. This proves joint agreement on that entire set.

**Verifier and oracle access.** [`DeepIndexed`](Fastpq/Security/DeepIndexed.lean)
takes arbitrary indexed prover tables. Each table is fixed before its
challenge. [`DeepGeometry.fold`](Fastpq/Security/DeepGeometry.lean) relates
interpolation to the bit-reversed fold. The compressed opening at index
$i$ uses group $i\bmod w$ and entry $\lfloor i/w\rfloor$ in a round of
width $w$. [`DeepPaths.accepted`](Fastpq/Security/DeepPaths.lean) follows
every original query through the five folds and the full terminal check.

[`LeafReader.stable`](Fastpq/Security/LeafReader.lean) proves that replaying
a longer prefix preserves earlier leaf reads, including missing leaves.
[`DeepReader`](Fastpq/Security/DeepReader.lean) pins every authenticated
and successfully decoded entry. [`DeepReplay.semantic`](Fastpq/Security/DeepReplay.lean)
turns a single successful replay into legality of all branches required
by the transcript argument. The classical player chooses the context
and transcript after adaptive reads. Repeated addresses reuse an answer.
[`VerifierLog`](Fastpq/Security/VerifierLog.lean) counts the uncontracted
verifier calls and derives the 5,993 limit. The quantum proof follows a
finite real-amplitude circuit through two reflections per XOR query,
a copied verifier log and projection onto accepting outcomes. Both
budgets include preprocessing and verification.

[`DeepDraws`](Fastpq/Security/DeepDraws.lean) recovers the challenge
vectors and nine roots from an accepted prefix. [`MerkleExecution`](Fastpq/Security/MerkleExecution.lean)
derives the log permutation for serial and parallel frontiers.
[`DeepEndToEnd.replay`](Fastpq/Security/DeepEndToEnd.lean) reconstructs the
initial values, all five queried groups along each path and the terminal
check from those calls and the decoded payload equations. The same proof
applies when the verifier log is contained in a larger table. It needs
distinct tagged outputs only for replay. The probability bounds already
account for collisions.

[`DeepPayload.Codec.exact`](Fastpq/Security/DeepPayload.lean) proves
that a payload label decodes to a value exactly when it is the value's
canonical encoding. The [byte-level proof](Fastpq/Security/PayloadBytes.lean)
also shows that every string of the prescribed length whose little-endian
words are below the modulus has a unique typed interpretation. The
[payload checker](../../scripts/formal/fastpq_payload_refinement.py)
compares the field order and width calculations with the Rust routines.
The row, quotient and mask, out-of-domain answers
and terminal vector occupy 2,408, 96, 19,328 and 4,096 bytes respectively.
A group of arity $a$ occupies $32a$ bytes. [`DeepWire.logged`](Fastpq/Security/WireReceipt.lean)
uses the unique reading of the transcript, public position labels, the
923-term [residue loop](Fastpq/Security/DeepOOD.lean) and the
[terminal scan](Fastpq/Security/TerminalSource.lean) to establish the
receipt equations from the actual per-leaf inputs and computations.

[`FrameBinding.frame_eq`](Fastpq/Security/FrameBinding.lean) equates two
typed frames exactly when their oracle addresses agree. It retains the
context label, oracle, round, level, index and complete field slices.
Digest and payload labels use little-endian byte order. For the challenge
register the first 64-bit word is the high block. [`tape_bytes`](Fastpq/Security/FrameBinding.lean)
recovers every raw byte in its original order, including ignored suffixes.

[`NoritoProof.exact`](Fastpq/Security/NoritoProof.lean) characterizes a
successful decode by canonical byte equality, array preflight and limits.
It checks the 40-byte header, schema, CRC-64/XZ, compact field lengths,
counts and the ten fields of the q77 frame. The [wire replay](../../scripts/formal/fastpq_norito_replay.py)
uses the production DTO declarations, custom serializers and Norito crate.
Its 500,084-byte maximum-size fixture tests encoding and decoding. It
contains synthetic commitments and carries no claim of proof acceptance.

[`ProofArrays.arrays`](Fastpq/Security/ProofArrays.lean) checks ordered
rows, quotient openings, FRI groups and all supplied sibling streams.
`ProofArrays.computed` proves that installing these vectors leaves the
reached hash outputs intact. [`VerifierPolicy.portable`](Fastpq/Security/VerifierPolicy.lean)
shows that the segment admission arithmetic agrees on 32- and 64-bit hosts.

[`Implementation.Submission`](Fastpq/Security/Implementation.lean) supplies
a sealed source, bytes, policy, hash registers, scheduler and decode
environment. [StatementBinding](Fastpq/Security/StatementBinding.lean)
encodes the bare statement, framed context and absorbed prefix. For a
fixed profile, equal labels identify equal sources. [StatementVerifier](Fastpq/Security/StatementVerifier.lean)
uses the same public roots and fixed SMT writes for the satisfiability
predicate and both OOD openings. The mixture weights come from tape two.
The [statement replay](../../scripts/formal/fastpq_statement_replay.py)
compares all three encodings with Rust for absent, empty, 257-byte and
16,384-byte caller contexts. Norito stores each fixed `[u8; 32]` digest
as 32 consecutive bytes, with one length for the enclosing field.

[`ConcreteAir.loaded`](Fastpq/Security/ConcreteAir.lean) proves that
successful import preserves the ordered instructions and each phase's
expression reference, and that the maximum register degree is two.
`ConcreteAir.predicate` identifies satisfiability for the resulting
program with `Pointwise`. This requires a trace with 301 base-field
columns whose current and rotated rows make every residue zero at
every point of the 65,536-element subgroup. The proof applies to
any successful load. The AIR replay supplies the comparison with the
graph emitted by this Rust checkout.

[NoritoScope](Fastpq/Security/NoritoScope.lean) intersects the default,
schema and enclosing budgets, with checked arithmetic and prior usage.
[The typed charge trace](Fastpq/Security/NoritoScopeTrace.lean) counts
each vector's metadata, spans, element payloads and destination storage.
The 64-bit fixture charges 1,360,572 bytes and 6,182 elements at depth
six. The Rust replay measures the counters and tests the exact thresholds
and the first refusals. [NoritoScopeFrame](Fastpq/Security/NoritoScopeFrame.lean)
proves the final comparison for every partition of the serialized bytes.
[NoritoScopeVerifier](Fastpq/Security/NoritoScopeVerifier.lean) derives the
two counters for the byte interface, including the archive limit.
[NoritoScopeOrder](Fastpq/Security/NoritoScopeOrder.lean) visits distinct
counters in protocol order for each charge. It proves that rotating the
active layers preserves the admission decision. On refusal, earlier
layers retain their debits. The `resumed` example checks the balances
after the same four requests as the following Rust test.

```sh
cargo test -p norito --lib core::budget_context_tests::sequence_ceiling_and_cumulative_refusals_keep_each_original_charge -- --exact
```

[MirExtract](Fastpq/Security/MirExtract.lean) reads the captured normal
MIR instructions. It recovers register numbers, branch destinations,
result writes and the reviewed call sites. [`MirChecked.projected`](Fastpq/Security/MirChecked.lean)
proves that running these parsed instructions agrees with erasing the
values from the [typed interpreter](Fastpq/Security/RustLibMir.lean).
The theorem quantifies over each modeled declaration and its call data.
`MirChecked.operators` checks the operator spellings at all 48 transfers
and the zipped iterator. `MirChecked.verdict` supplies the parsed bound
routine with the actual modeled transcript and checks. Its decision is
true exactly when the routine returns a row root and a receipt.
[RustLib](Fastpq/Security/RustLib.lean) gives the result, option, iterator
and borrowing operations their data semantics.

[`MirTranslation.correct`](Fastpq/Security/MirTranslation.lean) proves
that lowering the projected result registers to a decision tree preserves
execution for every input and fuel bound. The [17 register programs](Fastpq/Security/MirBlocks.lean)
retain 336 normal blocks through return, including the five-iteration
loop, dispatch on result tags and normal drops. [MirDecision](Fastpq/Security/MirDecision.lean)
checks those programs by reduction. [MirCodec](Fastpq/Security/MirCodec.lean)
and [MirTranscript](Fastpq/Security/MirTranscript.lean) supply the
canonical fields, ten tape decodes, nine commitment prefixes and five
final checks. The two shorter guard tables in [CompiledVerifier](Fastpq/Security/CompiledVerifier.lean)
remain independent checks up to the first result write.

`Implementation.correspondence` identifies the result and observer output
with the byte verifier's normal return. `classical_win` and `quantum_event`
identify each win with acceptance of a false statement.
[`CompiledBounds`](../fastpq_ark/CompiledBounds.lean) specializes both
bounds to these returns. [VerifierReport](Fastpq/Security/VerifierReport.lean)
counts at most 5,983 hash calls and exactly ten tape calls on acceptance.

[`RustLib.committed`](Fastpq/Security/RustLibVerifier.lean) carries the
parsed proof, bound context and row root into verification. The process
callback receives a report computed from the borrowed result. The
proof pairs the verified root with an oracle receipt. The Rust success
payload contains the root and work counters.
`RustLib.correspondence` connects both outputs to `Implementation.returned`
after converting the result to an option. [`Linked.wins_iff`](../fastpq_ark/Linked.lean)
uses this correspondence and the successful AIR load to identify a win
with returning a root and receipt for a false pointwise statement.

[NativeCharge](Fastpq/Security/NativeCharge.lean) executes the captured
AArch64 payload calculation and proves agreement with the 64-bit
preflight charge, including saturation. [NativeReturn](Fastpq/Security/NativeReturn.lean)
checks the limit constructors and the committed wrappers for transfer
and execution effect proofs. The symbolic execution tracks all fourteen
result words through the observer call and the outer return. It assumes
aligned, disjoint live buffers and the [modeled calling convention](Fastpq/Security/NativeCalls.lean).

[CodegenVerifier](Fastpq/Security/CodegenVerifier.lean) executes the
borrow, work and error callbacks through the selected Result helpers.
[Linker](Fastpq/Security/Linker.lean) relocates the original words, decodes
the arm64 calls from the linked text and checks their callee identities.
[`Link.mir_eq`](Fastpq/Security/ExecutionPath.lean) relates the recovered
wrapper program to the captured MIR decision. This first result uses
the typed library model for the closure. [Machine](../fastpq_ark/Machine.lean)
specializes both soundness games to this decision for caller-supplied limits.
[LinkedSemantics](Fastpq/Security/LinkedSemantics.lean) computes each branch
destination from the linked word and relocated program counter. It dispatches
on the resulting address. For either entry and any common integer offset,
`Link.Live.mir_agreement` recovers the captured MIR decision.
[FastpqLoadedCalls](tools/FastpqLoadedCalls.lean) checks the same calls
using 32-bit instruction words, wrapping 64-bit targets and the return
address written to X30. The check covers every relocation and load
offset. [LoadedImage](Fastpq/Security/LoadedImage.lean) reads the 1,840
little-endian bytes of the 16 routines through relocated 64-bit addresses.
[RelocationBytes](Fastpq/Security/RelocationBytes.lean) reads the captured
Mach-O headers, section extents, symbol records and relocation entries.
[SymbolNames](Fastpq/Security/SymbolNames.lean) checks the 24 names in
each string table and connects each selected call to its fetched target.
The file replay scans all 134,686 text relocations for omitted entries.
With the original archive and bundle in `FASTPQ_TEST_RLIB` and
`FASTPQ_TEST_BUNDLE`, run
`python3.12 -B -m pytest -q pytests/scripts/fastpq_{relocation_bytes,symbol_names,inner_image,counter_image}_test.py`.

[BodyLink](Fastpq/Security/BodyLink.lean) follows the call from word 14 of
each committed wrapper. The closure calls `verify_decoded` at word 108
and that function calls `verify_bound` at word 50. The six complete bodies
contain 3,100 arm64 words and 376 calls. [TextLink](Fastpq/Security/TextLink.lean)
proves the byte patch and preservation rules used at each call.
[BodyMachine](Fastpq/Security/BodyMachine.lean) follows the branch table
through all five FRI iterations and checks the live result tags.
[ReportVerifier](Fastpq/Security/ReportVerifier.lean) runs the projected
branches and the linked work report in the loaded wrapper. Its
`mir_agreement` holds for every call history. An accepted walk has 77
queries and five rounds. [ReportBounds](Fastpq/Security/ReportBounds.lean)
derives at most 385 fold checks and 5,983 hashes from that walk, ruling out
all five overflow branches. The log length identity still uses a typed log.

[BodyArguments](Fastpq/Security/BodyArguments.lean) follows the arguments
through the entry and the 137-word decoded object.
[ReportTry](Fastpq/Security/ReportTry.lean) reads the two linked
`Result::branch` helpers and follows their successful tuple copies.
[ReportExecution](Fastpq/Security/ReportExecution.lean) runs the continuation
from instruction 991 through the tag store at 1103.
[ReportMemory](Fastpq/Security/ReportMemory.lean) checks permissions and
initialization for the 72-byte and 104-byte copies. The 112 bytes at
the destination encode the root and nine work counters.
[CounterWalk](Fastpq/Security/CounterWalk.lean) counts the parent jobs at
each Merkle level and the incoming checks at each round. The single-leaf
terminal plan uses one parent and no siblings. On every accepted walk,
`counted` derives both source tuples using the linked arithmetic and the
verifier schedule. [CounterReturn](Fastpq/Security/CounterReturn.lean)
supplies them to the two branch helpers. This projection models the writes
between blocks and assumes the decoded fields, live slots, ABI and normal
returns. `ReportPayment.from_leaves` covers arbitrary disjoint writable
destinations for the report. Rejections use the typed error payload.

[ReportExit](Fastpq/Security/ReportExit.lean) follows the seven cleanup
calls, restores the saved registers and checks the final caller copy.
[ReturnCleanup](Fastpq/Security/ReturnCleanup.lean) executes five of those
calls on the report memory. `replay_eq` checks the descriptors against the
owner table. It needs disjoint regions, a nonfinal reference decrement and
frame conditions on the two outer calls and the observer. The experiment
uses a concrete heap. For a 77-element vector with 80 slots of capacity,
a grant for only 77 slots fails. `ReturnedPayment.transferred` composes
the counts, result branches, report, cleanup and caller read. Imported
routines such as `memcpy` and the allocator use their memory contracts.

[FastpqReturnExecution](tools/FastpqReturnExecution.lean) allows arbitrary
heap grants, saved registers and caller buffers that satisfy its frame
conditions. `ReturnExecution.accepts` proves that the caller obtains a
result exactly when the verifier accepts and all five local releases
succeed. A failed release leaves no result in this model.
[FastpqCounterLink](tools/FastpqCounterLink.lean) and
[FastpqDropLink](tools/FastpqDropLink.lean) check the call relocations
in the counter and cleanup routines under a common address slide.
They use the captured symbol targets. Check these three modules separately
with `lake env lean tools/FastpqReturnExecution.lean`,
`lake env lean tools/FastpqCounterLink.lean` and
`lake env lean tools/FastpqDropLink.lean`.

[FastpqPrefixRelease](tools/FastpqPrefixRelease.lean) follows the first
outer drop, the binding in `verify_decoded`. It reads the pointer after
the transcript release and checks it against the original transcript
pointer. The last strong release drops the boxed bytes, clears the two
200-byte states and drops the implicit weak reference. The 448-byte
allocation is released only if that was the last weak reference.
`PrefixRelease.replay_eq` composes this check with the five local drops
and the caller copy. It takes the live heap grants at each use, the
memory effects of imported functions and a stable descriptor as inputs.
In this projection the decoded proof destructor and observer have frame conditions.
Run `lake env lean tools/FastpqPrefixRelease.lean` separately.
Check the ten linked bodies from the repository root with
`python3.12 -B scripts/formal/fastpq_prefix_image.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"`.

[DecodedLink](tools/FastpqDecodedLink.lean) checks the object bytes,
symbols and relocations of the decoded proof destructor. It follows
six imports to the binder request. [DecodedRecipe](tools/FastpqDecodedRecipe.lean)
recovers the 29 outer vector descriptors. Five FRI rounds add ten
child descriptors. [DecodedHeap](tools/FastpqDecodedHeap.lean) checks
the length, capacity, alignment and live grant at each call. Dropping
the parent first makes the child descriptors unreadable.
[DecodedStorage](tools/FastpqDecodedStorage.lean) proves the 20 proof
destinations permute the serial decoder's allocations. The 19 vectors
in the opening plans have a separate allocation policy.
[HeapBuild](tools/FastpqHeapBuild.lean) derives each length and
capacity from the proof and the folded positions. Norito reserves the
whole decoded vector. The planner keeps exact index reservations and
grows sibling buffers one push at a time.
[HeapGrowth](tools/FastpqHeapGrowth.lean) follows the initialized slots
through growth. A refused push drops the prefix and releases the old
capacity. It models one vector with the allocator responses as inputs.
[DecodeObject](tools/FastpqDecodeObject.lean) resolves 62 calls in
40 arm64 windows and recovers 41 copies in execution order.
[HeapEntry](tools/FastpqHeapEntry.lean) proves that all nine capacity
tests select the success path for valid placements. The byte and
halfword status tags and the intervening validators still have to
indicate success. The model assumes the calls preserve live inputs.

[HeapReceipt](tools/FastpqHeapReceipt.lean) constructs the headers at
their producer slots and computes all cleanup permissions from one
table. The stack copy identifies the rounds allocation. Its later
release proves that both earlier cleanup phases preserved the ten
child descriptors. This derives the correspondence required by
`PaymentDecision.storage` for the constructed image. The allocator
supplies addresses, live grants and disjointness. The initial memory
supplies non-header bytes. The 664,664-byte bound covers decoder
vectors and span tables. It excludes allocations by the opening planner.
[HeapAdmission](tools/FastpqHeapAdmission.lean) characterizes a successful
receipt in both directions after wire decoding. For the converse, a
positive decision, report copy, the first six cleanup calls and the live
allocation checks suffice to derive the last traversal. The same module
proves key and signature validity from ledger admission alone.

[PhaseImage](tools/FastpqPhaseImage.lean) follows the tenth challenge
from each verifier entry through the transcript receiver, the phase
discriminant and the normal 40-byte copy. It checks the immediate
operands and compares the resulting tag with the local release model.
[PlanObject](tools/FastpqPlanObject.lean) relocates 36 calls in the
opening-plan constructors. [PlanEntry](tools/FastpqPlanEntry.lean)
recovers all 39 descriptors from the constructor temporaries by way
of the decoder copies. [PlanCollect](tools/FastpqPlanCollect.lean)
models the ordered five-element collection, growth from four to
eight slots, partial failures and successful array conversion. The
compiled iterator specialization, scratch snapshots and external
allocation calls still require correspondence proofs.
[PlanResidual](tools/FastpqPlanResidual.lean) follows an ordinary
constructor error through the initialized records and the backing
allocation. It accounts separately for failure to allocate four
slots or to grow to eight. The earlier 27 descriptors survive at
the point where the caller receives the error.

[BundleLoad](tools/FastpqBundleLoad.lean) maps the retained text of
the development Mach-O file. [BundleCall](tools/FastpqBundleCall.lean)
follows two direct calls to local entry points, including the register
values for the slice and the copies of the relation and the limits.
[BundleMachine](tools/FastpqBundleMachine.lean) runs the wrapper with
instruction fetches from that mapping. [BundlePC](tools/FastpqBundlePC.lean)
fetches by absolute address. BL writes the continuation to X30. RET reads
the restored register. Both result tags return to the instruction after
the original call, for both linked wrappers at every admitted slide.
[CaptureLoading](tools/FastpqCaptureLoading.lean) reserves the 826-page
bundle extent and maps its 317 executable pages in the same process as
the iterator. Disjoint placement preserves the iterator and its imports.
Any finite sequence of permitted eight-byte stores between instruction
fetches preserves the wrapper decision under the ABI and body contracts.
[TransitionCaller](tools/FastpqTransitionCaller.lean) identifies the
selected proof bytes, limits and receipt in the charged effect call.
The external routines, entry state and data operations retain the ABI
model. [BundleVerify](tools/FastpqBundleVerify.lean)
reads the proof and nine little-endian words from caller memory.
The allocation ceiling comes from the verifier argument.
[BundleAdmission](tools/FastpqBundleAdmission.lean) combines the
result with signed admission.
[BundleCapture](tools/FastpqBundleCapture.lean) proves the converse
for proof pointers above the stack scratch region. Each successful
call identifies the original proof bytes, all nine limit words and
the verifier's allocation ceiling uniquely.
[BundleSelection](tools/FastpqBundleSelection.lean) reconstructs
the execution-effect context from the segment number passed in the
caller register. It checks the narrowing to 32 bits, root count,
index range and 256 KiB frame limit. The nested source leaf uses its
payload without the 40-byte header. Successful payment admission
recovers the same leaf, batch, effect number and tape record from
the ledger selection. The iterator, slice provider and
successful validation steps supply the caller inputs. The proof uses
the typed relation, the model of the verifier body and the original
external-call contracts.

[HeapGrants](tools/FastpqHeapGrants.lean) checks fresh allocations in
any order and identifies the surviving table on refusal.
[LocalExit](tools/FastpqLocalExit.lean) derives the four local frees,
the strong count transition from two to one and the final Arc drop.
[LocalReceipt](tools/FastpqLocalReceipt.lean) proves exact agreement
with the decision when the address and permissions checks pass.
[Constructed](tools/FastpqConstructed.lean) supplies those checks for
a concrete layout on each successful decision with a profile shorter
than $2^{60}$ bytes. It uses the admitted statement's size bound and
the actual encoded prefix length. [LocalPrefix](tools/FastpqLocalPrefix.lean)
proves that the last strong release still sees the entire encoded
prefix and that these bytes determine the original sealed statement
and caller context. The table models retained allocations and omits
temporary storage used to build them.

[FiatPoint](tools/FastpqFiatPoint.lean) replaces both key checks in
the signed payment gate with the translated Fiat arithmetic.
`admit_eq` preserves rejection and the full admitted evidence.
[StrictSource](tools/FastpqStrictSource.lean) elaborates five Rust
bodies from the strict key check over these operations. Its local
grammar covers the branch, mask, exponent and return expressions
used in those bodies.

[SignatureRoute](tools/FastpqSignatureRoute.lean) connects the three
little-endian arm64 challenge paths to that admission gate. `admit_eq`
preserves refusal and every field of accepted evidence. RustCrypto uses
[the eager cursor](tools/FastpqShaBlock.lean), then either
[40 ARM instruction pairs](tools/FastpqShaEngine.lean) or
[80 software rounds](tools/FastpqShaSoft.lean). Graviola uses
[its own cursor and padding](tools/FastpqShaContext.lean) and
[the generic compressor](tools/FastpqShaGraviola.lean).
Every split of the 96 bytes gives the same final block.

[ScalarLink](tools/FastpqScalarLink.lean) applies two Mach-O relocations
and reads the instructions and group order from the mapped release test
image. [ScalarMachine](tools/FastpqScalarMachine.lean) follows the branch
through the four carry updates. [ScalarWords](tools/FastpqScalarWords.lean)
identifies the resulting condition with the scalar range test for every
64-byte signature.

[ChallengeLink](tools/FastpqChallengeLink.lean) joins the 54 words through
the scalar copy, 66 challenge words and the 125 words that prepare the
group call. This covers the first 980 bytes of the verifying function.
[ContextLink](tools/FastpqContextLink.lean) adds the 349 words of the
three SHA-512 callees and 80 round constants to that mapping. This prefix
and the callees account for 30 relocations across four archive members.
[ImportLink](tools/FastpqImportLink.lean) follows the two lazy pointers
for `memcpy` and `bzero` with independent choices of rebased helper or
resolved address. [ContextStubs](tools/FastpqContextStubs.lean) decodes
their binding records and the shared entry to the dynamic binder.
[ImportArchive](tools/FastpqImportArchive.lean) locates the binding
streams in the 18 Mach-O load commands. [ImportRebase](tools/FastpqImportRebase.lean)
checks the 21,192-byte rebase stream and its effects on the 149 lazy
slots. [ImportBind](tools/FastpqImportBind.lean) decodes 74 ordinary
writes and identifies the binder slot. [ImportGot](tools/FastpqImportGot.lean)
checks the slot's contents and read-only protection after binding.

[ImportProvider](tools/FastpqImportProvider.lean) follows the retained
export trie paths through libSystem to the binder, platform memmove and
platform bzero. [ImportSchedule](tools/FastpqImportSchedule.lean) records
seven calls at four branch sites during the three 32-byte updates and
padding. These include two empty copies. [ImportFrames](tools/FastpqImportFrames.lean)
places the helper's two stack words below the active callee.
[ImportHistory](tools/FastpqImportHistory.lean) proves the destinations
for any sequence of these sites, including previously bound slots.
[SignatureRoute.loaded_gate](tools/FastpqSignatureRoute.lean) starts
with fresh slots and derives six copy entries and one clear entry for
the signed challenge. It checks the signature and admission rule on the
same mapped code after those bindings.

[PlatformArguments](tools/FastpqPlatformArguments.lean) records the
arguments of each branch. [PlatformTrace](tools/FastpqPlatformTrace.lean)
converts those offsets to addresses in the caller's frame. Two 32-byte
updates issue an extra zero-length copy. Padding clears 15 bytes and
copies the 16-byte length field after the context moves by 208 bytes.

[PlatformLink](tools/FastpqPlatformLink.lean) maps the four instruction
ranges used by these calls. [PlatformCopy](tools/FastpqPlatformCopy.lean)
and [PlatformClear](tools/FastpqPlatformClear.lean) execute the word and
byte loops for every length below 64. The copy proof covers disjoint
spans in either order, including unaligned sources ending at the address
limit. Both routines require a representable destination end.
[PlatformExec](tools/FastpqPlatformExec.lean) fetches instructions at
each address returned by dispatch and checks the link, SP and X0 on return.
[PlatformGate.signed](tools/FastpqPlatformGate.lean) starts with the
constructor's transferred key. The resulting 128 bytes are the block
used by the challenge digest. [SignatureRoute.executed_gate](tools/FastpqSignatureRoute.lean)
instantiates the proof at the normalized signature frame.

[PlatformProcess](tools/FastpqPlatformProcess.lean) fetches each word
and reads or writes its data in the same process. A load requires every
byte to be readable. Stores require writable, non-executable bytes and
preserve permissions and file offsets. The proof covers missing bytes
and exhausted instruction budgets. Changing unreadable bytes cannot
affect a permitted step's registers or stored values.
[PlatformFaults.invoke](tools/FastpqPlatformFaults.lean) characterizes
refusal on these mapped short paths. Under the argument bounds, the call
fails exactly when a decoded request fails its address or permission check.
[PlatformProcessTests](tools/FastpqPlatformProcessTests.lean) checks the
PC offset, address, width and direction of 504 denied data requests.

[PlatformUnified](tools/FastpqPlatformUnified.lean) carries that process
through the seven dispatches and returns. Before the clear, the caller
checks the source and destination of the 208-byte context move and the
16-byte length field. [PlatformMapped](tools/FastpqPlatformMapped.lean)
proves that the two slots point to the selected functions and that the
last process supplies the 128 bytes consumed by the challenge computation.

[CallerInput](tools/FastpqCallerInput.lean) places only the original
key, signature and message in the normalized caller. The 2,848 stack
bytes are arbitrary. [CallerEntry](tools/FastpqCallerEntry.lean) checks
the spans, restores the arguments after validation and runs the constructor
on that process. [CallerWrites](tools/FastpqCallerWrites.lean) bounds the
changes and proves that the adapter can use the returned bytes directly.
[CallerCopy](tools/FastpqCallerCopy.lean) fetches the tag check, three
paired loads and stores, argument setup and branch from the current map.
[CallerMapped](tools/FastpqCallerMapped.lean) reads the resulting arguments
and follows the scalar check and library calls. The compressor in
[CallerDecision](tools/FastpqCallerDecision.lean) reads the block from that
process. Reduction reloads the digest from the four register pairs stored
at offset 304. [CallerVerify](tools/FastpqCallerVerify.lean) proves the
signature and payment decisions for every input, including rejection.

This model fixes the addresses, image selection and ordered publication
without interposition. The entry permission checks specify the memory
contract. Host allocation, the remaining instructions between calls,
concurrent updates and operating-system fault handling remain open.

[ChallengeInputs](tools/FastpqChallengeInputs.lean) reads the signature,
stored key encoding and message through the verifier's borrowed arguments.
[ContextUpdate](tools/FastpqContextUpdate.lean) checks the short paths
at cursors 0, 32 and 64. [ContextFrame](tools/FastpqContextFrame.lean)
tracks the 208-byte copy and the 768-bit length field.
[ContextPad](tools/FastpqContextPad.lean) writes the tag and one block.
[ChallengeProgram](tools/FastpqChallengeProgram.lean) derives the five
call targets and the initial chaining words. The call model uses the
three 32-byte slices that occur in this binary.

[CompressRound](tools/FastpqCompressRound.lean) follows the working
registers. [CompressLoop](tools/FastpqCompressLoop.lean) proves the switch
to the circular schedule and the branch at round 80.
[CompressTable](tools/FastpqCompressTable.lean) identifies the scaled load
at each round. [CompressMachine](tools/FastpqCompressMachine.lean) adds
the eight input words back in the register order at loop exit.
[ChallengeMachine](tools/FastpqChallengeMachine.lean) composes the calls
and [ChallengeStack](tools/FastpqChallengeStack.lean) follows the final
stores, reloads and saved scalar. The hash path uses up to 1,344 bytes
of stack through the helper push. The binder and the library routines
require their own stack space.

[WideLink](tools/FastpqWideLink.lean) maps the 89 words at function offset
480 in the same image. After SHA-512 compression,
[WideStack](tools/FastpqWideStack.lean) reverses bytes within each lane and
copies the digest before the loop reuses its stack space.
[WideCode](tools/FastpqWideCode.lean) steps the 138 instructions reached by
the eight-word call. [WideTrace](tools/FastpqWideTrace.lean) proves the
load order and the branch to the instruction at offset 836.
[WideEstimate](tools/FastpqWideEstimate.lean) proves that the loop caps
the quotient estimate at the largest 64-bit word. The assembly implements
a minimum despite the maximum in Graviola's comment.
[WideLimbs](tools/FastpqWideLimbs.lean) proves the multiply, subtract and
conditional addition in both register layouts. For every 512-bit digest,
[WideMachine.reduction](tools/FastpqWideMachine.lean) gives its little-endian
value modulo the group order. The native admission route uses this result
directly.

[AffineLink.together](tools/FastpqAffineLink.lean) identifies the two
words saving S and the final 36 words before double-scalar entry.
[AffineNeg](tools/FastpqAffineNeg.lean) steps the 19 instructions that
compute the negative X coordinate and preserve zero.
[AffineArgs](tools/FastpqAffineArgs.lean) proves that the decoded X and Y
are canonical and reconstructs the fourth coordinate of the extended point.
[AffineFrame](tools/FastpqAffineFrame.lean) follows the stack copies,
including the last three stores that clear the output. For every key
accepted by the modeled decoder, [AffineMachine.arguments](tools/FastpqAffineMachine.lean)
and `SignatureRoute.operands_eq` give the same challenge, negated point
and scalar to the signing equation. The admission proof uses these
arguments for every successful signed transfer.

[GroupLink.complete](tools/FastpqGroupLink.lean) joins the 245-word prefix,
5,546 words of inline double-scalar multiplication and 31 exit words in
Graviola's 5,822-word verifier. [GroupReloc](tools/FastpqGroupReloc.lean)
applies four relocations for the two references to the generator table.
[GroupBase](tools/FastpqGroupBase.lean) proves that its 96 limbs encode
the triples for B through 8B. [GroupRecode](tools/FastpqGroupRecode.lean)
recovers each canonical scalar from its 64 radix-16 digits.
[GroupScan](tools/FastpqGroupScan.lean) and
[GroupLookup](tools/FastpqGroupLookup.lean) check both full-table scans
and the signed selection for every fixed-base digit. Each selection
preserves both digit streams.

[GroupFlow.linked](tools/FastpqGroupFlow.lean) counts 333,023 instructions
in the [control and store projection](tools/FastpqGroupDecode.lean) of
the group code, including 63 loop windows, ten inversion iterations and
386 local calls. The deepest helper reaches 2,560 bytes below verifier
entry. [ReturnSave](tools/FastpqReturnSave.lean) and
[ReturnFrame](tools/FastpqReturnFrame.lean) check register and stack
restoration on scalar rejection and after the group calculation.
[ReturnPoint](tools/FastpqReturnPoint.lean) puts the parity of X into the
high bit of Y and compares all four words with R.
[ReturnMachine](tools/FastpqReturnMachine.lean) gives `W0 = 0xffffffff`
on a match and `5` on a mismatch or out-of-range S.

[GuardLink](tools/FastpqGuardLink.lean) maps the key validator and its
helpers in the same arm64 release test image as the signature verifier.
[GuardControl](tools/FastpqGuardControl.lean) resolves 62 calls, 27 local
branches and 12 references to 344 bytes of constants across ten routines.
[GuardDalek](tools/FastpqGuardDalek.lean) follows four more routines on
the error path. Their 412 words include 25 calls and two branches.
Five references use 120 additional constant bytes and 16 shared bytes.
The 2,080-byte bound in [GuardStack](tools/FastpqGuardStack.lean)
still holds through those frames. It stops at the nested field product,
square-root ratio, point doubling and equality calls.

[GuardDecision](tools/FastpqGuardDecision.lean) starts with the submitted
key. It checks the length, canonical encoding and strict membership test.
[GuardRead](tools/FastpqGuardRead.lean) reconstructs the five 51-bit limbs.
The [square loop](tools/FastpqGuardSquare.lean) updates both buffers.
[GuardPower](tools/FastpqGuardPower.lean) tracks both writes through the
exponentiation chain. [GuardProduct](tools/FastpqGuardProduct.lean) covers
all loose limb pairs and [GuardPack](tools/FastpqGuardPack.lean) produces
the canonical bytes for each comparison. [GuardInline](tools/FastpqGuardInline.lean)
and [GuardWiring](tools/FastpqGuardWiring.lean) relate the inlined
arithmetic to the register and limb values at each slice boundary.

[GuardSchedule](tools/FastpqGuardSchedule.lean) decodes all 370 words
of the strict test. [GuardOrigins](tools/FastpqGuardOrigins.lean) follows
the 16 calls, identifying each limb by its producing instruction and
position. The first root check reads the full tag. The second tests bit
zero. [GuardLive](tools/FastpqGuardLive.lean) follows the spills, the
saved first root and the delayed carry across the inline arithmetic.
Its register proof takes two intervening product results as inputs.

[GuardRoot](tools/FastpqGuardRoot.lean) recovers the three outcomes of
the 108-word root helper. [GuardPre](tools/FastpqGuardPre.lean) reads
three 40-byte arguments above its 304-byte frame and executes the
decoded 169-word preimage test. [GuardStrict.fromBytes](tools/FastpqGuardStrict.lean)
proves that the resulting decision agrees with [GuardField](tools/FastpqGuardField.lean)
for every 32-byte key and every initial assignment of field values.

[GuardKeys.agrees](tools/FastpqGuardKeys.lean) connects this decision
to the validator's first call. [GuardOpening.executed](tools/FastpqGuardOpening.lean)
reads the submitted bytes and follows the early exits through word 155.
[GuardRootFrame.site](tools/FastpqGuardRootFrame.lean) checks both calls
to the same output slot. The first call tests all eight tag bytes. The
second tests the low bit. Neither failure reads an absent payload.
[GuardRootNative](tools/FastpqGuardRootNative.lean) derives the entry
registers from the live caller. With the preimage SP as origin, the
root frame starts at 80. The helper saves X20 and X19 at 272 and the
caller’s frame pointer and link at 288. The two returns resume at
words 159 and 183, including on refusal.

[GuardLeafSite](tools/FastpqGuardLeafSite.lean) decodes the product,
square and correction calls at words 16, 24 and 101 of the root helper.
[GuardLeafBridge.through](tools/FastpqGuardLeafBridge.lean) relates
each completed operation to its absolute stack stores. The square
writes the same limbs to 160 and 120. Both helpers save the root’s
two pointers at 64, reload them and return through the relocated link.
The result holds for either input offset and any incoming register
bank with those pointers in X19 and X20.

[GuardPair.reached](tools/FastpqGuardPair.lean) recovers the first root
from four spilled words and X25 after the second call overwrites the slot.
It derives all five inputs to [GuardHandoff.agrees](tools/FastpqGuardHandoff.lean).
The two products and three 40-byte preimage arguments follow from those
inputs.

[GuardDispatch](tools/FastpqGuardDispatch.lean) follows the registers
from the second probe to the preimage call. Words 203 and 262 leave
carries in X22 and X21. [GuardChild](tools/FastpqGuardChild.lean)
derives the four saved pairs, including the caller’s frame pointer
and relocated return address. At word 359 the helper receives three
pointers into the parent frame. Its return restores SP and resumes
at word 360 with the decision in X0.

[GuardAttempt.executed](tools/FastpqGuardAttempt.lean) proves that the
decision agrees with the decoded program for every 32-byte key and
initial stack. [GuardDenial](tools/FastpqGuardDenial.lean) retains the
writes before each early comparison exit. [GuardProbeExit](tools/FastpqGuardProbeExit.lean)
does the same for either failed root. [GuardKeys.resumed](tools/FastpqGuardKeys.lean)
checks the six saved pairs, SP and X0 as control returns to the validator.
The release-test model writes back the 896-byte region on every exit.

**The node's key check.** The arm64 node at `e3ab3bf1dc1a` inlines
the final preimage check. [DeployPowerDecode](tools/FastpqDeployPowerDecode.lean)
decodes the shared 130-word power routine at both call sites under a
common load slide. [GuardPowerReturn](tools/FastpqGuardPowerReturn.lean)
tracks the 496-byte frame and 16 bytes of nested spills. It recovers the
six saved registers, the return address and every byte outside the
private stack and the 40-byte result.

[DeployOpening](tools/FastpqDeployOpening.lean) follows strict words 8–152.
The canonical check reads the sign before masking byte 31 of its stack
copy. The loader reads the original key through X19. It recovers $y$,
squares it and forms $1-y^2$ and $1+dy^2$. The two serialization tests
compare $1-y^2$ and then $y$ with zero. The remaining subtraction
stores $1-y$ at SP + 248.

[DeployRootSegment](tools/FastpqDeployRootSegment.lean) follows strict
words 153–186 on one stack. The two inputs at SP + 168 and SP + 208
are $1-y^2$ and $1+dy^2$. The products at SP + 464 and SP + 584 pass
directly to the two calls. [DeployRootRun](tools/FastpqDeployRootRun.lean)
follows all three paths through the 108-word square-root routine.
The first call tests an eight-byte tag for zero. The second tests bit
zero of a four-byte load. Either failure reaches strict word 492 and
leaves the old 40-byte payload intact.

Both calls write to SP + 336. [DeployRootPair](tools/FastpqDeployRootPair.lean)
recovers the first result from four spilled limbs and X26 after the second
call reuses that slot. At word 187 the pair agrees with the two Rust
`sqrt` calls in [strict_point.rs](../../crates/iroha_crypto/src/signature/ed25519/strict_point.rs).
`Preserved` identifies the registers and bytes that survive the two
calls, including the field at SP + 248. The theorem requires accessible
memory, a page-aligned slide and separation of the literals and stack.

[DeployValidatorFrames](tools/FastpqDeployValidatorFrames.lean) executes
both prologues. [DeployStrictPrepare](tools/FastpqDeployStrictPrepare.lean)
starts at word 448. Given the fields at SP + 504 and SP + 624, it derives
the operand at SP + 544 and proves the conditions of `Cut` at word 460.
[DeployStrictClose](tools/FastpqDeployStrictClose.lean) executes the power,
square and product, both 105-word pack calls, the four-word comparison
and the return on one stack. [DeployValidatorReturn](tools/FastpqDeployValidatorReturn.lean)
then follows success to the caller with X19–X30 restored. A zero result
branches to validator word 9.

[DeployOpeningTrace.executed](tools/FastpqDeployOpeningTrace.lean)
starts at validator entry for any 32-byte key. A rejected encoding uses
the zero already in W0 at strict word 493. A zero field or a failed root
branches to 492 to clear W0. Both paths restore the saved registers and
reach validator word 9. On success the trace reaches strict word 187
with the two roots and the limbs of $1-y$.

[DeployLift.executed](tools/FastpqDeployLift.lean) follows strict words
187–447. It derives the two operands at SP + 504 and SP + 624 from the
returned roots and live limbs in the same frame. The seven calls in
this interval include two squares and five products.

[DeployValidatorDecision.point](tools/FastpqDeployValidatorDecision.lean)
proves that the projected validator takes the success path exactly when
the decoder returns a point. The run starts with the entry registers
and memory. It returns through X30 on success and reaches validator
word 9 on refusal.
`DeployValidatorDecision.verified` uses the payload, signature and key
from `SignatureRoute.Bound`. [DeployLiftFrame](tools/FastpqDeployLiftFrame.lean)
places the key and nine literals for each valid layout. The proof covers
any placement satisfying the same conditions.

[DeployValidatorStatus.point](tools/FastpqDeployValidatorStatus.lean)
continues through the five diagnostic returns. The extended layout
reserves 2,176 bytes below the validator's active SP and includes the
16-byte weight vector. The strict check decides whether the key decodes.
On refusal, the diagnostic path explains the decision.

[DeployDalekValidator](tools/FastpqDeployDalekValidator.lean) follows
the two diagnostic calls in the pinned node. The decoder covers 2,249
words in 11 functions. The call graph has 93 direct calls and one tail
branch. Summing the decoded SP changes along these paths gives peak
reservations of 1,840 bytes for decompression and 928 for the small-order
check. The loop proof derives the exact number of iterations from W1.
[DeployDalekBranch](tools/FastpqDeployDalekBranch.lean) reconstructs those
94 branch instructions and the two calls from the validator. For any
symbol layout it proves when a direct encoding exists and that it is
unique. [DeployDalekPages](tools/FastpqDeployDalekPages.lean) reconstructs
the six literal address pairs for every page-aligned slide. Both proofs
start from the linked symbols and extracted instructions.
[DeployDalekOperands](tools/FastpqDeployDalekOperands.lean) derives
the two field inputs to the square-root call. For any returned root
within the loose limb bounds, it proves the signed X and the product XY.

[DeployDalekTotal.domain](tools/FastpqDeployDalekTotal.lean) proves that
the diagnostic interpreter returns a result exactly for inputs of 32
bytes. [DeployDalekPaths](tools/FastpqDeployDalekPaths.lean) checks both
decompression exits and the small-order path. The
[simulation](tools/FastpqDeployDalekSimulation.lean) tracks register
values, initialized bytes and spilled words. The [completion proof](tools/FastpqDeployDalekCompletion.lean)
recovers the tag and, on the present branch, all 160 bytes for the
second call. The caller uses the resulting status under its layout
and input conditions.

[DeployDalekCount](tools/FastpqDeployDalekCount.lean) follows the count
load and branch at all eight repeated-squaring sites. Given the input
limbs and storage conditions, the proof derives the field value,
output bytes and restored registers. [DeployDalekPackCalls](tools/FastpqDeployDalekPackCalls.lean)
proves the 32 serialized bytes at both comparison calls.
[DeployDalekShared.agrees](tools/FastpqDeployDalekShared.lean) proves
that the two routines can share one 2,560-byte workspace with arbitrary
initial contents. The point copy and the comparison reuse the memory
left by decompression. [DeployDalekWorkspace](tools/FastpqDeployDalekWorkspace.lean)
binds the result to the signed key and projected caller status.

[DeployDalekCaller.validator](tools/FastpqDeployDalekCallerValidator.lean)
follows the validator from entry to return. It reads the staged key,
runs decompression and branches on the eight-byte option tag. A present
point supplies 160 bytes for the caller's copy. The canonical check reads
the original key and preserves the copy. When the encoding is canonical,
the small-order test reads the copy from the returned stack.
[DeployDalekFlow](tools/FastpqDeployDalekFlowResult.lean) proves that
the tag, present point and return bit agree with the private executions
for any allowed incoming state with the same input bytes. Each entry
has 32 scalar and 32 vector slots. The vector values and condition
codes can vary independently at both calls.
[DeployDalekCaller.verified](tools/FastpqDeployDalekCaller.lean) ties
the returned status, preserved key and restored registers to the signed
transaction under `SignatureRoute.Bound`.
[DeployDalekAgreement.agrees](tools/FastpqDeployDalekAgreement.lean)
shows that the live and projected validators agree on X0, X19–X30,
the return address, SP and every byte outside the scratch region.
The [file proof](tools/FastpqDeployFileEntry.lean) checks the command
prefix, code, constants and dyld streams against a single disk image.
[DeployMach.parse](tools/FastpqDeployMach.lean) reads the 24 load
commands. [DeployMachFix.text](tools/FastpqDeployMachFix.lean) keeps
every byte of `__TEXT` unchanged through rebases and binding.
[DeployFile.validator](tools/FastpqDeployFileValidator.lean) derives
the literal reads and checks the instruction fetches before and after
return. The validator takes the key already in memory or a copy in a
separate caller buffer. [DeployFile.Text.blocks](tools/FastpqDeployFileBlock.lean)
also proves equality for every contiguous block of the 11 Dalek routines
when the mapped bytes supply both the instructions and the literals.
[DeployFile.session](tools/FastpqDeployFileSession.lean) composes those
blocks through both diagnostic call trees and binds the validator result
to the signed key under `SignatureRoute.Bound`. Set `FASTPQ_NODE_IMAGE`
to the absolute path of the pinned arm64 daemon to check all 39 retained
ranges during the archive replay.

[DeployFlow.session](tools/FastpqDeployFlowSession.lean) uses virtual
instruction addresses for both diagnostic call trees. When the strict
test refuses a nonzero key, [DeployFlow.stage](tools/FastpqDeployFlowEntry.lean)
follows validator words 27–31 from the key pointer in X19 through Q0 and
Q1 into the stack and on to the decoder. Each fetch reads the current
memory, including after the store. [DeployFlow.iterations](tools/FastpqDeployFlowLoop.lean)
derives the loop count from the low 32 bits of X1 and the fetched B.NE
instruction. On every positive count the loop reaches the exit exactly
when the evaluator provides enough steps. The decompressor fetches both
its conditional branch and the jump over the absent-point case when taken.
[DeployFlowLinks.links](tools/FastpqDeployFlowLinks.lean) checks 95 BL
sites and one tail branch, including the destination and each BL continuation.
The general return step takes a supplied X30. For the two diagnostic
calls, [DeployFlowBound.session](tools/FastpqDeployFlowBound.lean)
uses each callee's final X30 to fetch validator words 32 and 55.

[DeployConsumer.session](tools/FastpqDeployConsumerSession.lean)
follows the fixed-width signature adapter at `0x107e02ed8` in the pinned
arm64 daemon. The file check covers all 589 words. The execution proof
uses words 0–44 and 574–585. The 480-byte frame sits above the validator. The adapter keeps the
input addresses, length and result pointer in callee-saved registers.
Each key error returns tag 5. For a valid key, an identity encoding of
the signature's first point returns tag 10. Both paths restore SP and
X19–X30 and preserve the inputs. The proof records the three words
written to the result slot without assigning meaning to unused bytes.

On the remaining path, word 45 receives the submitted key in X1 and a
cleared 64-byte buffer in X0. The signature and message remain accessible
through X24 and X23. [DeployConsumer.prepared](tools/FastpqDeployConsumerWitness.lean)
constructs a call for every permitted slide, checked file and input of
lengths 32, 64 and 32. The decision theorem also handles arbitrary message
lengths when the buffers fit. The signed case uses the decoded transaction
and its payload digest.

[DeployConsumer.bound](tools/FastpqDeployConsumerBound.lean) follows this
case to the call at word 567. Words 45–532 match the 488-word constructor
and local arithmetic interval in `KeyText`. The proof projects these
words to `KeyChain.decode`, which returns zero and the decoded point for
every initial slot assignment. [The register and memory interface](tools/FastpqDeployConsumerPoint.lean)
allows arbitrary scratch bytes and clobbered registers. It assumes the
slot results appear in X0 and the output buffer and preserves the saved
pairs and live registers. Native execution of that interface remains open.

The fetched epilogue restores the saved pairs and branches on X0.
For zero status, [29 vector instructions](tools/FastpqDeployConsumerPack.lean)
assemble the two little-endian coordinates followed by the submitted key.
At the branch target `0x100253d68`, X0 names this 96-byte object and
X1–X3 hold the original signature address, message address and length.

[DeployConsumer.verified](tools/FastpqDeployConsumerResume.lean) proves
that the saved register strip survives to this call. Given a normal
return through X30, preserved SP, X19, X26 and saved strip, and intact
inputs and image, the adapter accepts exactly when the low byte of X0
is 255. Success writes eight bytes and preserves the rest of the slot.
Failure writes all 24 bytes. The branches agree with the separately
linked caller after decoding the two result formats.

[DeployVerify.recovered](tools/FastpqDeployVerifyImage.lean) checks the
verifier and its SHA-512 update routine in the same file. The extended
check covers 46 ranges, including 10,028 instruction words and 1,368
literal bytes. [DeployReloc.resolved](tools/FastpqDeployReloc.lean)
proves that the 25 changed words preserve their other fields and reach
the expected targets at every valid slide. [DeployVerify.connected](tools/FastpqDeployVerifyLink.lean)
compares the normalized fetches with the two linked arithmetic routines.
[DeployVerify.load_eq](tools/FastpqDeployVerifyLoad.lean) justifies
skipping the pointer writes when a read lies outside their target range.

[DeployVerify.executed](tools/FastpqDeployVerifyCall.lean) derives the
projected return for every 32-byte key, 64-byte signature and 32-byte
message under the image and buffer conditions. The result agrees with
`SignatureInput.verifyEd` on both acceptance and refusal.
[DeployVerify.verified](tools/FastpqDeployVerifySigned.lean) applies
this result to the signer, signature and payload digest of the same
decoded transfer. The registered proof uses the constructor's slot
model and runs the arithmetic and frame projections in a separate
linked image. The native instruction effects, imported calls, loader,
backend selection and admission cache still require a continuous proof.

[DeployHash.verified](tools/FastpqDeployHashReturn.lean) extends the
check to the padding and compression prefixes and all 80 SHA-512 round
constants. The 49 file ranges include 10,284 instruction words and
2,008 literal bytes. [DeployHash.calls](tools/FastpqDeployHashCalls.lean)
follows the 19 direct call sites in the verifier, six in the update
routine and five in the padding prefix. For the challenge,
[DeployHash.invoke_eq](tools/FastpqDeployHashCompute.lean) proves that
using the normalized code, split IV and round table fetched from the
daemon gives the same block and state as the linked projection. The
caller still uses the modeled memory operations and library contracts.

[DeployBind.verified](tools/FastpqDeployBindSigned.lean) follows the
challenge's six `memcpy` calls and one `bzero` call through the daemon's
branch islands and import stubs. The 60 ranges now cover 10,304 instruction
words, 2,016 literal bytes and two initial pointer values.
[DeployBind.schedule](tools/FastpqDeployBindSchedule.lean) retains both
zero-length calls. [DeployBind.frame](tools/FastpqDeployBindFrame.lean)
proves that the adapter preserves the image up to verifier entry.
[DeployBind.stages](tools/FastpqDeployBindLoad.lean) covers every prefix
of the file-order pointer writes. [DeployBind.firstUse](tools/FastpqDeployBindDispatch.lean)
uses the order of distinct requests observed during hashing. Both read
the unresolved helpers and the binder pointer from the same memory as
the code. The resolver can depend on previous writes. The proofs identify
the requested library and symbols. They leave actual dyld execution,
synchronization and library effects open.

[DeployService.verified](tools/FastpqDeployServiceSigned.lean) connects
the same submitted transfer to the seven calls with resolved slots.
[DeployService.loaded](tools/FastpqDeployServiceLoaded.lean) uses the
daemon's ordinal and the retained library export nodes. Every other
bind keeps the supplied resolver. In a single process,
[DeployService.call](tools/FastpqDeployServiceStep.lean) checks the
deployed BL, both branches, all three stub words and the slot read.
[DeployService.receipt](tools/FastpqDeployServiceRun.lean) runs the
captured short copy and clear paths with the deployed return links.
The 128 bytes read from that process equal the verifier's challenge
block. [DeployService.faults](tools/FastpqDeployServiceBody.lean)
classifies data refusals under arbitrary process permissions for the
mapped short calls. This result uses a selected cache and resolved
pointers. It keeps the caller's context move and trailer writes as
modeled operations. It does not establish system cache selection,
concurrent binding or full native execution.

[DeployPost.verified](tools/FastpqDeployPostSigned.lean) runs the
adapter with the library calls inside the verifier's computation.
[DeployPost.entered](tools/FastpqDeployPostBlock.lean) reads the
padded block, 117 compressor words, the split initial state and the
round table from the process returned by those calls. It checks
execute and read permissions before compression.
[DeployPost.execute_eq](tools/FastpqDeployPostRoute.lean) proves the
same adapter result for every fixed-width input.
[DeployPost.refused](tools/FastpqDeployPostCompute.lean) derives
error 5 for an out-of-range scalar without requiring a library return.
The proof uses the original verifier frame for the saved signature
and point, and a separate image for the group calculation.

[DeployAdmission.certified](tools/FastpqDeployAdmissionSigned.lean)
connects the six instructions ending at the transaction-shaped call
to the general dispatcher, the linked verifier and its return test.
[DeployAdmission.evaluated](tools/FastpqDeployAdmissionExecute.lean)
also covers invalid keys, identity R and verification failures.
The caller starts with two descriptors and a digest in memory.
The archive's `RegisteredPower.admission` uses the same envelope and
witness columns as `wire`. The only direct caller of the fixed adapter
below sets up a TON transcript.

[DeployFlow.Caller.evaluated](tools/FastpqDeployFlowCaller.lean)
covers the specialized caller that loads its signing digest from X22+49.
[Digest.evaluated](tools/FastpqDeployDigestOutcome.lean) starts at
`0x105169c70` after finalization. It follows the marker bit, the two
return objects, the copy at `0x1019963b8` and the result in the caller's
stack slot to the next call on success or failure. The enclosing
function at `0x101996100` has two direct calls into it, both consistent
with specialized checks.

[Step.executed](tools/FastpqDeployNormalStep.lean) follows the
admission code from `0x105bc6fc0`. Given the checked image and stack
conditions, it derives the two local exits or the call to the
transaction check at `0x105bc3b3c` or prepared-key helper at
`0x105bbc890`. It stops at the selected call or local exit. Proving
the subsequent execution up to the raw digest remains open.

The unprepared single-key transaction path returns from hashing
to `0x105bc3dd0`. [Normal.evaluated](tools/FastpqDeployNormalWire.lean)
follows the unaligned copy and the wrapper at `0x107d7e530`, including
the wrapper's own result slot. In the same projected execution,
[Normal.observed](tools/FastpqDeployNormalObserve.lean) identifies the
submitted key, signature and payload digest at the linked verifier,
preservation of X27 and X28, and the store through the original X8.
On success the wrapper writes 255 at its caller's SP+160 and returns
to `0x105bc3ed0`. Failure reaches the error converter. All addresses
are unslid. The accompanying archive's `RegisteredOrdinary.observed`
ties both suffixes to the same envelope, ledger ports and witness
columns under the registered execution conditions.

[PayloadStream.produced](tools/FastpqPayloadTyped.lean) derives the
raw digest from the nine modeled payload fields of the executor record.
For bounded payloads every cut schedule produces the submitted payload
slice with the exact byte count. [PayloadStream.discarded](tools/FastpqPayloadAdmission.lean)
excludes a completed result after a refused field. In the same module,
`PayloadStream.connected` connects the ordinary verifier to this stream.
It checks the typed witness and signature against the submitted envelope,
then proves the corresponding buffer offsets before and after a functional
update to the raw digest slot. The archive's `RegisteredStream.observed`
uses the same ledger record and AIR witness columns for both postings.

[CarriedNative.admission](tools/FastpqCarriedAdmission.lean) follows the
ordinary Ed25519 branch from the dispatcher at `0x105bc6fc0`.
[Route.entered](tools/FastpqAuthorityRoute.lean) reads the transaction
pointer at candidate offset 56. Only the transaction-owned successor at
`0x105bc3b3c` continues into this proof. The prepared singleton, block
batch and two receipt routes require separate verification. The TON
adapter prepares another transcript.

[Layout](tools/FastpqCarriedLayout.lean) specifies the authority and
witness fields in the borrowed transaction. The key occupies the last
32 bytes of the submitted envelope. The 64 signature bytes have offsets
`14+2i`. [Fresh.fresh](tools/FastpqCarriedFresh.lean) constructs a
direct-dispatch state in a modeled image. Production of that state by
the Rust decoder and caller is open.

[Run](tools/FastpqCarriedRun.lean) needs a successful fee reply preserving
the transaction and key. [Validator.executed](tools/FastpqCarriedValidator.lean)
follows the jump table and checks length 32 and at least one nonzero
byte. [binding](tools/FastpqCarriedBinding.lean) supplies the borrowed
key to the account calculation and handles an arbitrary reply preserving
the specified registers and bytes. A clear low tag bit and equality of
all 50 authority bytes select the descriptor write. It returns the
original key pointer, the signature reference at transaction offset 456
and a null bundle. [possible](tools/FastpqCarriedSuccess.lean) constructs
a consistent success and separate refusals for odd tags or different
account bytes. Error handling after those branches remains open.

[Outcome](tools/FastpqAuthorityOutcome.lean) checks the compact parser
reply. Given a valid format and suitable mapping, the comparison succeeds
exactly when the 33 bytes equal the zero tag followed by the witness.
The modeled return restores X21 to the transaction pointer.
[PayloadNative.linked](tools/FastpqPayloadLinked.lean) continues at
`0x105bc3d20`. Its writer, two 208-byte transfers and finalizer use 120
selected instructions. The binary comparison also includes an alternate
load at `0x105bc3dbc` and 64 constant bytes.

[PendingCopy.admission](tools/FastpqPendingAdmission.lean) carries the
same transaction into the writer. [copied](tools/FastpqPendingWriter.lean)
derives the bound of 128 pending bytes from the represented writer
state. [Route.site](tools/FastpqPendingSite.lean) follows the branch
island and stub to the resolved copy slot. [Call.execute](tools/FastpqPendingCall.lean)
runs the mapped instructions with permission to read the source and
write the destination. It uses the scalar proof below 64 bytes and
[Wide.executed](tools/FastpqPendingWide.lean) for 64 through 128 bytes.
[Reply.returned](tools/FastpqPendingReply.lean) proves the caller's copy
and lower-memory conditions. The finalizer resumes on that return.
The code map and byte store are separate. Live resolution, permissions,
allocation, concurrency and faults still need proofs.

[Encoded](tools/FastpqPayloadEncoder.lean) and
[Compressed](tools/FastpqPayloadCompression.lean) describe the two
remaining writer calls. The digest follows from the write list. The
acceptance conclusion requires the submitted payload.

The archive's `RegisteredPending.observed` uses the same request, ledger
record, statement, postings and supplied AIR columns. Live input production,
fee validation, account calculation, compact parsing, serialization,
compression, compilation, linking, loading, runtime semantics and production
witness generation still require proofs.

[DeployWire.layout](tools/FastpqDeployWireBytes.lean) locates the
64 individually framed signature bytes, the compact payload and
the final key in a versioned single-signature envelope.
[DeployWire.submitted](tools/FastpqDeployWireCall.lean) identifies
the original bytes at the modeled verifier entry and the payload
digest in the buffer addressed by X2.
[DeployWire.ledger](tools/FastpqDeployWirePorts.lean) identifies
the executor entry and the archived decimal from this payload.
The archive's `RegisteredPower.wire` supplies both results for
the same statement and witness columns under the replay conditions.
The proof concerns byte values. Live buffer ownership, dispatch
and production witness generation remain open.
[DeployCaller.verified](tools/FastpqDeployCallerSigned.lean) connects
the submitted key, signature and payload digest to the modeled adapter.
[DeployRelink.linked](tools/FastpqDeployRelink.lean) rebuilds all
5,822 words from the retained object and its 19 arm64 relocations
at the supplied daemon addresses. [DeployRelink.slid](tools/FastpqDeployRelinkSlide.lean)
preserves the link over the entire allowed slide range.
[DeployArchiveObject.selected](tools/FastpqDeployArchiveObject.lean)
identifies the first matching symbol and its archive member.
[DeployObject.raw](tools/FastpqDeployObjectRead.lean) reads the verifier
words and selects its 19 patches from 89 text relocation records.
[DeployRelink.recovered](tools/FastpqDeployRelinkResolve.lean) derives
the referenced addresses from the instruction stream.
[DeployObject.connected](tools/FastpqDeployObjectEntry.lean) relinks
every archive with the checked regions and first match. The fetched
words determine the nine resolved target addresses for those records and PC.
[DeployRelink.pairTarget](tools/FastpqDeployRelinkTarget.lean)
checks the page and scaled offset of a linked address.
[DeployRelink.decoded](tools/FastpqDeployRelinkRows.lean) recovers
every resolved branch and literal destination from the finished link.
[DeployRelink.protectedText](tools/FastpqDeployRelinkText.lean)
relates each executable byte in the process to its file offset. The
modeled platform copy and clear paths preserve that correspondence.
[DeployRelink.entered_iff](tools/FastpqDeployRelinkFetch.lean) relates
the branch at word 567 and the executable process reads at its target
to the verdict of the same adapter run. Object production and symbol
placement remain open.
[DeployMir.atCall](tools/FastpqDeployMirVerify.lean) relates the
signature in X1 to a checked split and the modeled verdict.
[DeployMir.halves](tools/FastpqDeployMirSlice.lean) keeps the two
borrows in the same 64-byte range.
[DeployMir.storage](tools/FastpqDeployMirControl.lean) checks local
accesses on the three normal paths of the optimized verifier MIR
using [the generated program](tools/FastpqDeployMirProgram.lean).
[DeployMir.Machine.refines](tools/FastpqDeployMirRun.lean) executes
[the 22 MIR blocks](tools/FastpqDeployMirBlocks.lean) starting from
the arguments. It derives the branch values and proves agreement
with the verifier model for arbitrary service results and failures.
[The block proofs](tools/FastpqDeployMirSteps.lean) check the residual
assumption and identify the assembly destination through X0.
[DeployMir.Machine.erased](tools/FastpqDeployMirEval.lean) recovers
the storage program from the operand model. Both translations from
compiler output run outside the kernel.
[DeployMir.supplied](tools/FastpqDeployMirVerify.lean) reconstructs
the MIR arguments from X0 through X3 and the memory of the same
adapter call. The evaluator receives no independent key, message
or point.
[DeployScalar.scalar_eq](tools/FastpqDeployScalarCall.lean) proves
the scalar conversion for all 32-byte inputs. It uses
[the chunk iterator](tools/FastpqDeployScalarChunks.lean) and the
[generated comparison](tools/FastpqDeployScalarCode.lean).
[DeployScalar.Memory.run_eq](tools/FastpqDeployScalarMemory.lean)
relates each mapped limb read to the comparison operands.
[DeployScalar.atEntry](tools/FastpqDeployScalarService.lean)
checks the stack copy, order constant and outgoing branch in the
same process as the reached call. For a decoded key,
[DeployNegate.call_eq](tools/FastpqDeployNegateCall.lean) uses
[the five generated blocks](tools/FastpqDeployNegateCode.lean)
to reconstruct the negated point.
[DeployNegate.reached](tools/FastpqDeployNegateMachine.lean)
connects the mapped padding return to the same two coordinates
at group entry. [DeployNegate.atEntry](tools/FastpqDeployNegateService.lean)
derives that path from the adapter for every canonical scalar.
[DeployDigest.result](tools/FastpqDeployDigestCall.lean) follows
the three updates and the single-block finish for $R$, $A$ and $m$.
[DeployReduce.result](tools/FastpqDeployReduceMachine.lean) reduces
the 64 digest bytes using the assembled 76-word template.
[DeployChallenge.reached](tools/FastpqDeployChallengeFrame.lean)
identifies both results in the same mapped call, from SP + 512
through SP + 304 to the group frame.
[DeployChallenge.evaluated](tools/FastpqDeployChallengeService.lean)
uses the first four projected services together.
[DeployDouble.archived](tools/FastpqDeployDoubleLink.lean) identifies
the group code and relocations. [DeployEncode.result](tools/FastpqDeployEncodeResult.lean)
proves the four-copy compression formula for arbitrary coordinates.
[DeployPoint.implemented](tools/FastpqDeployPointFrame.lean)
uses all six projected services in the 22-block interpreter.
[DeployPoint.atEntry](tools/FastpqDeployPointService.lean)
follows the same group arguments and result in the mapped caller.
[DeployPoint.written](tools/FastpqDeployPointOutput.lean) identifies
the bytes at SP + 512 and the comparison using the restored X19.
The proof relates compressed bytes across point representations.
MIR extraction and statement classification run outside Lean.
The signature view assumes initialized bytes and leaves host
ownership open.

For ledger recovery, `RegisteredPower.addressable` in the archive's
`RegisteredPower.lean` derives the selected leaf and pool address
bounds from [the mounted plan](tools/FastpqDeployArchiveMount.lean)
and [the granted allocations](tools/FastpqDeployTapeAllocate.lean).
`RegisteredPower.owner_bound` bounds the eight-byte owner value for
every budget. `RegisteredPower.ready_iff` proves that requiring
these facts separately gives the same event on every submission.
An in-range owner value alone cannot establish a live allocation.

[DeploySignedDeltas.bound](tools/FastpqDeploySignedDeltas.lean)
reads the signed amount and both submitted balance changes at the
chosen effect ordinal. Under the publication and authorization
premises, the rows give the two fixed statement updates and the
checked debit and credit of the same execution. For a self-transfer
the credit starts from the reduced balance and restores the opening
balance. The two rows have different positions even for equal keys.
[DeploySignedPorts.bound](tools/FastpqDeploySignedPorts.lean) identifies
the old and new leaf digests in the same 301-column witness at physical
rows 0 and 32,768. Columns 269–276 commit to the old balances and
277–284 to the new ones. All indices start at zero.

[DeployReturn.start](tools/FastpqDeployReturnFetch.lean) reads the
seven prologue words from the resident process. Words 7–10 save the
inputs. [DeploySig.mapped](tools/FastpqDeploySigMap.lean)
derives read access to the signature tail and key coordinates from
the adapter layout. Words 11–12 copy the tail to SP+96.
[DeploySig.gate_eq](tools/FastpqDeploySigGate.lean) checks the branch
using words 13–51 and the order constant in the mapped image.
[DeploySig.route_eq](tools/FastpqDeploySigRoute.lean) takes the error
path for a noncanonical scalar. On fall-through, words 52–53 save the
scalar at SP before words 54–69 initialize the
208-byte context. [DeployUpdate.through](tools/FastpqDeployUpdateChain.lean)
chains the three calls from words 70–81. Each call fetches 93 words,
reads its source and cursor, issues the observed copies and returns
the saved registers, stack pointer and link. The five copies include
two empty ones. [DeploySpill.readback](tools/FastpqDeploySpillFrame.lean)
identifies the 64 stack bytes after each copy batch and cursor write.
[DeploySpill.resumed](tools/FastpqDeploySpillReturn.lean) reads those
bytes for four paired loads, the SP adjustment and the return.
[DeployCaller.aligned](tools/FastpqDeployUpdateAgreement.lean)
proves agreement with the grouped calculation at word 82.

Words 82–111 move the context and compute the length field. Padding
words 0–27 supply the marker, clear and trailer copy.
[DeployPadReturn.returned](tools/FastpqDeployPadReturnTail.lean)
follows words 28–42 and 132–138 through the tag store and return.
[DeployPadReturn.resumed](tools/FastpqDeployPadReturnResume.lean)
uses the restored SP, X21 and link. Words 112–119 read the tag at
SP+512 and select 128 bytes at SP+513. The compressor reads the
chaining state at SP+304 and the relocated round table.

[DeployWide.reduced](tools/FastpqDeployWideRun.lean) follows the
compressor stores at SP+304 and verifier words 120–208. The 13 setup
words serialize the digest at SP+512. After 138 reduction steps the
verifier reads the scalar at SP+304 and the affine code at word 209.
[DeployWide.through](tools/FastpqDeployWideThrough.lean) connects the resulting process to verifier words 209–244.
[DeploySig.affine_ready](tools/FastpqDeploySigAffine.lean) proves the
64-byte output area is clear and the inputs at the group entry are
the reduced challenge, the negated key point and the saved scalar.
[DeployGroup.through](tools/FastpqDeployGroupThrough.lean) uses that
process to fetch 5,546 words from verifier word 245. The two relocated
address pairs at 441–442 and 870–871 select the same 96-limb generator
table. [DeployGroup.run_eq](tools/FastpqDeployGroupMapped.lean) proves
agreement with the linked group calculation. The top digit selects a point
from the first table read. The 63 lower digits select points from
the second read. [Counter.preserved](tools/FastpqDeployGroupCounterCode.lean)
checks the register destinations from the initialization of X19 through
the loop and its four callees. [Counter.digitRead_code](tools/FastpqDeployGroupCounterDigit.lean)
recovers both scalar nibbles from the bit index in X19.
[Counter.turns_eq](tools/FastpqDeployGroupCounterLoop.lean) derives
the 62 taken branches from 252 and the decrement by four.
[Helper.point_x19](tools/FastpqDeployGroupCounterReg.lean) shows
that the final mapped addition returns X19 unchanged. The test at
group word 1097 uses that returned value and exits at zero.

[DeployGroup.productWords_eq](tools/FastpqDeployGroupProducts.lean)
identifies verifier words 2371–2576. Each product runs 98 instructions
before its two stores. The second block starts with the arithmetic
state left by the first. [DeployGroup.canonical_bounds](tools/FastpqDeployGroupBounds.lean)
bounds the four source words and their combined value for both blocks.
[DeployGroup.products_valid](tools/FastpqDeployGroupRun.lean) carries
these bounds to every successful result.

[DeployPadReturn.frameLayout](tools/FastpqDeployGroupSpace.lean)
places the group frame 1,504 bytes below verifier SP.
[DeployPadReturn.helperLayout](tools/FastpqDeployGroupSpace.lean)
places the final addition's six scratch fields another 192 bytes below
that frame. Both bounds derive this space from the adapter layout.
[DeployGroup.last_accumulate](tools/FastpqDeployGroupLastWindow.lean)
isolates the addition at digit zero. After the four nested saves,
the model projects the two input points to the mapped process.
[Helper.linked](tools/FastpqDeployGroupHelperCode.lean)
identifies the call, loop branch and 1,009 helper words.
[Helper.point_eq](tools/FastpqDeployGroupHelperPoint.lean) follows
the loads and stores of all 19 blocks, including the alias between
the first input and the output. X, Y, Z and W remain in memory at
group offsets 160, 192, 224 and 256.
[Inversion.setup_eq](tools/FastpqDeployGroupInvSetup.lean)
reloads Z and initializes 16 words at group offsets 0–127.
[Inversion.steps_eq](tools/FastpqDeployGroupInvStep.lean)
follows each matrix column's loads and stores in order.
[Inversion.advanced](tools/FastpqDeployGroupInvBank.lean) recovers
the two signed operands and the two unsigned cofactors after a spill.
[Inversion.rounds_eq](tools/FastpqDeployGroupInvLoop.lean) relates
the byte map after each back edge to the next packed batch.
[Inversion.run_eq](tools/FastpqDeployGroupInvRun.lean) retains the
three terminal spills and stores the reciprocal at group SP+288.
[Helper.handoff_eq](tools/FastpqDeployGroupHelperStage.lean)
connects the resulting process to the reference calculation.
[DeployGroup.execBlock_loadInputs](tools/FastpqDeployGroupBlock.lean)
interleaves the four paired loads with arithmetic in each product.
[DeployGroup.readback_eq](tools/FastpqDeployGroupOrder.lean) shows
that the second product reads the same Y and reciprocal after the two
X stores. [DeployGroup.delivered](tools/FastpqDeployGroupDelivery.lean)
proves the point readback and register restoration.
[DeployGroup.completed_eq](tools/FastpqDeployGroupHelperTrace.lean)
composes the mapped addition, inversion, products and
register reloads. [Helper.transport](tools/FastpqDeployGroupHelperKeep.lean)
preserves the signature bytes and the resident image across the writes.

The return model reads the six-word frame sequences at words 245
and 2577 on the group path. Both exits use the 31 words identified
by [DeployGroup.returned](tools/FastpqDeployGroupFetch.lean).
[DeployReturn.signatureRead](tools/FastpqDeployReturnInput.lean)
separates R from the scratch area. [DeployReturn.signatureHead](tools/FastpqDeployReturnHead.lean)
identifies R after the seven library calls. The [preservation lemmas](tools/FastpqDeployReturnKeep.lean)
carry it through reduction and affine setup. The group continuation
returns the updated process with both X12–X15 tuples and the
reloaded register pairs.
[DeployReturn.handoffRegs_eq](tools/FastpqDeployReturnRegister.lean)
connects the tuples to the stores at X25 and X25+32. The proof
identifies the coordinate values without a second inversion.
[DeployReturn.handoff_eq](tools/FastpqDeployReturnHandoff.lean)
links four [mapped register saves and reloads](tools/FastpqDeployReturnNested.lean)
to the [four coordinate stores](tools/FastpqDeployReturnPairs.lean).
The stores at SP+512 through SP+575 preserve the saved pairs below SP.
[DeployReturn.storedXY](tools/FastpqDeployReturnOutput.lean) gives
the coordinate readback.
[DeployReturn.comparedXY](tools/FastpqDeployReturnCompare.lean)
proves the three stores replace X with the compressed point.
[DeployReturn.judge_eq](tools/FastpqDeployReturnJudge.lean) uses
the restored X19 to read R from this process. The comparison passes
W0 onward. The adapter uses a separate model for final stack bytes.
[DeployCaller.executeAdapter_eq](tools/FastpqDeployCallerRoute.lean)
carries agreement to the verdict for all inputs of the specified
widths under the existing image and memory conditions.

The model groups the four stack stores before each update's copies.
It preloads the argument instructions and uses the values established
for X20 and Q4 without a continuous register trace through all calls.
The scalar refusal uses the process just after word 12. Success
and comparison failure use the process after the group writes. The
model saves X19 from the signature argument. It still needs a
continuous trace from the initial register assignment to that save.
The model lets the body write arbitrary bytes within the frame's
working area. The native write footprint still needs a proof.
The earlier windows supply two projected points. The counter proof
tracks register effects on normal steps. The proof still lacks the
earlier scratch accesses, full register and control flow across the
calls and the complete register and flag semantics of the packed
divsteps and reductions. The access model returns no process on a
denied operation. Native fault handling remains open. The compressor
link comes from its request.

[DeployPhysicalLinked.session](tools/FastpqDeployPhysicalLinked.lean)
checks all 68 words of the validator caller across its branches.
The prologue saves two register pairs before the strict call.
[DeployPhysical.reached](tools/FastpqDeployPhysicalSplit.lean) joins the
early refusal and final comparison at word 6. An odd result returns
the all-ones status. An even result reaches the 18-word zero test at
word 9. For every 32-byte key, the fetched caller returns the same
modeled CPU state as [DeployPhysical.run](tools/FastpqDeployPhysicalValidator.lean).

[DeployPhysical.session](tools/FastpqDeployPhysicalSession.lean)
checks the diagnostic paths and return. After a strict refusal, the
zero key skips decompression. For other keys the model reads the
decoder’s eight-byte tag at SP+168. A zero tag skips the copy. For a
nonzero tag, ten vector loads and five paired stores copy exactly 160
bytes from SP+176 to SP. The proof checks every byte outside that
destination and all 32 resulting vector registers. The canonical check
uses the original key and preserves the copied point. Its low result bit
selects the short refusal or the call to the small-order test. The caller
fetches the status instructions and all four epilogue words from the
memory left by the calls. The final PC, SP, X19–X30, key, image and
status agree with the validator contract.

The theorem assumes a file accepted by the image checker and a valid
placement. It translates SP, FP and the return link at both diagnostic
boundaries. The Dalek routines still use normalized registers and private
arrays internally. Connecting every instruction and saved byte to the
native process, completing the field arithmetic and deriving the loader
and caller preconditions remain open.

The archive's `RegisteredPower` uses the signed-key results in both bounds.
Run the replay in the `power` directory beside `RegisteredBounds.lean`.

[GuardPoint.exists_point](tools/FastpqGuardPoint.lean) derives the affine
root from the two roots in the strict test. `GuardDecision.accepts` proves
that the projected key check passes exactly when the decoder returns a
point. `reassemble` recovers the submitted key from the packed Y coordinate
and sign.

[GuardBorrow](tools/FastpqGuardBorrow.lean) follows the adapter to the
call at word 13. [GuardTrace](tools/FastpqGuardTrace.lean) follows the
branches decoded from all 68 validator words. After a strict failure,
the validator tests for zero. If the key is nonzero, the validator
stages 32 bytes at SP+336 and reads the decompression tag at SP+168.
A present point triggers a 160-byte copy from SP+176 before the
canonicality check. Only canonical encodings reach the small-order test.
[GuardMove.exact_move](tools/FastpqGuardMove.lean) proves that the direct
byte lookup used in replay agrees with the 15 vector instructions for
every starting memory and vector bank.

[GuardStatus](tools/FastpqGuardStatus.lean) derives the six possible
statuses for arbitrary diagnostic arithmetic results. Only a strict
success continues. [GuardInvoke](tools/FastpqGuardInvoke.lean) shows that
completed calls preserve the borrowed slices under the scratch contract.
The epilogue reloads X19, X20, the frame pointer and the return address.
The ABI model preserves X21–X23. [GuardEntry](tools/FastpqGuardEntry.lean)
uses X19–X23 and the returned memory to pass those same bytes to the
next check. The model still supplies the Dalek arithmetic responses
and the scratch bytes for the diagnostic calls. The adapter rejects a wrong key
length before entering the validator.

[BorrowedLink](tools/FastpqBorrowedLink.lean) locates the 66-word Iroha
adapter, the [551-word key constructor](tools/FastpqKeyText.lean) and
the 11-word Graviola slice wrapper. [KeyInput](tools/FastpqKeyInput.lean)
reads the 32 key bytes as four little-endian words, separates the sign
bit and tests Y against the field modulus. [KeySchedule](tools/FastpqKeySchedule.lean)
tracks the inputs and destinations of the 29 local calls.
[KeyProduct](tools/FastpqKeyProduct.lean) handles unreduced four-word
factors. [KeySquare](tools/FastpqKeySquare.lean) proves the loop count
and canonical result for every positive 64-bit squaring count.

[KeyRoot](tools/FastpqKeyRoot.lean) relates the constructor’s two square
root candidates to the strict decoder. [KeySign](tools/FastpqKeySign.lean)
checks the root and selects the parity specified by the key.
For every key that passes strict decoding,
[KeyChain.decoded](tools/FastpqKeyChain.lean) gives status zero and the
same affine X and Y for any initial scratch slots.
[KeyStore](tools/FastpqKeyStore.lean) follows the overlapping vector
copies in the 336-byte frame. On success the return buffer holds a zero
tag and 32-byte fields at offsets 8 (X), 40 (Y) and 72 (encoded key).
Both error paths write a nonzero tag and an error byte. All three paths
restore the four saved register pairs.

The Graviola path in `SignatureRoute.verify` starts at `GuardEntry.native`.
On success it continues at [SignatureExit.entry](tools/FastpqSignatureExit.lean).
The adapter
checks the signature length and rejects the identity encoding of R
before [KeyMachine.execute](tools/FastpqKeyMachine.lean) fetches the
constructor and produces the buffer. A nonzero tag returns an error
before the wrapper call.

`KeyMachine.supplies` starts with the three borrowed slices outside
the reserved stack area. Under the mapping and strict decoding
hypotheses it derives the inputs to the
[borrowed-key adapter](tools/FastpqBorrowedKey.lean).
`SignatureExit.fromInput` recovers the signature, message, encoded key
and coordinates from the caller frame. The stack reservation includes
288 bytes for the two callers and 2,560 bytes for the verifier.
`SignatureExit.native_eq` supplies the layout and proves agreement with
`verifyEd` for every signature length. `SignatureRoute.fromFrame`
checks X1 and reads the 32 bytes at X0 from the same frame, including
the case where the key fails strict decoding.
[BorrowedCall](tools/FastpqBorrowedCall.lean) proves that Iroha accepts
exactly when the low byte of the verifier's result is `0xff`.

[GroupSites](tools/FastpqGroupSites.lean) matches 65 field operations to
the linked words. [GroupSchedule](tools/FastpqGroupSchedule.lean) proves
the four point helpers correct for the modeled registers and 32-byte
slots, including in-place updates. The product and square proofs cover
all four-word inputs. The reductions track both the residue and its range.
[GroupBuild](tools/FastpqGroupBuild.lean) constructs the eight multiples
of the negated key. [GroupWindows](tools/FastpqGroupWindows.lean) decodes
the calls, starts with the unsigned top digit and processes 63 signed
windows. The two digit streams and the table survive every iteration.

[GroupEquation](tools/FastpqGroupEquation.lean) proves that this calculation
and the binary scalar loops for `[k](-A) + [S]B` give the same affine
coordinates for every decoded key and both scalars below the order.
Projective coordinates can differ by a common factor.
[GroupInverse](tools/FastpqGroupInverse.lean) proves the reciprocal law,
and [GroupArithmetic](tools/FastpqGroupArithmetic.lean) checks the final
field products. `GroupEquation.decision` gives equality of the compressed
points. `SignatureExit.agreement` uses that result on both admission paths.

[InvMachine](tools/FastpqInvMachine.lean) reads the last accumulator’s
Z coordinate at SP + 224. [InvSetup](tools/FastpqInvSetup.lean) checks
49 setup words, normalizes Z and seeds the second cofactor with the
inverse of 2^590. [InvCode](tools/FastpqInvCode.lean) matches the next
979 words against the linked image. Each of ten rounds combines two
20-step blocks and one 19-step block. [InvCombine](tools/FastpqInvCombine.lean)
proves that the packed register updates select the same matrix as 59
individual divsteps. [InvColumns](tools/FastpqInvColumns.lean) tracks the
interleaved products, carries, extractions and stores through nine updates
and the final signed row.

[InvTermination](tools/FastpqInvTermination.lean) proves that the second
operand is zero after 590 steps. The first is then ±1 for nonzero input
residues. [InvLoop](tools/FastpqInvLoop.lean) proves that the scaled
cofactor gives the inverse in this case and zero on multiples of the
modulus. `InvMachine.output` connects the store at SP + 288 to both
products on the original X and Y limbs, including noncanonical inputs.

The projection groups some register operations, including sign preparation
and reduction. TODO: prove the instruction semantics of each group and
match each slot access to the corresponding byte loads and stores.
The proofs assume the ABI, stack and page permissions, ARM instruction
semantics and normal returns from library calls. The key constructor
models its frame, borrowed slice and output buffer as separate byte
regions. Dispatch, dynamic resolution, libc execution, portable
arithmetic and whole-function compilation remain open.

[GroupReplay](tools/FastpqGroupReplay.lean) executes all 5,546 group words
for each of two digests of the 607-byte transfer. Each run compares 5,550
field results at the 65 sites. The replay compares all eight variable
rows and each of the 64 accumulators before reducing the coordinates.
It checks the two scalar streams at every window, the signed operands,
cofactors and matrix at each inversion round, and the reciprocal at SP + 288.
Both affine coordinates and the return codes agree. The signing digest gives
`0xffffffff` and the entry digest gives `5`.
[GroupFieldTests](tools/FastpqGroupFieldTests.lean) checks 4,096 ordered
pairs and 8,256 inputs to both reductions. [InvTests](tools/FastpqInvTests.lean)
checks 105 inputs and nine mapped fetch failures. It also flips one bit
at each of the 4,112 byte positions in the inversion schedule.
[KeyTests](tools/FastpqKeyTests.lean) checks both signs for three direct
roots and five roots that require correction. It also exercises two
zero-X points, 16 decoder refusals and three length-error stores.
The zero-X cases exercise the constructor alone. They fail strict admission.
With the payment modules on `LEAN_PATH`, run the field, inversion and
key constructor tests from `formal/lean`.

```sh
lean --run tools/FastpqGroupFieldTests.lean
lean tools/FastpqInvTests.lean
lean tools/FastpqKeyTests.lean
```

[SignatureRouteTests](tools/FastpqSignatureRouteTests.lean) checks the
full verifier and generator table at both slide limits, including 70
instruction mutations and six denied reads.

Use an isolated Cargo target for the compiled replay. The two source
checks use Python 3.11 or later. The SHA checker reads the locked Cargo
archives and unpacked sources for sha2, digest, block-buffer and graviola.

```sh
export CARGO_TARGET_DIR="$(mktemp -d)"
cargo test --locked -p iroha_crypto --release --lib -- signature::ed25519:: signature::admission::
python3.12 -B scripts/formal/fastpq_sha512.py --check
python3.12 -B scripts/formal/fastpq_scalar_native.py --check
python3.12 -B -m pytest -q pytests/scripts/fastpq_{sha512,scalar_native,sha_replay}_test.py
```

The 194 [native checker tests](../../pytests/scripts/fastpq_scalar_native_test.py)
include changes to the constructor’s location, size, helper targets,
branches and return stores. They require rejection of relocations in
the constructor and the reassembled decoder. They also exercise changes
to the validator symbols, calls, branches and PC-relative data references.
The signed replay checks both digests in the borrowed frame, eight invalid
keys, 81 combinations of keys and diagnostic results and 120 image faults.
It also checks six statuses at each slide limit, 160 combinations of
branch inputs, 65,536 comparison pairs and 48 faults in the Dalek image.
Replacing each of the 68 words with zero in turn must change the
decoded control flow.

The optional `--target-dir` argument of `fastpq_scalar_native.py` checks
the original Graviola archive, five object members and release test binary
by digest. The checker covers 35 relocations including the wrapper call.
It matches all 551 constructor words in the object and executable,
checks that this range has no relocations and verifies the 29 helper
calls and six branches. From 14 pinned Graviola sources it uses rustc
and Clang to reassemble the 492-word decoder, 76-word reduction,
19-word negation and 5,546-word group calculation. It also compares
all 96 generator limbs. A fresh build can choose different symbols
and addresses.
On arm64 macOS, setting `FASTPQ_SCALAR_TARGET` to the absolute
path of that original target in `check_payment.sh` also runs both Rust
routines against Lean and Python. With the payment tools already compiled
on `LEAN_PATH`, run the comparison separately with
`python3.12 -B -m pytest -q -s pytests/scripts/fastpq_wide_replay_test.py`.
It uses the locked Graviola archive and checks the instruction bytes in
the newly compiled Rust test.

[ManifestCodec](tools/FastpqManifestCodec.lean) reconstructs the
ordinary serial inventory digest and the 164-byte complete frame.
[ManifestTree](tools/FastpqManifestTree.lean) proves order and capacity
for the 64-slot application Merkle frontier. With a vector kernel, the
Rust code reduces each group of 32 leaves to one node and carries it into
the frontier at level 5. Without a kernel it carries leaf by leaf.
`Batch.same_root` proves that both paths give the same root. The proof takes
the digests of a kernel to be equal to the scalar ones.
[ManifestIdentity](tools/FastpqManifestIdentity.lean)
proves that the entry and leaf frames and the entire unhashed inventory
determine their inputs. [ManifestEvidence](tools/FastpqManifestEvidence.lean)
identifies the submitted payload hash in the corresponding sparse
leaf and full inventory. The manifest replay compares 264 frames from
the compiled data model on each selected toolchain. Its trees have 0 to
65 leaves.
Regenerate the comparison with the following commands from the root
after caching the locked Cargo dependencies. The plan check also
requires the development object and linked bundle.

```sh
python3.12 -B scripts/formal/fastpq_fiat_source.py --check
python3.12 -B scripts/formal/fastpq_strict_source.py --check
python3.12 -B scripts/formal/fastpq_bundle_load.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"
python3.12 -B scripts/formal/fastpq_plan_moves.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"
python3.12 -B scripts/formal/fastpq_phase_image.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"
bash formal/fastpq_ark/check_payment.sh --standalone
```

[ConstructedPayment](../fastpq_ark/ConstructedPayment.lean) composes
this admission and the serial frame with the joint witness theorem.
[ManifestPayment](../fastpq_ark/ManifestPayment.lean) specializes it
to the source-derived key check and serial manifest and proves the two
probability bounds for this event. Source extraction, grammar semantics,
native signature verification, allocator behavior and error unwinding
remain separate proof obligations.

[IteratorWire](tools/FastpqIteratorWire.lean) checks both outer schemas,
including version, lengths, root markers, query budget and per-frame
and total proof sizes. `IteratorMemory.recovered` installs the initialized
ranges at any permitted addresses. [IteratorLayout](tools/FastpqIteratorLayout.lean)
constructs one such arena for representable limits with proofs at most
2³² bytes. The allocation contract still needs a concrete allocator.

[IteratorLink](tools/FastpqIteratorLink.lean) follows four calls through
the two imports. [IteratorRoute](tools/FastpqIteratorRoute.lean) requires
a resolver for the separately linked objects. The iterator and slice
borrow use 72 captured arm64 words. [IteratorLoop](tools/FastpqIteratorLoop.lean)
proves exhaustion, root order, exact byte totals and the decision for each
child over stable memory. The outer loop and verifier body use their
Lean semantics. The compiler, system loader and runtime remain open.

[IteratorSource](tools/FastpqIteratorSource.lean) evaluates the extracted
Rust expressions for nonzero-sized elements, checked increments and
vector access. [LedgerSource](tools/FastpqLedgerSource.lean) reads the
projected carrier history and membership cut.
[LedgerReplay](tools/FastpqLedgerReplay.lean) derives freshness for
append and tip replacement. [LedgerReveal](tools/FastpqLedgerReveal.lean)
computes the commitment and alias for the covered signed transfer.
[IteratorOrigin](tools/FastpqIteratorOrigin.lean) joins those checks to
the publication history. [SealedRecord](tools/FastpqSealedRecord.lean)
checks the state path and canonical pending record.
[SealedView](tools/FastpqSealedView.lean) derives the pre-block view
through child edits, publication and replacement of the tip. Initial
state, block hashes, edits and outer identities remain inputs.
[IteratorBatch](tools/FastpqIteratorBatch.lean) and
[IteratorPayment](../fastpq_ark/IteratorPayment.lean) tie the same signed
effect to the outer wire, the selected call and its returned root.

[IteratorExports](tools/FastpqIteratorExports.lean) reads the Mach-O
load commands, text and export trie of the captured provider.
[IteratorFlat](tools/FastpqIteratorFlat.lean) executes the two entries
and their internal call with the stack and argument in one memory.
[IteratorRefinement](tools/FastpqIteratorRefinement.lean) compares both
dispatches and their register results with the Rust method models.
[IteratorSelected](tools/FastpqIteratorSelected.lean) passes the address
returned by the iterator directly to the borrow on the updated memory.
It obtains the same ordinal, descriptor address, buffer and length as
the successful modeled admission.
[IteratorMapping](tools/FastpqIteratorMapping.lean) derives the initial
permissions, executable fetches and export trie for the captured 64 KiB
provider image at a 16 KiB boundary. [MappedSelection](tools/FastpqMappedSelection.lean)
uses the same map for symbol lookup and both call paths. Each accepted
frame retains its own proof bytes, limits, ordinal and returned root.
The proof allows edits that preserve the initially read-only cells.
[IteratorProcess](tools/FastpqIteratorProcess.lean) places the mapped
code, 112-byte stack, 24-byte cursor and descriptors in one byte-addressed
process. [ProcessContinuity](tools/FastpqProcessContinuity.lean) threads
that process through every advance, borrow and the final exhausted call.
The modeled verifier consumes the bytes and limits read from the resulting
process. The intervening caller may change registers subject to the
saved-register constraint. It makes no stores.

[IteratorFixups](tools/FastpqIteratorFixups.lean) checks the retained
header, text, trie, rebases, bind programs and original pointer words.
It derives the installed image from a file of the expected size and
external symbol values. It checks only the ranges used by this model.
[ProcessPlacement](tools/FastpqProcessPlacement.lean) constructs disjoint
addresses for this provider and its stack and cursor, using at most 131
candidates per search. [LocatedPayment](tools/FastpqLocatedPayment.lean)
proves that moving the provider there preserves the prepared bundle,
ownership, admitted evidence and returned state. It fixes one context for
all satisfying witnesses of the selected statement. These placements are
choices in the model. They do not predict the host process's layout.
[IteratorOwner](tools/FastpqIteratorOwner.lean) derives disjointness
and cleanup from checked grants, including release of an initialized
prefix on failure. [IteratorExecution](tools/FastpqIteratorExecution.lean)
combines the storage history, frame ownership, symbol lookup and ordered
results. [ProviderPayment](../fastpq_ark/ProviderPayment.lean) exports
the witness and probability results for this admission function.
Runtime image selection, native allocator responses, the source of the
ledger reads and the full compiler translation remain open.

[FieldDebit](tools/FastpqFieldDebit.lean) compares the two prefix
readers with stable thread-local lookups during each read.
[TransactionFields](tools/FastpqTransactionFields.lean) compares the
record and field decoders on the nine payload fields and four envelope
fields, using the same child codecs and attachment binding.
[TransactionSpans](tools/FastpqTransactionSpans.lean) shows that
a successful compact decode fixes the minimal prefix and body bytes
at every step. The original record must be the canonical concatenation
of exactly nine payload fields or four envelope fields, respectively.
[TransactionBodies](tools/FastpqTransactionBodies.lean) connects each
child call to the slice and counters at that position.
[PayloadValues](tools/FastpqPayloadValues.lean) proves that packing the
ordered field bodies gives back the exact payload.
[SignatureCursor](tools/FastpqSignatureCursor.lean) proves that inspecting
all byte frames together gives the same bytes as visiting them in order.
[SignatureCharge](tools/FastpqSignatureCharge.lean) tracks the sequence
ceiling, element and byte debits, including partial refusal. Empty and
all-zero values fail. [SignedFields](tools/FastpqSignedFields.lean) checks
the 64-byte requirement for the Ed25519 payment and reads the Single
witness. The generic signature decoder permits other lengths.

[ChargedPayment](tools/FastpqChargedPayment.lean) constructs the signature,
payload and key from the minor-zero compact record and checks the typed
payload, strict signature and ledger rules. The remaining child callbacks
can fail, consume bytes or update counters. They cannot supply a different
payload, signature or key. [ChargedSelection](tools/FastpqChargedSelection.lean)
proves that this admission succeeds exactly when the field walk and
provider admission both succeed on the same bytes. Its witness theorem
uses the original candidate statement.

[PaymentChildren](tools/FastpqPaymentChildren.lean) specializes the
compact record to the single Ed25519 transfer. It reads the network,
authority, time, optional fields and key under the active limits. The
generic interface accepts three reader effects and checks the original
bytes against the instruction, fee and metadata decoders. [PaymentEvidence](tools/FastpqPaymentEvidence.lean)
locates the account and key in that walk and proves that the signature
uses the same payload. [PaymentExecution](tools/FastpqPaymentExecution.lean)
joins the walk, selected ledger effect and continuous iterator process.
[BudgetPayment](../fastpq_ark/BudgetPayment.lean) exports its witness and
probability theorems.

[CompoundDebit](tools/FastpqCompoundDebit.lean) proves that reordering
owners within each successful debit preserves the resulting store. On a
failed attempt it retains the committed prefix. For one active owner the
change in each counter suffices to replay a refusal. [PaymentAccounting](tools/FastpqPaymentAccounting.lean)
specializes the three effects to ordered charge lists. Every successful
walk charges 146 elements plus the compound element charges. The byte
total is 367 plus the payload length, the sum of the nine body lengths
and the compound byte charges. The constant includes the signature,
account and key sequence charges, key backing and three other envelope
bodies.

[ComputedPayment](tools/FastpqComputedPayment.lean) fills in all three
readers. [InstructionDebit](tools/FastpqInstructionDebit.lean) derives
transfer widths and native magnitude storage. [InstructionLimits](tools/FastpqInstructionLimits.lean)
gives the exact limits and first refusal. [FeeDebit](tools/FastpqFeeDebit.lean)
accounts for each authority-paid limit. [MetadataDebit](tools/FastpqMetadataDebit.lean)
accounts for map storage, name scratch space and nested JSON values.
[PaymentRefinement](tools/FastpqPaymentRefinement.lean) proves that
checking guards in order preserves successful stores and the verifier
decision. [PaymentSchedule](tools/FastpqPaymentSchedule.lean) reconstructs
the ordered requests from the signed body and proves their total agrees
with the bill for the authenticated payload.
[PaymentAuthorization.submitted](tools/FastpqPaymentAuthorization.lean)
uses the two paths of the original candidate to identify both holdings,
binds the signer to the permission on the resolved debit key, and relates
each witness to that execution. The path dictionary comes from the
modeled ledger. This independent check still needs a proof that all Rust
routes authorize the final key. The reader assumes canonical
text, the 64-bit layout, stable owners, allocation responses and synchronous
returns. It does not model malformed child diagnostics or unwinding.

Set `FASTPQ_CHILD_COSTS` to the directory containing `child-input.txt`,
`child-lean.txt` and `child-whole.txt` for offline replay. Lean receives only
wire bytes, limits and reader labels. For a fresh comparison of the order
of reservations, run `python3.12 -B scripts/formal/fastpq_child_trace.py DIR`
with a fresh directory, then set `FASTPQ_TRACE_DEPS` to its
`target/debug/deps`. The ordinary build supplies decisions and counters.
The isolated build also records zero-length requests.

The 607-byte fixture has a 606-byte signed body. A separate comparison
probes the instruction, fee and metadata readers individually. The Lean replay checks the counters on entry before applying
each measured delta. The whole-record decoder supplies the independent
expected decision and final counts. Set `FASTPQ_PAYMENT_BUDGET` to the
directory containing `tx.bin`, `budget.txt` and `whole.txt` for offline
replay. Set `FASTPQ_ITERATOR_PROVIDER` to the captured arm64 library to
check its fixups and the single-byte negative controls.

[ResolvedAuthority](tools/FastpqResolvedAuthority.lean) compares the
source key calculation before and after caching under stable reads.
[RouteHint](tools/FastpqRouteHint.lean) computes ambient hints. A bare
restricted holding on the universal route can acquire a scope from
the account’s unique binding. [RoutedDebit](tools/FastpqRoutedDebit.lean)
checks the actual debit principal on a changed key before destination
admission. A fresh resolution after creation or bilateral validation
requires a new check. The read-only ambient branch retains its earlier
authorization. The caller still performs the second fallible hint read.

[GrantLookup](tools/FastpqGrantLookup.lean) checks custody, ownership and
direct and role tokens. [GrantRendering](tools/FastpqGrantRendering.lean)
proves recovery of the two address components for any fixed-width
checksum functions. [GrantCapacity](tools/FastpqGrantCapacity.lean)
bounds the asset writer by 32 bytes and the account writer by 204 bytes.
[RoutedPayment.submitted](tools/FastpqRoutedPayment.lean)
uses the signed payload, accepted route and lookup at the submitted
debit path. It derives permission in the view used for that holding.
The ledger reads, non-source policies, path dictionary and successful
JSON writes still come from outside the model.

[TransferAuthority](tools/FastpqTransferAuthority.lean) derives the three
permission checks and the recorded plan from successful execution in
the ISI model. Check it separately after building Iroha.

```sh
lake build Iroha
lake env lean tools/FastpqTransferAuthority.lean
```

[BoundPayment.submitted](tools/FastpqBoundPayment.lean) joins the
routed payment to the placed iterator. [IteratorPlacement](tools/FastpqIteratorPlacement.lean)
models publication of both lazy pointers. [IteratorCached](tools/FastpqIteratorCached.lean)
uses their bytes at each call through exhaustion. The initial memory and
input writes must leave both slots free. Import addresses and the selected
provider still come from the loader model.

[LedgerPayment.submitted](tools/FastpqLedgerPayment.lean) replays the
ISI model for the signer, source, recipient and amount in that same
transaction. It needs successful replay and agreement at both allocated
paths. All witnesses then use one plan and one pair of holdings.

[DirectTransfer](tools/FastpqDirectTransfer.lean) proves that an absent
contract context or absent swap debit preserves the signer's entire
transfer program, including refusal when the source check fails.
[TransferDispatch](tools/FastpqTransferDispatch.lean) reads fields four
and nine of the signed payload. It recovers the same single transfer
with no attachments. On the registered Initial path, the ordinary
caller supplies neither a contract context nor a signed swap debit.
For any values of the remaining snapshots, `TransferDispatch.bound`
joins that call to the recorded plan, final world, four AIR leaves
and the two public roots. The paths meet at the same root within each
witness. The enclosing payment check authenticates the payload. The
host selects the executor and the registered handler.

[DispatchMir](tools/FastpqDispatchMir.lean) interprets the two direct
instruction adapters. It tracks local initialization, copies and moves.
[InitialPermission](tools/FastpqInitialPermission.lean) checks the owner
first. A non-owner must have an account before the executor checks the
holding and then the asset definition. A missing account propagates a
lookup error even when a role record exists.
[InitialGate](tools/FastpqInitialGate.lean) follows blocks 295 through 312
of the Initial executor. Its return path preserves the caller. The model
stops at return from the authorized call, permission refusal, a lookup
error or the first edge to cleanup. It leaves cleanup itself to the runtime.

[DispatchFeeMir](tools/FastpqDispatchFeeMir.lean) follows the signed
transaction through `ExecutionFeeInput::new`, both calls to `transaction()`,
validation and the Initial executor. On the singleton path, the meter
reads the same transaction that supplied the authority and original
instruction slice. The first item and its index agree with the closure
borrow. The replay checks 35 rows of local assignments and calls across
nine Core MIR items.

[DispatchOrigin](tools/FastpqDispatchOrigin.lean) classifies an instruction
at the call in the meter. The signed singleton supplies the address in X2,
zero in X3 and the direct-body flag in X4. A direct origin requires a
journal or a seal, a direct body, no executing callback and the original
slot address. The network entrypoint, call and transaction hashes must
match the signed entrypoint digest. The entrypoint index need only be
present. The instruction index must fit in a `u32`.
A copy at another address retains a derived origin. Batch indexing counts
contract calls, even though those positions have no instruction pointer.
The MIR proof takes typed transaction and state reads as inputs.

[DispatchScope](tools/FastpqDispatchScope.lean) interprets the 31 MIR
blocks of `with_trigger_lifecycle_origin`, including its own cleanup
blocks. With no journal, the callback runs directly, even if a previous
transfer left a seal. With a journal, the scope installs the supplied
origin, calls the callback once and restores the previous origin in
whatever journal remains. The callback may change the origin, replace
the journal or transfer it out. Both success and validation error
return normally.

On a caught panic, restoration precedes refusal. The scope marks any
existing seal as violated, replaces a missing failure or an output limit
with a refusal, and preserves an earlier allocation failure or refusal.
It resumes unwinding with the same payload. The cleanup blocks skip
values already moved. `helperPaths` separately checks the live values
to drop if a helper itself unwinds, including termination if a destructor
panics during cleanup.

The payment runner compares Lean's adapter instructions and Initial gate
edges with the retained tables. With Core MIR it also checks all 31
lifecycle blocks, including the unwind target of `resume_unwind`. For a
fresh comparison against the full Core library, run from the repository root.

```sh
work=$(mktemp -d)
(
  cd formal/lean
  mkdir -p .lake/build/lib/lean
  lake env lean --root=tools -o .lake/build/lib/lean/FastpqDispatchScope.olean tools/FastpqDispatchScope.lean
  lake env lean tools/FastpqDispatchScopeReplay.lean > "$work/scope.txt"
)
CARGO_INCREMENTAL=0 python3.12 -B scripts/formal/sumeragi_reducer_mir.py --emit iroha_core "$work/core.mir"
python3.12 -B scripts/formal/fastpq_transfer_dispatch_mir.py --mir "$work/core.mir" \
  --lean formal/lean/tools/FastpqDispatchMir.txt --gate formal/lean/tools/FastpqInitialGate.txt \
  --scope "$work/scope.txt"
python3.12 -B scripts/formal/fastpq_dispatch_origin.py --mir "$work/core.mir" --extract "$work/dispatch-origin.mir"
python3.12 -B scripts/formal/fastpq_dispatch_fee_mir.py --mir "$work/core.mir" --extract "$work/dispatch-fee.mir"
FASTPQ_TEST_CORE_MIR="$work/core.mir" python3.12 -B -m pytest -q pytests/scripts/fastpq_{transfer_dispatch_mir,dispatch_origin,dispatch_fee_mir}_test.py
cargo test --locked -p iroha_core --lib trigger_lifecycle::
```

Set `FASTPQ_DISPATCH_MIR`, `FASTPQ_DISPATCH_ORIGIN_MIR` and
`FASTPQ_DISPATCH_FEE_MIR` to `$work/core.mir` for the payment runner.
The last two also accept the corresponding extracted selections.
The origin replay checks the 34-block selector against Lean's control
projection and another 18 blocks in the derived selector and three
closures. The fee replay compares the rows emitted by
[DispatchFeeMirReplay](tools/FastpqDispatchFeeMirReplay.lean) with Core's
local operands. The checks pin the MIR items by hash. Intervening call
effects and the mapping from MIR locals to live addresses remain open.

<a id="metered-instruction-dispatch"></a>

[DispatchNative](tools/FastpqDispatchNative.lean) executes both arm64
adapters at their Core object offsets. Fifteen instructions reach the
policy call. If the four entry references denote the Initial executor,
transaction, signer and signed transfer, the projected program produces
the recorded final world. On normal resumption with the saved stack
words intact, five instructions restore the caller's frame, stack and
return address. The memory model uses a separate 240-byte stack window.
The adapter proof assumes valid references. The policy body and its
unwind edges are outside the retained adapter instructions.

[DispatchBorrow](tools/FastpqDispatchBorrow.lean) tracks the Initial
executor clone, the loan of the transaction overlay and the signer and
instruction borrowed from the signed payload.
[DispatchIterator](tools/FastpqDispatchIterator.lean) constructs the
arm64 iterator for a one-element slice. The first call yields index zero
and the original pointer. A second call on the advanced cursor reports
exhaustion. [DispatchCapture](tools/FastpqDispatchCapture.lean) follows
the meter's saved arguments and packs the closure on the live item path.

[DispatchConstructor](tools/FastpqDispatchConstructor.lean) models the
arm64 fee constructor, its `Cell` and `OnceCell` initializers and the
transaction accessor in byte memory. The first word of the 80-byte
fee input holds the transaction pointer. Three `memcpy` calls use the
byte-copy model below. [DispatchFee.capture](tools/FastpqDispatchFee.lean)
follows the fee input from X3 through the meter's spill and reload.
It reads the transaction pointer into SP+816, just beyond the scratch
word at SP+812. The origin call loads that pointer into X1. The model
requires valid storage and preservation of the private slots across
omitted instructions.

[DispatchFootprint.preserved](tools/FastpqDispatchFootprint.lean)
proves that the constructor and its helpers leave every byte outside
the 288-byte stack region and the 80-byte output buffer unchanged.
[PlanStorage.captured_witness](../fastpq_ark/PlanStorage.lean) uses
that result to carry the journal through construction. The initial
world pointer, journal tag and 12-byte origin must lie outside these
two regions.

[DispatchOriginWords](tools/FastpqDispatchOriginWords.lean) records
the Core instructions for origin selection and journal access.
[DispatchOriginLayout](tools/FastpqDispatchOriginLayout.lean) relates
the 12-byte arm64 value to its Rust variant. Tag 0 carries a direct item
index at offset 4. For tag 1, the word at offset 4 indicates whether
offset 8 holds a callback index. Tag 2 stores the invocation policy in
byte 1 and its callback index at offset 4. Padding is unconstrained.

[DispatchDecision](tools/FastpqDispatchDecision.lean) checks the eight
conditional branches against the typed selector and follows both early
returns. [DispatchSelect](tools/FastpqDispatchSelect.lean) constructs
the derived origin, preserving an enclosing callback index. It follows
`u32::try_from` and both branches of `Result::map_or`. An index above
`u32::MAX` returns the derived value.
[DispatchProvenance](tools/FastpqDispatchProvenance.lean) follows the
selected result into the buffer at meter SP+6452 passed in X8. The
meter copies eight bytes and then four bytes to SP+9360 and passes
that address in X1 to the lifecycle scope.

[DispatchGuards.trace](tools/FastpqDispatchGuards.lean) follows the
same meter call through the selector and back to the lifecycle setup.
For an ordinary instruction vector the eight decisions follow from
registers, memory and successful digest calls on the signed transaction.

* [DispatchFlags](tools/FastpqDispatchFlags.lean) checks the journal
  first. If it is absent, even a seal containing `Some(false)` enables
  tracking. The selector reads the direct-body bit from X4 and tests
  the 16-bit callback depth at State offset 9788. After all three
  digest matches it checks whether the entrypoint index is present.
  [DispatchOptions](tools/FastpqDispatchOptions.lean) decodes the seal
  byte and the index tag at State offset 320.
* [DispatchSlot](tools/FastpqDispatchSlot.lean) reads the body tag,
  pointer and length at transaction offsets 160, 168 and 176.
  [DispatchSlice](tools/FastpqDispatchSlice.lean) proves the lookup
  for any valid represented slice and 64-bit index. Out of bounds it
  returns null. Otherwise the candidate must point to the signed
  16-byte slot itself. This index in X3 is distinct from the entrypoint
  index. The native proof covers the ordinary vector branch.
* [DispatchGuardFrame](tools/FastpqDispatchGuardFrame.lean) carries
  these fields and the journal through fee construction. The world
  pointer, journal header and origin, seal, depth, index tag and
  transaction header must lie outside both constructor write regions.
* [DispatchIdentity](tools/FastpqDispatchIdentity.lean) recovers the
  digest implementation installed by the charged admission gate.
  Successful memo replies for that transaction agree on the external
  payload digest across all modeled interleavings. The proof constructs
  a cold publication followed by a cache hit.
* [DispatchDigest](tools/FastpqDispatchDigest.lean) follows the two
  16-byte transfers and the tag store for each digest option. The
  selector compares the network entrypoint at State offset 9909, call
  at 9876 and transaction at 9942, in that order. Conversion from
  `HashOf` to `Hash` preserves all 32 bytes. The 99 bytes holding these
  three options must also lie outside the constructor's writes.
* [DispatchCompare](tools/FastpqDispatchCompare.lean) checks the
  three instances of option inequality. The native code reads the
  payloads only if both options are present. The proof works for any
  `memcmp` whose 32-bit result is zero exactly when the 32 bytes match.
  Two cross-object branches exceed the signed range if their member
  offsets are used as absolute addresses. The example places the two
  data model members at separate bases and uses one `memcmp` stub.

[DispatchJournal](tools/FastpqDispatchJournal.lean) derives the getter's
tag byte from the journal's representation. A first word of 2 at the
journal address means the journal is absent. The getter then returns
tag 255 and the scope calls the callback directly. A seal alone can
enable the origin selector without taking the wrapped branch. With a
journal, the scope saves the previous origin and installs the selected
one. It reloads the world pointer after the callback and restores the
saved value in the current journal, even if the callback replaced it.
If the journal has left the transaction, the setter leaves memory intact.

[DispatchCopy](tools/FastpqDispatchCopy.lean) proves that sequential
byte copies between disjoint ranges preserve each little-endian word.
[DispatchPacket](tools/FastpqDispatchPacket.lean) applies this to the
40-byte closure and its 48-byte wrapper with the State pointer.
[DispatchLifecycle](tools/FastpqDispatchLifecycle.lean) recovers the
same arguments on both branches of the origin tag.
[DispatchCaller](tools/FastpqDispatchCaller.lean) tests the custody slot.
An absent attachment enters the direct adapter. A present attachment
stops the proof at the other branch.
[DispatchHandoff](tools/FastpqDispatchHandoff.lean) resolves the four
references at entry. X8 carries the indirect result buffer. Normal
return preserves X0 and X1 through the three modeled frames.

On the wrapped branch, [DispatchUnwind](tools/FastpqDispatchUnwind.lean)
and [DispatchTransit](tools/FastpqDispatchTransit.lean) follow the five
48-byte copies from the input of `catch_unwind` to the callback thunk.
The thunk recovers the 40-byte closure and loads the State pointer from
the sixth word. [DispatchPages](tools/FastpqDispatchPages.lean) proves
how an `ADRP`/`ADD` pair encodes a callback address. `DispatchTransit`
applies this to `do_call` and `do_catch` and checks both indirect
`BLR` sites in `__rust_try`.

[DispatchResult](tools/FastpqDispatchResult.lean) follows six copies of
the 120-byte result back to the lifecycle frame on normal return.
After the origin setter returns, [DispatchOutcome](tools/FastpqDispatchOutcome.lean)
checks the first word. If it differs from the reserved panic value
`2^64 - 2`, two further copies deliver all 120 bytes to the meter's
result buffer. This establishes byte preservation across eight copies,
including for a returned validation error. The inner Rust result layout
and initialization still require a separate proof.

[DispatchResume.connected](tools/FastpqDispatchResume.lean) follows the
same policy call through the adapters and closure to the selected return
path. On the direct path, the policy writes into the meter's own buffer.
Two signed jumps reach the shared epilogue. On the wrapped path, the
proof uses the copy addresses produced by the native instruction windows.
For a normal result with a nonreserved first word, both paths preserve
every byte from the buffer passed in X8 and restore the meter's stack
and frame pointers and return address.

[DispatchPanic](tools/FastpqDispatchPanic.lean) starts when the host
unwinder restores the `__rust_try` frame and supplies the exception in
X0. If the cleanup import returns two payload words, the catch path sets
the panic marker and saves both words. The lifecycle branch recovers
them before refusal. The native proof identifies the `panic_cannot_unwind`
call site if cleanup itself unwinds. Exception delivery, cleanup library
behavior, payload ownership and the native refusal and resume routines
remain external.

[DispatchMeter.verified](tools/FastpqDispatchMeter.lean) joins these
results to the singleton path. The signed fields establish one instruction
and no attachments. X5 carries the count and X7 encodes absent custody
as zero. Both branches preserve the spilled custody word and deliver
the same references for any 12-byte origin result and tag byte.
`DispatchProvenance` specializes this result to the selected origin and
the getter's tag. `DispatchGuards.verified` joins this execution to
all eight tests for the singleton transfer. The proof assumes
the Core ABI, valid borrows and field layouts, and agreement between
the signed vector and the meter's input slice. It requires separate
stack storage, preservation of live fields and private slots across
omitted calls, normal helper returns and the copy and comparison
contracts. The general result uses successful replies from the memo model.

[DispatchWarm.trace](tools/FastpqDispatchWarm.lean) specializes this
trace to two cache hits. [DispatchMemo](tools/FastpqDispatchMemo.lean)
follows the order argument through the atomic helper to `LDAPR` at
transaction offset 504. A nonzero word sends the caller to the cold
branch without reading the digest. A zero word exposes the 32 bytes
at offset 472. The successful arm writes tag 255 and the digest.
`Result::expect` reads the tag and moves the bytes to its caller.
The two hash methods return the digest at selector stack offsets 133
and 296. The second method passes it through two type conversions.
`DispatchMemo.observed_iff` requires the visible bytes to encode the
external entry digest on a hit.

[DispatchWriter](tools/FastpqDispatchWriter.lean) starts from a successful
`Try::branch` result or a prepared identity for the same transaction.
It follows both callbacks through the two 16-byte stores at offsets 472
and 488. The stores preserve the eight-byte synchronization word. A
refused computation skips initialization and copies all 96 error bytes.
[DispatchAtomic](tools/FastpqDispatchAtomic.lean) checks the whole-word
compare and exchange, waiter registration and the exchange that detaches
the queue. [DispatchPublication](tools/FastpqDispatchPublication.lean)
proves exclusive initialization for one immutable transaction. Completion
requires the stores and freezes the cell. An unwinding initializer leaves
the cell poisoned and a later caller can retry.

[DispatchAcquire](tools/FastpqDispatchAcquire.lean) lets each byte come
from any stored version. On observing completion it requires an acyclic
order from store to release, release to acquire and acquire to load,
with an edge from a stale load back to the latest store. `order_iff`
shows this is equivalent to reading the newest version at every byte.
This supplies the digest condition for a hit without assuming atomic
16-byte loads. [DispatchCache.selected](tools/FastpqDispatchCache.lean)
also covers a first miss followed by a successful computation and a
normal return from `get_or_init`. Even if another writer wins, the
caller reloads the published value. Both hash methods then supply the
same digest to the selector. For any valid layout and arbitrary initial
bytes, [DispatchLookup.available](tools/FastpqDispatchLookup.lean)
constructs a cold lookup, a hit on the resulting memory and a retry
after a different owner poisons the cell.
[PlanPublication.captured_witness](../fastpq_ark/PlanPublication.lean)
applies this result to the transfer and AIR statement in `PlanBounds`.
The proofs assume valid frames, the typed writer inputs and these event
histories. Deriving them from the linked serializer, Rust library and Arm
memory model remains open, as do waiter lifetimes, parking, wakeup and
exception delivery. The results concern safety on return.

[DispatchNetwork](tools/FastpqDispatchNetwork.lean) recovers the external
slot, signed owner, envelope and execution index from the block position
and authentication evidence. The prepared-owner ordinal counts signed
inputs. The Network index counts block slots. The single instruction
has ordinal zero. On the shared-reference path, the model follows the
index stores and three digest writes in `bind_source`, then the call
and transaction writes in the executor. It requires preservation of
the affected fields between writes, a live journal or seal, and zero
callback depth. It does not infer pointer equality from equal digests.

[DispatchRetention](tools/FastpqDispatchRetention.lean) follows the
prepared owners after static validation. On a successor block the node
retains one receipt per signed input if the reservation succeeds. A
failed reservation leaves the new block's vector empty. Taking the
vector clears it. [DispatchReceipt](tools/FastpqDispatchReceipt.lean)
reconstructs the four length-prefixed fields of the bare signed body.
The 2,048-byte scratch path and the successful streaming path hash the
same bytes. [DispatchValidation](tools/FastpqDispatchValidation.lean)
separates encoding this body from encoding the payload for a fresh
signature check. A matching receipt skips the latter. Both traversals
distinguish local deferral from invalid encoding. The payment theorem
derives signature validity independently of the receipt.

[DispatchFreeze](tools/FastpqDispatchFreeze.lean) handles worker
completion order, serial fallback, timestamps and the physical fraud
filter. [DispatchOrder](tools/FastpqDispatchOrder.lean) shows that
permuting reveal positions leaves an External input at its original
index. Windowing, one resume and payment runs preserve that order. That a
run has the outcome of ordinary execution is compared by native tests.
[DispatchAdmission](tools/FastpqDispatchAdmission.lean) connects the
validator to this traversal. A completed prefix has yet to consume
the selected reference. A second take fails.
[DispatchQuarantine](tools/FastpqDispatchQuarantine.lean) orders admitted,
flagged inputs by the 32-byte entry hash and then by index. The frozen
prefix determines which can enter the overlay. An absent quarantine
field takes the ordinary branch.

These results use the block reader's material and gate observations.
Batch verification, allocator and codec outcomes, JSON conversion,
worker execution, live policy reads and the guards between admission
and overlay dispatch still require correspondence with the running node.

The deploy proofs use arm64 code generation units at `e3ab3bf1dc1a`.
[DeployWorker](tools/FastpqDeployWorker.lean) recovers the engine's
verification policy, the registry address and the six words passed to
Rayon by `RealProofEngine::verify` in [Core unit 46](tools/FastpqDeployWorker.ll).
[DeployPolicy](tools/FastpqDeployPolicy.lean) reads the five
decode limits from the initialized engine bytes and follows them into
the Norito context for that captured job. The configured sidecar cap
only tightens the wire limit. The decode scope retains any stricter
parent limits. These results leave the scheduler's execution of the
captured closure open.

[DeployRegistry](tools/FastpqDeployRegistry.lean) follows the worker
choice in [Core unit 32](tools/FastpqDeployRegistry.ll). A worker on
the target registry calls the verifier directly. A caller outside
Rayon uses the [lock latch](tools/FastpqDeployCold.lean). A worker on
another registry uses the [spin latch](tools/FastpqDeployCross.lean).
[DeployExecutor](tools/FastpqDeployExecutor.lean) tracks both queued
jobs. [DeployHandoff](tools/FastpqDeployHandoff.lean) relates the
three sets of operands, the 224-byte expectation copy and the two job
slots. It decodes the verifier's first eight bytes to prove that a
defined result is distinct from the job's empty and panic tags.

[DeployWait](tools/FastpqDeployWait.lean) follows the
[Rayon wait loop](tools/FastpqDeployWait.ll) through arbitrarily many
misses. [DeployPublication](tools/FastpqDeployPublication.lean) proves
that an acquire read of 3 must observe the executor's exchange. None
of the four sleep transitions can write 3 or change a latch set to 3.
[DeployLock](tools/FastpqDeployLock.lean) tracks the other queued
route through mutex acquisition, condition waits and flag reset.
[DeployLockPublication](tools/FastpqDeployLockPublication.lean) locates
the executor's unlock before the successful observation, even after
spurious wakeups. Each publication proof derives agreement on all 472
result bytes for a normal verifier return and successful cleanup. Both
use the same ordering and coherence rules. They assume a single live
job slot, exclusive writers and correct atomic or mutex semantics.
Queue ownership, progress and the platform implementation remain open.

[DeployPool](tools/FastpqDeployPool.lean) follows the
[allocation guard](tools/FastpqDeployPool.ll) at the start of the nested
ordinary-effect verifier. It compares the pool pointers reached through
the two refund routes. A mismatch returns the refusal without entering
the decode scope. On a match Lean recovers all seven closure fields
and the 40 bytes copied from the limits. The
[return proof](tools/FastpqDeployResult.lean) starts when the nested
call returns normally. The
[LLVM excerpt](tools/FastpqDeployResult.ll) includes the caller, the
callee declaration, layout, range metadata and intrinsics. The projection
resolves constant pointer offsets, scalar loads, stores, copies and
lifetime changes. Lean checks all three branch traces, including the
six unwritten bytes in one scratch path. The proof assumes disjoint
storage and defined branch operands.

[DeployDecode](tools/FastpqDeployDecode.lean) joins the pool guard to the
[constructor](tools/FastpqDeployContext.lean), the
[nine scope blocks](tools/FastpqDeployScopeIR.lean) and their
[interpreter](tools/FastpqDeployScope.lean). The `starts` theorem
characterizes entry after a completed allocation attempt and a live depth
lookup. The two pool addresses must agree, the allocation must succeed
and the observer cell must be available for a mutable borrow. The
`summary` theorem reads the cached field, sequence and relative nesting
limits from offsets 232, 224 and 256 of the original verifier policy.
The cumulative counter walk follows this initial check.

[DeployLayers](tools/FastpqDeployLayers.lean) tracks the saved thread-local
node and depth through 67 blocks and 104 edges of the inlined closure.
Any path to block 355 or 360 restores both. A second panic during
cleanup can abort. [DeployRelease](tools/FastpqDeployRelease.lean)
gives the same reference-count operations on return and unwind for the
same atomic observations. An observer can keep the allocation alive.
`DeployDecode.rejectedBytes` traces the all-ones decoder error through
the scope and caller, preserving the six unspecified scratch bytes as
unspecified. An unwind publishes no result.

These proofs treat the closure's other branch choices as inputs. The
remaining work includes the artifact decision, parent-chain traversal,
valid memory and thread-local addresses, actual atomic observations,
Rust variant layout, lowering through ThinLTO and the final linked code.

**Durable proof recovery.** The deploy build in Appendix C.9 uses the ordinary verifier for execution
effects. [DeployRecover](tools/FastpqDeployRecover.lean) follows the
inlined call from `Producer::advance_job`. [DeployPrepare](tools/FastpqDeployPrepare.lean)
selects the entry at the job cursor in either source layout and reconstructs
the 784-byte prepared object. [DeployDemand](tools/FastpqDeployDemand.lean)
checks when the two allocation estimates lead to a reservation request.
Overflow stops before the call. Materialization can consume credit, so
the object holds the reservation returned by that operation.

[DeployGate](tools/FastpqDeployGate.lean) follows the predecessors of the
472-byte success copy over all 104 edges. [DeployOperand](tools/FastpqDeployOperand.lean)
recovers the decoded fields and the child call's inputs.
[DeployEquality](tools/FastpqDeployEquality.lean) compares the active
source fields, including lane identity and incarnation on routed entries.
[DeployPublic](tools/FastpqDeployPublic.lean) derives five public policy
limits. [DeployArtifact](tools/FastpqDeployArtifact.lean) gives the 36
branch and call conditions on the path to the copy. The digest comparison
uses all 32 bytes of the recomputed digest.

[DeployDelivery](tools/FastpqDeployDelivery.lean) joins the return routes
to the caller. [DeployBinding](tools/FastpqDeployBinding.lean) tracks the
same selected entry through the worker and the child's 152 public input
bytes. [DeployDurable](tools/FastpqDeployDurable.lean) combines the slot
writes and thread-local changes on one path. For a normal return,
`exactStore` characterizes the cursor store in terms of caller readiness,
a returned verifier call, the 36 conditions and the length comparison.
With a valid cursor and memory views, `cursorIff` gives the exact test
for advancing one entry. The `advanced` theorem recovers the selected
entry, reservation, digest and result. The `funded` theorem links that
entry to the original allocation request. A later timeout can follow
a successful store.

[DeployAttempt](tools/FastpqDeployAttempt.lean) selects the first active
attempt for the underlying pool, falling back to the budget's default
route. [DeployLimit](tools/FastpqDeployLimit.lean) follows the read guard.
[DeployReserve](tools/FastpqDeployReserve.lean) and
[DeployRequest](tools/FastpqDeployRequest.lean) distinguish prepaid grants,
successful exchanges, shortfalls, incomplete retries and abnormal exits.
[DeployBalance](tools/FastpqDeployBalance.lean) relates the winning exchange
to the prior accounting state. A fully prepaid grant needs no exchange.

[DeployMaterial](tools/FastpqDeployMaterial.lean) derives the child
reservation and the public fields. [DeployCredit](tools/FastpqDeployCredit.lean)
ties those calls to the selected entry. On successful preparation, the
reservation still has its original owner and exactly the verification
estimate. [DeploySettlement](tools/FastpqDeploySettlement.lean) follows
the two words into the worker under byte and word coherence.
[DeploySplit](tools/FastpqDeploySplit.lean) and
[DeployRefund](tools/FastpqDeployRefund.lean) account for later charges
and the destination of each completed refund.

[DeployView](tools/FastpqDeployView.lean) checks the child's independent
comparison. [DeploySelection](tools/FastpqDeploySelection.lean) maps
the native layout to the six public fields of a charged payment.
[DeployChecked](tools/FastpqDeployChecked.lean) proves equality of the
inner and outer digest bytes and gives a necessary and sufficient test
for the decoded public inputs to represent that payment. The test reads
the witness roots and four source fields. It leaves the identity of the
durable job and the signed transaction to be proved.

[DeployOrdered](tools/FastpqDeployOrdered.lean) follows the block's
two-pass transaction writer and the transfer scratch path. It proves
the count, wire budget, agreement of the two writers and exact recovery
of the ordered bodies from their hash input. The commitment includes
the signatures. The call key hashes the tagged payload instead.
[DeployOccurrence](tools/FastpqDeployOccurrence.lean) obtains the
Network slot from admission and recovers the signed transfer at
`entryIndex`, even when earlier calls have no quantity effects.
Its local result takes the seal digest as an input.

[DeploySealed.joined](tools/FastpqDeploySealed.lean) derives that digest
from the producer and connects it to the decoded artifact. The proof
uses the archive's full list of leaves, the resident fields of that
vector and the recovery cursor. It does not require prior agreement on
the transaction hash or the six decoded public fields.

* [DeploySink](tools/FastpqDeploySink.lean) checks Norito's comparison
  writer, including error priority. [DeployFrame](tools/FastpqDeployFrame.lean)
  and [DeployCompared](tools/FastpqDeployCompared.lean) follow the optional
  suffix comparison, the full frame and the compact transaction vector.
* [DeployProposal](tools/FastpqDeployProposal.lean) follows validation,
  preparation, retries and stale reads. A live registry allocation and
  the chain identify the encoding profile. A skipped offer retains the
  old cache. An offered job that never runs clears it.
* [DeploySealIR](tools/FastpqDeploySealIR.lean) and
  [DeployAssignment](tools/FastpqDeployAssignment.lean) follow the saved
  pointer, chain and hash through the arm64 LLVM layouts. The setter
  reads three words of StateBlock and writes the presence tag at 55205
  and the 32-byte digest at 55206.
* [DeployInventory](tools/FastpqDeployInventory.lean) gives each nonempty
  journal row its dense index. [DeployResident](tools/FastpqDeployResident.lean)
  derives the leaf address for both owner layouts. Given the resident
  vector and matching cursor, only the two witness roots remain to check
  for equality of all 152 public bytes.
* [DeployOutcome](tools/FastpqDeployOutcome.lean) characterizes successful
  assignment and inventory construction. When the general serializer
  succeeds, changing the schedule preserves the resulting leaf list.

[DeployArchivePayment.joined](tools/FastpqDeployArchivePayment.lean)
specializes this result to a recovered nonempty source. It takes the
published file bytes and the decoded statement index as inputs. It derives
the selected leaf and cursor, the original signed entry, the matching tape
payload and the public input criterion for the admitted transfer.

* [ArchiveWire](tools/FastpqDeployArchiveWire.lean) recovers six compact
  fields and each original member range. [ArchiveRecord](tools/FastpqDeployArchiveRecord.lean)
  requires a unique D7 write and recomputes the inventory and statement
  root. The empty branch does not consult the tape file.
* [ArchiveRead](tools/FastpqDeployArchiveRead.lean) connects those checks
  to the canonical frame and bare tape bodies. [ArchiveJournal](tools/FastpqDeployArchiveJournal.lean)
  connects the selected tape to normalization and the expected inputs.
  Repeated lookup keys must agree on the payload for the reconstructed store.
* [ArchiveFinish](tools/FastpqDeployArchiveFinish.lean) proves the order
  of reverse completion and preservation of the supplied charge labels.
  [ArchiveMemory](tools/FastpqDeployArchiveMemory.lean) covers initialized
  prefixes, capacity and 240-byte leaf placement.
* [CustodyNative](tools/FastpqDeployCustodyNative.lean) follows linked
  owner moves. [ArchiveMount](tools/FastpqDeployArchiveMount.lean)
  derives both addresses and reads the statement index at artifact byte 608.

[DeployTapePayment.joined](tools/FastpqDeployTapePayment.lean) starts
with the writer's retained rows. It derives the lookup consistency above
and connects the selected transfer to the effect loop and the allocation
quote. Statement 1 can select execution 5. The tape and leaf addresses
use 1, while the inventory address uses 5.

* [TapeWriter](tools/FastpqDeployTapeWriter.lean) reconstructs the
  iterator order and repeated-key lookup from the producer's rows. The
  bound on each mantissa gives equality of the typed tapes after decoding.
* [TapeBacking](tools/FastpqDeployTapeBacking.lean) and
  [TapeAllocate](tools/FastpqDeployTapeAllocate.lean) connect successful
  reservations, exact-capacity buffers and charge owners to the recovered
  record. [TapeHeap](tools/FastpqDeployTapeHeap.lean) gives the word and
  byte readers a common address space for the duration of one invocation.
* [TapeVerify](tools/FastpqDeployTapeVerify.lean) checks the complete
  post-manifest loop. [TapeSelection](tools/FastpqDeployTapeSelection.lean)
  identifies the vector and count used by [TapeMeter](tools/FastpqDeployTapeMeter.lean).
  The tree quote uses twice the effect count and caps the key count by
  both configured limits.
* [TapeConcrete](tools/FastpqDeployTapeConcrete.lean) expands the
  active fields of all four operation variants. It proves that the
  comparison succeeds on the expanded image and that each selected
  operation, the effect digest and the metered length agree with the
  original tape. [TapeAmounts](tools/FastpqDeployTapeAmounts.lean)
  derives the numeric bounds from the successful read.
* [TapeDigits](tools/FastpqDeployTapeDigits.lean) proves that the
  ordered 64-bit digits recover the original quantity and its canonical
  signed bytes. [TapeReader.joined](tools/FastpqDeployTapeReader.lean)
  replaces the typed quantity reader with loads of the sign, scale and
  digits. The following results combine these loads with the record.
* [TapeRetained](tools/FastpqDeployTapeRetained.lean) traces the original
  digit buffer through failed visits, retries and completion. Distinct
  refund routes can share a pool. An empty vector still owns its charge.
  [TapeFinalVisit](tools/FastpqDeployTapeFinalVisit.lean) splits the
  canonical compact quantity and derives the completed value and digits.
  [TapeDigitGrant](tools/FastpqDeployTapeDigitGrant.lean) covers admission,
  refusal and refund after a null allocation result.
* [TapeLifetimes](tools/FastpqDeployTapeLifetimes.lean) proves separation
  from an interleaving of grants, moves, destruction and refunds. Freshness
  applies to currently occupied bytes. A freed address can be reused while
  the previous owner's refund is pending.
* [TapeCombined.joined](tools/FastpqDeployTapeCombined.lean) derives the
  common snapshot from the reachable heap and retained owners. The
  comparison, journal, meter and selected amounts read that image.
  [TapeLedger](tools/FastpqDeployTapeLedger.lean) recovers the custody
  pointer and bounds all five charge positions in each selected row.
  The archive's `tape/one/LedgerFacts.lean` connects the completed decoder
  to the linked pool check and drop branches given the observed cell.
* [TapeWindow](tools/FastpqDeployTapeWindow.lean) locates the selected
  tape in the original framed file. [TapeWalk](tools/FastpqDeployTapeWalk.lean)
  selects the compact field at each effect and quantity index.
  [TapeInputs](tools/FastpqDeployTapeInputs.lean) uses the same bytes on
  retries. [TapeResolve](tools/FastpqDeployTapeResolve.lean) proves that
  each active address identifies a unique slot in the retained buffers.
  With successful visits, its lookup reconstructs the value and lease.
* [TapeIdentity](tools/FastpqDeployTapeIdentity.lean) obtains the tape
  and context addresses, lengths and marked digests from the file.
  [TapeTraversal](tools/FastpqDeployTapeTraversal.lean) stops at the
  first callback error. [TapeCompletion](tools/FastpqDeployTapeCompletion.lean)
  proves that an ordered pass reaches its row count exactly when all
  active quantities decode. [TapePending](tools/FastpqDeployTapePending.lean)
  proves the corresponding criterion for moving both reserved buffers
  out of a fresh prepared destination. A second move fails.
* [TapeSpans](tools/FastpqDeployTapeSpans.lean) proves that compact
  sequence framing locates every original row, including all five
  quantity fields. [TapeWork](tools/FastpqDeployTapeWork.lean) derives
  the charge before the first element callback. For `n` rows with
  `B` bytes of encoded bodies, each distinct active owner pays `n`
  elements and `n + 16*n + 512*n + B` bytes. A refusal keeps previous
  debits. The 1,168-byte custody stride belongs to physical storage.
* [TapePrepared](tools/FastpqDeployTapePrepared.lean) derives the
  fresh-pass criterion from the original file, the quantity visits
  and budget snapshots at each vector. [TapeDrain](tools/FastpqDeployTapeDrain.lean)
  relates that result to preflight, taking the pending owners from
  the back and reversing the completed vector. [TapeLimits](tools/FastpqDeployTapeLimits.lean)
  derives the row cap and all size bounds for a verified archive. The snapshots exclude
  competing writes. The model takes physical grants, intervening
  callback effects and the retained heap history as inputs.
* [TapeIdentityWords](tools/FastpqDeployTapeIdentityWords.lean)
  relates each of the two four-word comparisons to all 32 digest bytes.
  [TapeFrame](tools/FastpqDeployTapeFrame.lean) connects the four
  segments of the 232-byte descriptor to the mounted tape, preserving
  inactive bytes as holes. The archive's `tape/one/linked/admit`
  directory contains the optimized MIR and linked instruction
  projections, their generators, and `DeployCompletePayment.prepared`.
  Both projections use the same Rust source pin. The MIR was emitted
  independently of the linked binary. Their agreement on these
  operations leaves compilation, loading, callback behavior and the
  remaining runtime to verify.
* [LedgerArchive](tools/FastpqDeployLedgerArchive.lean) obtains the
  opening state at the writer's binary search index. Two rows can
  carry identical tape bytes and different state. [SignedRow](tools/FastpqDeploySignedRow.lean)
  locates the original effect, proof frame and returned root by the
  admitted ordinal. [PlanKeys](tools/FastpqDeployPlanKeys.lean) derives
  both scope bounds from unsigned 64-bit routing fields and proves that
  receiver admission preserves the routing state.
* [AccountRows](tools/FastpqDeployAccountRows.lean) reads existence,
  primary alias and UAID from one account row. A new recipient starts
  with neither field. The reverse alias index survives admission.
  [AliasStore](tools/FastpqDeployAliasStore.lean) checks the complete
  SNS key and record identity for each required read.
  [AliasScan](tools/FastpqDeployAliasScan.lean) proves the two-slot
  scan equivalent to the ISI list computation, including late errors.
  [AliasRoute](tools/FastpqDeployAliasRoute.lean) identifies the branches
  that consult the directory. [LedgerRouting](tools/FastpqDeployLedgerRouting.lean)
  connects those reads to the debit before and after admission and to
  the resolved credit.
* [ReadProgram](tools/FastpqDeployReadProgram.lean) and
  [DirectoryRead](tools/FastpqDeployDirectoryRead.lean) derive the
  sequence of decoder calls from the lookup. A missing account key
  issues no call. [TransferReads](tools/FastpqDeployTransferReads.lean)
  proves both reuse rules for an ambient user transfer. A global key
  or absent hint permits reuse at the first check. If admission creates
  no account, the second hint still runs and the cached debit key
  matches the ledger result. After creation the handler resolves it again.
* [DecodeCause](tools/FastpqDeployDecodeCause.lean) classifies scoped
  errors, archive and allocator refusals and unavailable key parsers.
  [ReadAttempt](tools/FastpqDeployReadAttempt.lean) follows the actual
  record returned by each callback. It identifies the first deferred
  call even when an earlier reply differs from the snapshot. Relating
  the call to a position in the snapshot requires the completed prefix
  to agree. [AttemptOwner](tools/FastpqDeployAttemptOwner.lean) proves
  that a disposable transaction keeps the first refusal, exports its
  owner at most once and remains ineligible for publication. The model
  takes the ordered store, hashes, name codec, decoder observations,
  owner handles and intervening work as inputs. The archive's ledger
  replay checks these modules, the two bounds and their dependencies.
* [LedgerExecution](tools/FastpqDeployLedgerExecution.lean) evaluates
  the signed instruction and the captured tape separately. It derives
  their agreement on the routed keys and all five quantities from a
  successful replay and admission. [LedgerWitness](tools/FastpqDeployLedgerWitness.lean)
  uses the same opening state for authorization and the registered
  handler. The result covers both paths of every satisfying AIR witness
  to the admitted statement. The capture API inputs and the opening
  state still come from the caller. A permission root omits account
  membership and cannot supply those inputs.
  The whitepaper archive's `tape/one/linked/admit/ledger` directory
  joins these results to `DeployCompletePayment.registered` and proves
  the two `RegisteredBounds` reductions using the loaded AIR. The
  reductions bound joint success with a missing correspondence. They do
  not bound a probability conditioned on successful recovery.
* [TapeBatch](tools/FastpqDeployTapeBatch.lean) pairs each effect with its
  custody row. [TapeDeposit](tools/FastpqDeployTapeDeposit.lean) installs
  those charges in the mounted image. [TapePools](tools/FastpqDeployTapePools.lean)
  constructs the pool checks from the owner words at those addresses.
  In the archive, `tape/one/linked/FullPayment.lean` joins the row proofs
  to the signed payment. The effect buffer, custody buffer, quantity
  charges and materialization reservation share the recovered source's
  allocation pool. Their refund routes can differ.
* [TapeLeaf.identifies](tools/FastpqDeployTapeLeaf.lean) compares the
  decoded source to any leaf of the same verified archive. Their 13
  fields agree exactly when the statement indexes agree. For the
  matched payment, the entry index at offset 612 selects the signed
  bytes in the ordered block and the count at 616 gives the length of
  the paired rows. Unused route bytes and struct padding are excluded.
* [TapeSlide](tools/FastpqDeployTapeSlide.lean) proves that a page-aligned
  slide preserves the serializer method address when the table is
  mapped and the loader rebases its method word exactly once. The
  archived extraction checks the nine instruction pairs and the
  seven selected words in the pinned Mach-O rebase stream.
* [TapeRebase](tools/FastpqDeployTapeRebase.lean) decodes the pointer
  instructions and ULEB operands in both segment bodies.
  [TapeFixups](tools/FastpqDeployTapeFixups.lean) proves that each
  block writes only inside its cursor interval. In the archived
  `StreamFacts.lean`, `DeployTapeRebase.Linked.installed` derives the
  seven method addresses from the extracted bytecode and tables.
  The kernel checks 555 block displacements and every join between
  blocks. The image layout and the loader's actual writes are separate
  obligations.

The proofs take the original journal, file continuity, certified lane
projection, allocation and ownership history, and callback behavior as
inputs. The joined result characterizes agreement with the submitted
source. The linked moves cover successful pushes
into reserved buffers. Deriving the control flow, ownership history and
snapshot stability from the running node remains open. See `checks/credit/ordered/seal/custody/tape/`
in the whitepaper archive for the linked ranges and replay.

[DeployNativePrepare](tools/FastpqDeployNativePrepare.lean) follows the
standalone archive adapter under an in-range branch relocation.
The pinned Mach-O inlines that adjustment in Core unit 62 and calls the
archive directly. The archive's `LinkedArchive.selection` checks that route.
[DeployNativeCursor](tools/FastpqDeployNativeCursor.lean) derives the
length comparison and cursor store in Core unit 46.
[DeployNativeCredit](tools/FastpqDeployNativeCredit.lean) decodes the
reservation transfer in unit 62 and joins it to that store.
[DeployLinked](tools/FastpqDeployLinked.lean) resolves five direct calls
and two branch islands and recovers both object traces from the linked
words. The proofs require valid register and memory views across gaps,
the stated call contracts and the projected normal path. General compiler
correctness, loading, dynamic binding and the remaining runtime steps
are open. See `checks/credit/ordered/` in the whitepaper source archive
for the image digest, Rust and Lean replays, and the link checks.

The LLVM results start at the projected instructions. The installed
engine, live memory views, call outcomes and publication events remain
inputs. Authenticating the selected source and checking the child proof
require their own correspondence results. The recovered digest bytes
alone do not establish either property.

From the repository root, replay the projection with the pinned Lean
toolchain. To check the original archive instead, replace `--ir FILE`
with `--rlib FILE` and put LLVM 23 on the search path.

```sh
out=$(mktemp -d)
python3.12 -B scripts/formal/fastpq_deploy_result.py \
  --ir formal/lean/tools/FastpqDeployResult.ll --lean "$out/DeployProjection.lean"
python3.12 -B scripts/formal/fastpq_deploy_result.py --pool \
  --ir formal/lean/tools/FastpqDeployPool.ll --lean "$out/PoolProjection.lean"
(cd formal/lean && export LEAN_PATH="$out" &&
  lean --root=tools -o "$out/FastpqDeployResult.olean" tools/FastpqDeployResult.lean &&
  lean --root=tools -o "$out/FastpqDeployPool.olean" tools/FastpqDeployPool.lean &&
  lean --root="$out" -o "$out/DeployProjection.olean" "$out/DeployProjection.lean" &&
  lean --root="$out" -o "$out/PoolProjection.olean" "$out/PoolProjection.lean" &&
  leanchecker -v FastpqDeployResult DeployProjection &&
  leanchecker -v FastpqDeployPool PoolProjection)
```

Check the paired deploy libraries with LLVM 23.1.8. Set `deps` to
the pinned build's `target/deploy/deps` and `source` to its source tree.
The paired-library check covers FASTPQ and Norito. To include the Core
and Rayon compiler units, run `bash checks/scope/replay.sh controls` at
the root of the extracted whitepaper archive. It checks the saved
bitcode, generated Lean equalities and negative controls. For the complete
recovery check use `bash checks/durable/replay.sh` in the same archive.
Its `projections` mode re-extracts the operands without compiling Lean.

```sh
python3.12 -B scripts/formal/fastpq_deploy_scope.py --source-root "$source" \
  --fastpq "$deps/libfastpq_prover-138002cb6cbbd1fe.rlib" \
  --norito "$deps/libnorito-72944fe65e07e047.rlib"
(cd formal/lean && export LEAN_PATH="$out" &&
  for name in Context Release Layers ScopeIR Scope Decode Worker Policy \
      Registry Cold Cross Executor Handoff Wait Lock Publication LockPublication \
      Recover Prepare Demand Equality Public Gate Operand Artifact Delivery \
      Binding Durable Limit Reserve Request Attempt Split Material Refund Credit \
      Settlement View NativePrepare NativeCursor NativeCredit; do
    mod="FastpqDeploy$name"
    lean --root=tools -o "$out/$mod.olean" "tools/$mod.lean" &&
      leanchecker -v "$mod" || exit 1
  done)
```

[DispatchMemcmpLayout](tools/FastpqDispatchMemcmpLayout.lean) checks
the development archive and the linked arm64 Core test separately.
The test's network, call and transaction fields begin at 9917, 9884
and 9950. Only these fields are shifted by eight in the projection.
[DispatchMemcmpBranches](tools/FastpqDispatchMemcmpBranches.lean) checks
14 calls and 18 branch islands, preserving the link register at each
island. [DispatchMemcmpStub](tools/FastpqDispatchMemcmpStub.lean)
follows both the first binding and a later use of the same pointer.
[DispatchMemcmpFrame](tools/FastpqDispatchMemcmpFrame.lean) proves
that the first call returns the same signed word, mismatch position
and return address as a bound call when the helper's 16 bytes of
stack space are separate from both operands and the mapped code.
Its `reused` theorem follows the next branch and stub through the
slot left by the first call. Any of the three sites can compare a
new pair of readable digests in that same memory.
[DispatchMemcmpImage](tools/FastpqDispatchMemcmpImage.lean) constructs
the caller, helpers, operands and selected platform code in one map.

[DispatchMemcmp](tools/FastpqDispatchMemcmp.lean) proves the return
word for every pair of bounded 32-byte operands. The first differing
unsigned bytes determine the signed result. An absent option requires
only its tag. For two present options the process check requires readable
operands, executable code and a readable literal, even on paths that
return early. It does not predict hardware fault order.
Run `python3.12 -B scripts/formal/fastpq_dispatch_memcmp.py --check`
for the retained image. Add `--live --llvm` on the matching macOS host
with `llvm-mc` on PATH to compare the loaded entry and exercise every
alignment pair modulo 16.

[DispatchLink](tools/FastpqDispatchLink.lean) relates the two arm64
branch decoders. [DispatchSites](tools/FastpqDispatchSites.lean)
collects the 83 direct calls in the joint proof, including 20
`memcpy` and three `memcmp` sites.
[DispatchImage.image](tools/FastpqDispatchImage.lean) gives the exact
conditions for installing these calls and both callback address pairs
in one text image. The placed instructions and targets must fit the
64-bit address space and meet the alignment and signed displacement
bounds. Calls sharing a word must agree on their target. No `BL` can
share a word with either `ADRP` or `ADD`. For fixed prior text and symbol
addresses the result is unique and preserves every other word.
The example places one `ADRP` and its `ADD` on opposite sides of a page
boundary. Symbol resolution, veneers, the original text and the loaded
node's executable mappings remain open.

The payment runner compares 148 windows containing 2,238 arm64 words
and 139 direct calls. The joint proof uses 98 windows and 1,265 words.
The two-hit corollary adds 15 windows, 163 words and nine direct calls.
It reuses the five-word conversion already counted in the joint proof.
The return checker verifies four relocations for diagnostic addresses
that the successful path leaves unread.

[DispatchWriterWords](tools/FastpqDispatchWriterWords.lean) adds 28
windows and 576 words. [DispatchAtomicWords](tools/FastpqDispatchAtomicWords.lean)
adds seven windows and 234 words from Rust's `Once` queue.
[DispatchPublishLink](tools/FastpqDispatchPublishLink.lean) proves the
direct branch placement criterion and checks a sample placement for
these 47 calls, five page pairs and two closure tables. The queue
invokes the callback at table offset 32.

The caller check covers 64 windows and 731 words, including 335 words
for origin selection and journal access and 115 for its predicates.
[DispatchGuardWords](tools/FastpqDispatchGuardWords.lean) records the
Core predicate windows. [DispatchProviderWords](tools/FastpqDispatchProviderWords.lean)
records 44 words from five option, vector and slice routines in three
dependency archives. [DispatchDigestWords](tools/FastpqDispatchDigestWords.lean)
adds 13 windows and 196 words for the three digest comparisons.
The unwind records include two indirect calls and four `PAGE21`/`PAGEOFF12`
relocations. The object replay uses test placements for unlinked symbols.
Run the retained checks from the repository root.

```sh
python3.12 -B scripts/formal/fastpq_dispatch_native.py --check
python3.12 -B scripts/formal/fastpq_dispatch_caller.py --check
python3.12 -B scripts/formal/fastpq_dispatch_provider.py --check
python3.12 -B scripts/formal/fastpq_dispatch_digest.py --check
python3.12 -B scripts/formal/fastpq_dispatch_memo.py --check
python3.12 -B scripts/formal/fastpq_dispatch_expect.py --check
python3.12 -B scripts/formal/fastpq_dispatch_writer.py --check
python3.12 -B scripts/formal/fastpq_dispatch_atomic.py --check
python3.12 -B scripts/formal/fastpq_dispatch_iterator.py --check
python3.12 -B scripts/formal/fastpq_dispatch_unwind.py --check
python3.12 -B -m pytest -q pytests/scripts/fastpq_dispatch_{native,caller,provider,digest,memo,expect,writer,atomic,iterator,unwind,sites}_test.py
```

For the original object records, export `FASTPQ_DISPATCH_RLIB` and
`FASTPQ_DISPATCH_ITERATOR_RLIB` as the absolute paths of the pinned arm64
`iroha_core` and `iroha_data_model` development archives, respectively.
The payment runner and tests use these variables. The iterator checker
requires both archives to match the Core calls to the data model symbols.
Set `FASTPQ_DISPATCH_PROVIDER_DEPS` to the build's dependency directory
containing the pinned `iroha_data_model`, `toml`, `num_bigint` and `k256`
archives. The `k256` archive supplies the atomic load routine.
The queue implementation comes from the arm64 macOS standard library.

```sh
export FASTPQ_DISPATCH_STDLIB="$(rustc +1.99.1 --print target-libdir)"
python3.12 -B scripts/formal/fastpq_dispatch_native.py --check --rlib "$FASTPQ_DISPATCH_RLIB"
python3.12 -B scripts/formal/fastpq_dispatch_caller.py --check --rlib "$FASTPQ_DISPATCH_RLIB"
python3.12 -B scripts/formal/fastpq_dispatch_provider.py --check --deps "$FASTPQ_DISPATCH_PROVIDER_DEPS"
python3.12 -B scripts/formal/fastpq_dispatch_digest.py --check \
  --rlib "$FASTPQ_DISPATCH_RLIB" --deps "$FASTPQ_DISPATCH_PROVIDER_DEPS"
python3.12 -B scripts/formal/fastpq_dispatch_memo.py --check \
  --rlib "$FASTPQ_DISPATCH_RLIB" --deps "$FASTPQ_DISPATCH_PROVIDER_DEPS"
python3.12 -B scripts/formal/fastpq_dispatch_expect.py --check \
  --rlib "$FASTPQ_DISPATCH_RLIB" --deps "$FASTPQ_DISPATCH_PROVIDER_DEPS"
python3.12 -B scripts/formal/fastpq_dispatch_writer.py --check --deps "$FASTPQ_DISPATCH_PROVIDER_DEPS"
python3.12 -B scripts/formal/fastpq_dispatch_atomic.py --check --stdlib "$FASTPQ_DISPATCH_STDLIB"
python3.12 -B scripts/formal/fastpq_dispatch_unwind.py --check --rlib "$FASTPQ_DISPATCH_RLIB"
python3.12 -B scripts/formal/fastpq_dispatch_iterator.py --check \
  --rlib "$FASTPQ_DISPATCH_ITERATOR_RLIB" --core-rlib "$FASTPQ_DISPATCH_RLIB"
bash scripts/formal/fastpq_dispatch_identity.sh
```

The last command checks five direct library digests before compiling
[the Rust tests](tools/FastpqDispatchIdentityTests.rs). It needs the full
dependency directory from the pinned build and Rust 1.99.1. The 12 tests
decode the 607-byte transfer, check the signature on both candidate
messages and run concurrent identity reads. For each of the three
option types, they check the payload offset, both absence cases and
one mismatch at each byte position. The tests use a borrow of a live
payload. The tag reads are checked against the object code in Lean.
With Norito's encoding budget set to zero, the tests distinguish a
prepared value from an installed one and check that a failed lookup
leaves the cell retryable. They race installers against direct readers,
check that changing the authority invalidates the identity and confirm
that even a populated cache cannot supply the signature message.

[PlanPayment.principal](tools/FastpqPlanPayment.lean) derives those
replay and lookup facts for a successfully materialized transfer. The
producer decodes the signed fields, runs the registered transfer in the
initial world and uses the resulting scopes and balances.
[FundedStatement](tools/FastpqFundedStatement.lean) constructs the two
paths and four leaf commitments. [FundedOrder](tools/FastpqFundedOrder.lean)
shows that reordering or repeating input keys leaves the sorted allocation
unchanged. [FundedIntervals](tools/FastpqFundedIntervals.lean) proves the
first-free rule across wraparound. [FundedUnits](tools/FastpqFundedUnits.lean)
checks the common scale and [FundedLeaf](tools/FastpqFundedLeaf.lean)
constructs the 141-byte quantity frame. The proof requires successful
charged selection and 64-bit data space identifiers. With a checked
iterator file, `PlanPayment.submitted` also connects this result to the
placed calls under the slot and import conditions above. The standalone producer accepts
a census of the incarnation, remaining keys and scale.

The [tape producer](../fastpq_ark/PlanBounds.lean) derives that census
from chronological typed effects. [FundedTape](tools/FastpqFundedTape.lean)
constructs balance, supply and lifecycle ports. [ScaleAssets](tools/FastpqScaleAssets.lean)
checks the two-cursor compaction and binary search for the maximum scale
of each definition and incarnation. [FundedDecimal](tools/FastpqFundedDecimal.lean)
connects the five digit conversions to scalar normalization, with separate
limbs for retirement. [FundedBinding](tools/FastpqFundedBinding.lean)
checks canonical quantities and nonempty marked incarnations.
[FundedTrace](tools/FastpqFundedTrace.lean) proves conservation and
sequential execution from the first observed values, including a
self-transfer. Retirement excludes later use of the same asset and
leaves every observed balance for it at zero.

[FundedOrigin](tools/FastpqFundedOrigin.lean) checks each ordinal,
authority, purpose, normalized entry and both transfer endpoints against
the request’s records. [FundedAuthority](tools/FastpqFundedAuthority.lean)
derives the authority digest from the signed account, including the domain
and eight-byte length. The selected transfer must agree with the signed
plan on both routed keys and all five quantities. The tape theorem covers
successful preparation. Rust checks chronology by key index before path
assignment. The proof uses the final injective path map for those checks.
These results apply to successful runs. The order of the first failure
can differ between the two checks.

[EffectTape](tools/FastpqEffectTape.lean) characterizes the canonical
bare payload and nominal frame. [EffectContext](tools/FastpqEffectContext.lean)
decodes the source and routing fields. [EffectWire](tools/FastpqEffectWire.lean)
decodes transfer, mint, burn and retirement records. The numeric check
uses [EffectQuantity](tools/FastpqEffectQuantity.lean) to recover the signed
mantissa width, including a high zero byte when the sign bit needs it.
[EffectJournal](tools/FastpqEffectJournal.lean) proves the ordered fold,
ordinal and count checks and failure behavior for modeled frame writes.

[ArchiveJournal](tools/FastpqArchiveJournal.lean) replaces both the tape
encoder and the archive digest function. For every admitted leaf it reads
a canonical tape by entry hash, prepares the rows, compares the records
and recomputes the commitment. [ArchiveBinding](tools/FastpqArchiveBinding.lean)
proves that the selected segment contains exactly those bytes. This
equality follows from parsing the segment and uses no hash inversion.
[SignedAmount](tools/FastpqSignedAmount.lean) extracts the same amount
bytes from the signed payload and from the selected effect.
[UserPurpose](tools/FastpqUserPurpose.lean) constructs the six frames for
a direct user transfer with enforced debits and implicit receipt. Its
memo theorem assumes a valid slot. Rust identifier validity, allocator
behavior and synchronization remain separate obligations.

[TransitionMaterial](tools/FastpqTransitionMaterial.lean) separates the
source constructor from the borrowed verifier. The constructor takes
the data space, slot, permission root and transaction set hash from the
source leaf. [TransitionRows](tools/FastpqTransitionRows.lean) orders
the two legs of every effect by key, operation rank, ordinal and leg.
[TransitionWire](tools/FastpqTransitionWire.lean) hashes a nominal vector
frame. [TransitionStatement](tools/FastpqTransitionStatement.lean)
embeds the bare sequence in a different frame. The verifier also needs
independent public inputs and both expected digests. The equivalence
in `expectations` holds for every successful modeled construction.

[TransitionTree](tools/FastpqTransitionTree.lean) seeds each touched
path from its earliest value. [TransitionSerial](tools/FastpqTransitionSerial.lean)
proves that every executed prefix has the corresponding root and that
both writes in each pair have valid sibling paths. This includes repeated
paths. [TransitionReceipt](tools/FastpqTransitionReceipt.lean) installs the
derived comparison fields while keeping the submission unchanged. Its
`exact_segment` theorem identifies the entire submitted payload and
intermediate root list by byte equality. The `updates` theorem recovers
the two public updates at their sorted positions and the adjacent roots
at the authenticated ordinal.

[CaptureLedger](tools/FastpqCaptureLedger.lean) reads the old quantity
from the modeled Core state at each mutation. An absent balance reads as
zero but remains distinguishable from a stored zero.
[WritePermits](tools/FastpqWritePermits.lean) requires one acknowledged
write per planned row, in order. [RemovalOrder](tools/FastpqRemovalOrder.lean)
checks when Core may update supply before removing the balance and proves
that both orders give the same state.

[PermitMir](tools/FastpqPermitMir.lean) executes the 38 blocks of
`consume_matching`, `applied`, `drop` and `finish`. [PermitKey](tools/FastpqPermitKey.lean)
executes another 20 blocks for the three key predicates. The retirement
predicate requires both a matching definition and a present, matching
incarnation. [PermitQuantity](tools/FastpqPermitQuantity.lean) compares
the sign, magnitude words and scale of canonical quantities, including
short magnitudes stored on the heap. [PermitDomain](tools/FastpqPermitDomain.lean)
derives the 511-bit magnitude bound and exact numeric round trip for every
planned and observed quantity from the typed tape of a successful capture.

[PermitRows](tools/FastpqPermitRows.lean) reads the initialized prefix of
the inline array or charged heap buffer. The arm64 row uses 168 bytes.
An index and lifecycle use another 8 and 48 bytes per port.
[PermitRowsGrant](tools/FastpqPermitRowsGrant.lean) accounts for these
layouts, nested clone bytes and 24 bytes per reserved charge. It proves
credit conservation for every prefix of the construction, including
interrupted plans. It takes allocator responses and clone sizes as inputs.

[PermitNativeLink](tools/FastpqPermitNativeLink.lean) relocates the
acknowledgement, drop glue and destructor from two Core test objects.
[PermitNative](tools/FastpqPermitNative.lean) executes the linked arm64
words on a stack and two exclusively borrowed cursor fields.
[PermitNativeLoad](tools/FastpqPermitNativeLoad.lean) fetches them from
the mapped text segment after any sequence of permitted stores.
[PermitExecution](tools/FastpqPermitExecution.lean) runs the MIR checks
and dispatches a successful borrow to that native acknowledgement or
drop path. [PermitBatch](tools/FastpqPermitBatch.lean) relates every
attempt sequence and funding result to the cursor, completion decision
and refunds. [CapturePermit](tools/FastpqCapturePermit.lean) derives
the row layout bound from the journal count. The proof assumes valid
borrows, typed field access, returning predicate and plan destructors
and the calling layout. The count bound excludes increment overflow.

Run `python3 -B scripts/formal/fastpq_permit_mir.py --check` and
`python3 -B scripts/formal/fastpq_permit_native.py --check` for the
retained comparisons. Use `--mir FILE` on the former to check compiler
output from the component build. Use `--target-dir DIR` on the latter to
compare the original incremental object files and full Core executable.
The payment runner accepts these paths as `FASTPQ_PERMIT_MIR` and
`FASTPQ_PERMIT_TARGET`. Use absolute paths. The native gate checks the
specific retained build, including its hashes and symbols. General rustc
lowering, production code generation and OS loading remain open.

[WriteOrder](tools/FastpqWriteOrder.lean) proves that sorting by key and
original index preserves each key’s history, including the two-row case.
[WriteProjection](tools/FastpqWriteProjection.lean) proves that the
pre-state and post-state scans accept exactly when the writes to each
touched key form a chain from its initial quantity to its final quantity.
[CaptureEffects](tools/FastpqCaptureEffects.lean) recovers both logical
legs even when a self-transfer uses a single physical write.
[CaptureGroup](tools/FastpqCaptureGroup.lean) carries the incarnation
checks through each batch. Retirement ends that incarnation and leaves
no balance record for the definition.

[CaptureScope](tools/FastpqCaptureScope.lean) separates mandatory journal
publication from optional tape insertion. A successful capture requires
both. [CaptureStamp](tools/FastpqCaptureStamp.lean) numbers effects from
the length of the committed prefix and records the batch’s authority
digest and purpose. [CaptureBatch](tools/FastpqCaptureBatch.lean) joins
the journal and tape updates to the acknowledged writes.
[CaptureArchive](tools/FastpqCaptureArchive.lean) follows the first
matching entry hash in the snapshot list and locates each selected tape
effect in a committed batch. [CaptureTrace](tools/FastpqCaptureTrace.lean)
derives the first values from the initial Core state and proves that
replay reaches the final quantities and roots of the touched paths.
This requires successful modeled batches, a valid tape, an injective
key ranking and reverse indexes that detect every remaining balance.
[CaptureProducer](tools/FastpqCaptureProducer.lean) constructs these
inputs from the original inventory and callback requests. It groups
keys by a lossless encoding, tracks newly touched holdings and reads
presence even for balances of zero. The inventory must cover every
opening balance. Its enumeration can include missing or duplicate keys.

[TransitionLimits](tools/FastpqTransitionLimits.lean) checks typed field
and nominal frame lengths separately. [ExactWriter](tools/FastpqExactWriter.lean)
proves that a partial write cannot yield a completed digest.
[TransitionCapacity](tools/FastpqTransitionCapacity.lean) counts the occupied
prefixes over 33 levels, the siblings and the internal hashes. The exact
update count fits the constructor's five derived ceilings. For a larger
configured limit, the largest product must fit in a 64-bit word.
[TransitionStorage](tools/FastpqTransitionStorage.lean) tracks both
reserved buffers and the three byte owners per row through moves, partial
construction, cleanup and refunds.
[CaptureRuntime](tools/FastpqCaptureRuntime.lean) follows each nested
frame from its measured length to the emitted bytes. On refusal it
locates the first failing field and proves cleanup order and credit
recovery for any position of the closing swap. Codec and allocator
responses are inputs. The outer row buffer is outside this result.
[TransitionRefund](tools/FastpqTransitionRefund.lean) follows those refunds
after the attempt stops spending. A refund racing the closing swap either
increases the retained balance before the swap or goes directly to the
pool. Both orders leave the same amount due. The proof covers every
ordering of valid charge drops and every position of the closing swap,
including cleanup after failed construction. The invariant tracks the total
bytes due, assuming valid ownership of each charge.
[TransitionAcquire](tools/FastpqTransitionAcquire.lean) separates the retained
credits from the amount requested from the pool. It characterizes successful
reservations and capacity refusals after any finite sequence of failed
compare-and-exchange operations, including spurious failures. Rust reserves
the shortfall before it debits the retained credits. The `between` theorem
shows that refunding older charges between those operations leaves the
same account state as refunding them just after the debit.
At every cut in the row drain, `custody` pairs the released vectors and
refunded charges by pool, slot, byte count and alignment. The subsequent
atomic steps use byte counts. The remaining credit can fund later
allocations such as the position pairs. The `cleanup` and `failure` theorems
account for unused credit and other live owners through retirement, assuming
their drops and the closing swap occur. These proofs use Rust's atomic
contracts. They leave wake delivery, thread-local lookup and the
implementation of atomics open.

The sparse tree abstracts the native
level arrays and searches. The results assume the applicable resource
ceilings, incoming ownership and successful allocations where required.

[IteratorRetention](tools/FastpqIteratorRetention.lean) follows the mapped
65,536-byte iterator provider after fixup. Publication in either order,
the input overlay and every modeled iterator instruction preserve the
bytes and permissions, including the rebased pointers. This result uses
the two reserved slots and a caller that resumes through register updates.

[BundleProcessLoop](tools/FastpqBundleProcessLoop.lean) places the provider
and local storage outside the 826-page caller image. The input storage is
separate. [BundleWindows](tools/FastpqBundleWindows.lean) loads 138 instructions
in eight caller blocks from that image. [BundleTrace](tools/FastpqBundleTrace.lean)
uses the null descriptor to stop before borrowing the next frame. On a live
iteration [BundleHandoff](tools/FastpqBundleHandoff.lean) reconstructs the
ordinal, descriptor, slice address, length and allocation ceiling from two
register returns and a read of the current process. The byte copies in
[BundleLimits](tools/FastpqBundleLimits.lean) check source and destination
access for the relation and the nine limits on a normalized stack.

After a successful work update, [BundleRootBytes](tools/FastpqBundleRootBytes.lean)
identifies the row commitment with the 32 bytes starting at offset 41 of
that child's Norito frame. [BundleRootImage](tools/FastpqBundleRootImage.lean)
fetches the caller and getter from the same image. Starting with the typed
child result, [BundleRootCall](tools/FastpqBundleRootCall.lean) follows two
16-byte transfers to the argument of the external push stub.
[BundleRootStore](tools/FastpqBundleRootStore.lean) models a push within the
allocated capacity. It reads a 24-byte header, writes the element and
increments the length. [BundleRootVector](tools/FastpqBundleRootVector.lean)
proves that the initialized prefix contains the exact input commitments in
order for either binding order. The vector holds at most 128 commitments.

The proof constructs disjoint storage and uses the modeled allocator result,
the push contract, the successful batch continuation and the typed verifier
body. The iterator's local cursor and normalized caller positions still need
a common host frame. Run `FastpqBundleWindowTests.lean` and
`FastpqBundleRootTests.lean` with the payment imports. Setting
`FASTPQ_TEST_BUNDLE` to the retained Mach-O file adds a byte comparison
against that file.

[FundedRows](tools/FastpqFundedRows.lean) connects the two sorts in
`funded_preparation.rs`. The first assigns one index per distinct key.
After chronology the second uses operation rank, ordinal and leg to break
ties. Each stored index still reads the original key and its assigned
path. The proof works for any two key-sorted permutations of the rows.
It starts from the normalized keys and assumes that the key copies
succeed. The transfer replay compares the indices and physical positions
of both legs, including self-transfers where only the index is shared.

[FundedCharge](tools/FastpqFundedCharge.lean) follows the logical counter
through the predecessor, optional wrap and two neighbour lookups.
A failed limit check retains the increment. Overflow leaves the last
representable value in place. The `stopped` theorem identifies the exact
completed prefix and the request that failed. The `prepared` theorem
derives a successful sequence of individual charges for the table used
by the statement. The Rust probes also check the arena after refusal,
at each checked addition near the machine limit and after release.

[FundedRuntime](tools/FastpqFundedRuntime.lean) derives the path-space
and layout bounds from successful preparation. For at most 2³² distinct
keys the path loop needs at most four logical lookups per key. A lookup
may visit several AVL nodes. [FundedBatch](tools/FastpqFundedBatch.lean)
carries the root index, slot array, free list, path map and counter through
the entire sorted batch. Every successful reservation yields the same
map and charge. A work refusal retains the committed prefix and reports
the limit plus one. These statements concern the path loop, after
reservation and apart from the caller’s key copies and other buffers.

[FundedStorage](tools/FastpqFundedStorage.lean) proves that the reachable
nodes are exactly the live slots at each completed edit. The indexed
operations include successor replacement, height refresh, rotations,
both neighbour removals and slot reuse. [FundedBytes](tools/FastpqFundedBytes.lean)
realizes these edits as aligned writes within a supplied block and
recovers each initialized interval from its 25 field bytes. The observed
64-bit little-endian Rust layout has stride 32 and alignment 8. The
decoder ignores the seven padding bytes. Pointer provenance, physical
allocation and release, unwinding, the compiled sort and the machine
instructions for these reads and writes remain open.

The standalone payment runner builds the nine ledger tools with the
Iroha sources in the checkout or the supplied `FASTPQ_LEDGER_PROJECT`.
The [joint proof](../fastpq_ark/PlanBounds.lean) imports the same handler
into the soundness experiment. In `PlanBounds.captured` the handler and
the selected Core snapshot share the opening ledger.
[ExecutorEntry](tools/FastpqExecutorEntry.lean) computes the entrypoint
from the signed payload, installs the call hash and binds the signer
digest in the transcript. Preparation, settlement and admission fees
preserve this binding. The staged principal occurrence uses the selected
entry hash and transfer delta. [ExecutorMemo](tools/FastpqExecutorMemo.lean)
proves the same hash for every reachable cached value and successful
read or publication under the atomic `OnceLock` contract, including
competing preparations, refusal and clones. `captured_witness`
links the submitted AIR updates to that capture under successful
admission. `captured_event` preserves the adverse event for each oracle
table under the same input conditions.

Set `FASTPQ_FUNDED_FIXTURES` to the
directory containing `funded-input.txt`, `funded-rust.txt`,
`funded-tree-rust.txt`, `funded-slots-rust.txt`, `port-rust.txt`,
`ports.tsv`, `ports-normalized.tsv` and the
`tape-{core,decimal,retire}-{input,rows}.tsv`,
`journal-{core,decimal,retire}-{context,rows}.tsv` and
`transition-{core,decimal,retire}-{public,rows}.tsv` pairs.
The [journal comparison](../../scripts/formal/fastpq_journal_replay.py)
checks context, record and tape encodings, every intermediate hash and
the final source digest. It also compares the two direct transfer
authorization digests in the Core capture.
The [capture replay](tools/FastpqCaptureReplay.lean) checks the eight
Core writes and their key order, first as four separate plans and then
as one batch. Alice starts with 10, Bob has no record and supply is 10.
Both runs end with 11, 3 and 14 respectively. The replay also checks
refusal of missing, extra or unacknowledged writes and wrong quantities.
Using synthetic clean callback flags and usage counters, the four plans
also run through the snapshot producer. Its bare tape, framed tape and
journal commitment must match the Rust journal probe. Reusing the first
callback's empty journal view for the second operation must fail.
The [transition comparison](../../scripts/formal/fastpq_transition_replay.py)
uses the same inputs to check all 20 sorted rows, the three ordering
digests, 13 roots and three complete statement frames. The Rust probe
also checks the 32 siblings on each of the 20 update paths and refusal
order at allocation and byte limits.
The recursive and indexed runs each reproduce the tree after every
attempt. The slot replay compares the five fields and their initialized
bytes for every slot, including free slots. For a fresh comparison, set
`FASTPQ_PORT_DEPS` to a build directory containing one matching rlib
each for fastpq_prover, iroha_allocation, iroha_crypto, iroha_data_model
and iroha_model_base. The tape replay also needs a matching norito
library, `FASTPQ_TAPE_FRAME` (the original Core frame) and
`FASTPQ_TAPE_DIGEST` (the file containing its marked hash).
The four-operation fixture exercises preparation. The independent
single-transfer theorem requires a payload with one transfer instruction.

To replay the selector comparison offline, set `FASTPQ_ROUTED_ROWS` to
`routed-input.txt` alongside `routed-rust.txt`. The Rust probe uses the
production selectors with supplied state reads and admission outcomes.

To replay the captures, use the arm64 development libraries from the
reviewed build. Set `FASTPQ_ITERATOR_FIXTURES` to the directory of the
eight saved wire frames, or `FASTPQ_ITERATOR_NORITO` to the Norito rlib
to compile fresh ones with the payment runner.

```sh
python3.12 -B scripts/formal/fastpq_iterator_code.py --check "$FASTPQ_ITERATOR_AHO" "$FASTPQ_ITERATOR_BIGINT"
python3.12 -B scripts/formal/fastpq_iterator_exports.py --rlibs "$FASTPQ_ITERATOR_AHO" "$FASTPQ_ITERATOR_BIGINT"
python3.12 -B scripts/formal/fastpq_inline_span.py --compare
# With the payment runner's LEAN_PATH and compiled data model
python3.12 -B scripts/formal/fastpq_transaction_fields.py
python3.12 -B scripts/formal/fastpq_routed_authority.py --output /tmp/fastpq-routed
python3.12 -B scripts/formal/fastpq_funded_paths.py --output /tmp/fastpq-funded
python3.12 -B scripts/formal/fastpq_port_replay.py --deps "$FASTPQ_PORT_DEPS" --output /tmp/fastpq-ports
python3.12 -B scripts/formal/fastpq_tape_replay.py --deps "$FASTPQ_PORT_DEPS" \
  --frame "$FASTPQ_TAPE_FRAME" --digest "$FASTPQ_TAPE_DIGEST" --output /tmp/fastpq-tapes
python3.12 -B scripts/formal/fastpq_tape_replay.py --fixtures /tmp/fastpq-tapes
python3.12 -B scripts/formal/fastpq_signature_cursor.py --deps "$FASTPQ_REVEAL_DEPS"
python3.12 -B scripts/formal/fastpq_authority_replay.py --deps "$FASTPQ_REVEAL_DEPS"
python3.12 -B scripts/formal/fastpq_payment_budget.py --deps "$FASTPQ_REVEAL_DEPS" --output "$FASTPQ_PAYMENT_BUDGET"
python3.12 -B scripts/formal/fastpq_child_costs.py --deps "$FASTPQ_REVEAL_DEPS" --output "$FASTPQ_CHILD_COSTS"
python3.12 -B scripts/formal/fastpq_iterator_link.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"
python3.12 -B scripts/formal/fastpq_iterator_source.py --check
python3.12 -B scripts/formal/fastpq_ledger_replay.py --check
bash formal/fastpq_ark/check_payment.sh --standalone
```

[DecodedReturn](tools/FastpqDecodedReturn.lean) threads the report memory
through all seven calls and the physical observer. [SingleHeap](tools/FastpqSingleHeap.lean)
derives the three sets of permissions from one live allocation table.
The transcript borrows a counter permission. The decoded proof cannot
reuse a released allocation, the Arc or its nonempty payload.
[ReportObserver](tools/FastpqReportObserver.lean) proves the physical
observer overwrites an expired save slot. Only the live wrapper bytes
must survive the callback. [ObservedPayment](tools/FastpqObservedPayment.lean)
traces the same 72 work bytes into the event and the 112-byte caller result.
Dynamic registry and callback effects must stay within the modeled
regions and return normally.

[FastpqReportLink](tools/FastpqReportLink.lean) reconstructs the 90 words
of these two tuple helpers. It reads six raw relocation records, resolves
their external symbol and checks the destinations under any common slide.
Run `lake env lean tools/FastpqReportLink.lean` from this project.
Recheck the two compiled copies from the repository root with
`python3.12 -B scripts/formal/fastpq_inner_image.py "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"`.
Check the 202 instructions in the five work routines and the 185 words
in 19 cleanup bodies with
`python3.12 -B scripts/formal/fastpq_counter_image.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"`.

[NativeLoading](Fastpq/Security/NativeLoading.lean) checks all 15 imported
calls through their stubs, lazy pointer slots and symbol records. A page
slide must leave room for the retained sections. The dynamic resolver
supplies the bound addresses. To compare the capture with the Mach-O file
set `FASTPQ_TEST_BUNDLE` to its path and run
`python3.12 -B -m pytest -q pytests/scripts/fastpq_lazy_binding_test.py`.

[`Link.storage_iff`](Fastpq/Security/ExecutionPath.lean) adds the serial
storage check. [RuntimeScopes](Fastpq/Security/RuntimeScopes.lean) models
the eight cached layers, longer chains and shared counter identities.
[RuntimeVec](Fastpq/Security/RuntimeVec.lean) distinguishes the budget
debit from the minimum capacity of an empty vector. The allocator can
refuse a request. The theorem keeps that condition explicit.
[RuntimeSemantics](Fastpq/Security/RuntimeSemantics.lean) takes a finite
schedule on one shared counter. It assigns a single debit to each successful
positive exchange and records refusals at the deciding observation. It
accounts for pending retries separately. The [counter test](../../pytests/scripts/fastpq_counter_test.py)
compiles the original Rust function and checks arithmetic and contention.
[RuntimeHistory](Fastpq/Security/RuntimeHistory.lean) composes individual
atomic observations into multi-counter walks. In `crossed_refusals` two
workers exhaust different counters and both fail their second debit.
[RuntimeStorage](Fastpq/Security/RuntimeStorage.lean) tracks each initialized
field, the dropped prefix on failure and the backing allocation.
[NativeAdmission](Fastpq/Security/NativeAdmission.lean) lifts a field
visitor and allocator to the serial plan. Its decision theorem recovers
the loaded wrapper decision for the same decoded value, with sufficient
capacity and every visit complete.
[NestedRuntime](Fastpq/Security/NestedRuntime.lean) expands each round
into its groups, siblings and final consumption check. On failure it
identifies the first refusal, accounts for the retained charges and
tracks release of the typed backings owned by the parent. No terminal
vector is visited after a round fails.
[ChildStorage](Fastpq/Security/ChildStorage.lean) also follows the child's
temporary spans and initialized values. [RuntimeLayout](Fastpq/Security/RuntimeLayout.lean)
uses the measured 64-bit Rust layouts. For a preflighted proof every
request fits the layout guards. The row buffer requests 186,032 bytes.
All span and output requests together use at most 664,664 bytes,
including spare capacity. This is a cumulative sum over the plan.
It excludes allocator overhead and other verifier storage.
`NativePayment.allocation` shows that grants outside this range cannot
change serial success.

[`LedgerRows.correspondence`](Fastpq/Security/LedgerExecution.lean) takes
a satisfying witness for a prepared pair and an execution of that pair.
It identifies the four leaf values and the intermediate and endpoint
roots. [QuantityWords](Fastpq/Security/QuantityWords.lean) proves the
carry, borrow and comparison laws for normalized limbs.
[EffectExecution](Fastpq/Security/EffectExecution.lean) checks the
second read after the first write and proves per-asset conservation.

[`LedgerRows.all_runs`](Fastpq/Security/LedgerRows.lean) uses the exact
columns supplied by the witness. [TransferPolicy](Fastpq/Security/TransferPolicy.lean)
checks custody, ownership and direct and role grants. For any satisfiable
statement the owner and a distinct caller without a grant can have opposite
decisions. [SourceAdmission](Fastpq/Security/SourceAdmission.lean) checks
the finalized block fields, retained wire, ordered transcript inventory and
independent source leaf. Authentication and the earlier source binding are
inputs. [TransferAdmission](Fastpq/Security/TransferAdmission.lean) compares
a resolved request with the framed statement and derives an authorized pair
of updates for every satisfying witness passing that check. [Authorized](../fastpq_ark/Authorized.lean)
bounds the event that the check and the linked effect verifier both accept
but no such witness exists.

[SignedWire](Fastpq/Security/SignedWire.lean) reads the compact V1
signed envelope. Its success condition fixes the canonical bytes,
the original 64-byte signature, the payload slice and the 32-byte
Ed25519 key. [PayloadWire](Fastpq/Security/PayloadWire.lean) reads the
nine fields of an authority-paid transfer with a network, a positive
TTL and no attachments. [TransferWire](Fastpq/Security/TransferWire.lean)
checks the registered transfer instruction, its nested frame and CRC64,
the asset, scope and decimal. [FeeWire](Fastpq/Security/FeeWire.lean)
reads each signed fee limit and the optional gas cap.
`PayloadWire.unique` proves that the projection fixes every payload byte.
[Payment](Fastpq/Security/Payment.lean) installs these readers, the
typed writer, the frame length and the checked unsigned replay parser.
Only extension keys need the external NFC and canonical JSON services.
`Payment.independent` proves this independence for the text checks on
the two replay keys. The
[transfer fixture](../../fixtures/norito_rpc/iroha_compact_hash_vector.properties)
checks these fields, both marked hashes, the account commitment and
signature verification. It also checks refusal of an overlong length.
[TransactionAuth](Fastpq/Security/TransactionAuth.lean) checks the uncached
single-Ed25519 path for one ordinary external transfer paid by the authority.
It derives the message, controller commitment and external entry hash,
checks the network, time and replay policy, and binds the instruction to
the actor. [CapturedWire](Fastpq/Security/CapturedWire.lean) checks the
retained contents against the block, including private transcript fields.
The public seal is a root over the digests of consecutive ranges of 256 keys.
`CapturedWire.workers_exact` proves that workers return the serial seal.
[SourceManifest](Fastpq/Security/SourceManifest.lean) locates a dense leaf
in the sparse inventory. [CapturedArchive](Fastpq/Security/CapturedArchive.lean)
recovers its original tape after admission. [EffectFrame](Fastpq/Security/EffectFrame.lean)
proves that equality of the outer byte frames fixes the batch fields and
ordinal. [EffectSelection](Fastpq/Security/EffectSelection.lean) checks the
selected record and successive roots against the request.

[AuthenticatedExecution](Fastpq/Security/AuthenticatedExecution.lean)
joins these checks for the same witness. [Authenticated](../fastpq_ark/Authenticated.lean)
checks the signed payment and completed nested visits in both games.
`Payment.every_witness` joins the signature inputs and the archived
call hash to the same witness that passes ledger admission.
[ValidationFee](Fastpq/Security/ValidationFee.lean) evaluates ordinary
authority-paid fee admission against the supplied ledger and registry
reads. The 607-byte transfer costs 501 metered bytes for fee calculation
and occupies a 646-byte signed frame. The Rust oracle and Lean reader
check these counts separately. [FundedPayment](Fastpq/Security/FundedPayment.lean)
uses the block time for the retail deadline, keeping arrival time for
freshness. Its `every_witness` theorem requires the same source, captured
policy and signed fee limits. It stops at admission, before fee collection.
The tests in [FastpqValidationFeeTests](tools/FastpqValidationFeeTests.lean)
exercise the read outcomes, decimal limits, fixed rates and direct funding.
[PaymentOrigin](Fastpq/Security/PaymentOrigin.lean) specializes the
admission environment to the block time, genesis, account and replay
records. `committed_cut` distinguishes appending a block from replacing
the tip. `every_witness` requires the original signed bytes in the
block input projection and a unique signed entry hash. Run
`lake env lean tools/FastpqPaymentOriginTests.lean` to check those rules.
[BlockReader](Fastpq/Security/BlockReader.lean) derives that projection
from the authenticated block slots, compact payloads, owner addresses,
gate results and frozen routes. At network position `i`, the signed
ordinal counts ordinary transactions and reveals strictly before `i`.
Only these carriers consume signed heights. The inventory must begin
with the entire ordered network prefix and have distinct hashes, including
the trailing entries. `TransferBridge.reader_witness` joins the selected
transfer to the registered numeric instruction model. The authenticated
block observations, hash functions and state reads remain inputs.
Run `lake env lean tools/FastpqBlockReaderTests.lean` for the compact
reader, position and binding examples. From the repository root run
`python3.12 -B scripts/formal/fastpq_block_replay.py` to compare both
height arrays against the two extracted Rust functions on a 64-bit host.
This replay uses prepared inputs and ordered keys.
Run `python3.12 -B scripts/formal/fastpq_effect_frame_replay.py` to compare
the compiled outer frames with Lean. For the transaction hash input
comparisons, set `CARGO_TARGET_DIR` to a target with a debug Norito
library and run `python3.12 -B -m pytest -q pytests/scripts/fastpq_transaction_auth_test.py`.
The [payload replay](../../pytests/scripts/fastpq_payload_wire_test.py)
uses the compiled data model to verify signatures and compare six payments
with the Lean reader, including scoped balances and both fee kinds.

[HashWriter.streaming](tools/FastpqHashWriter.lean) proves that chunked
writes give the one-shot digest, including a final full block. The Rust
byte counter fits for inputs shorter than 2⁶⁴ bytes.
[BlakeCore.compress_eq](tools/FastpqBlakeCore.lean) relates the vector
and scalar BLAKE2b schedules.
[PaymentDigest.every_witness](tools/FastpqDigest.lean) specializes the
block reader to both marked 256-bit digests and the personalized 384-bit
account commitment. It recovers the key, signature call and entry hash
for the selected transfer. This separate proof keeps the Ed25519 decoder
and verifier as inputs. The exported bounds use the general hash interface.
The following test builds the three modules and checks both digests and
the account identifier against the Rust payments.

```sh
cargo build --locked --profile test -p iroha_data_model --lib
python3.12 -B -m pytest -q pytests/scripts/fastpq_payload_wire_test.py
```

[PaymentReturn.returned](tools/FastpqPaymentReturn.lean) characterizes
the caller's output with the six drops checked on the report memory.
`included` projects any successful result to the exported acceptance
event. Given admission and a satisfying witness for the same submission,
`every_witness` ties that result to the concrete hashes, transaction
position, transfer authority, balance writes and fee checks. Run the
specialization separately in the Lean project.

```sh
(
  set -eu
  build=$(mktemp -d)
  export LEAN_PATH="$build:$(lake env printenv LEAN_PATH)"
  for f in FastpqHashWriter FastpqBlakeCore FastpqDigest FastpqPrefixRelease FastpqPaymentReturn; do
    lean --root=tools -o "$build/$f.olean" "tools/$f.lean"
  done
  leanchecker FastpqPaymentReturn
)
```

[PaymentInput](tools/FastpqPaymentInput.lean) obtains the transaction
and transfer from the signed bytes. The admission gate installs the
BLAKE2b functions and [SignatureInput](tools/FastpqSignatureInput.lean)
for the strict key check, SHA-512 transcript and Ed25519 equation.
`PaymentInput.exact_gate` proves equivalence to the block checks on that
recovered evidence. [PaymentDecision](tools/FastpqPaymentDecision.lean)
requires a successful cleanup trace before the result is readable.
[CheckedPayment](../fastpq_ark/CheckedPayment.lean) composes the checks
and proves the two false-acceptance bounds. The ledger check remains
essential to the authorization conclusion.
[RetainedPayment](../fastpq_ark/RetainedPayment.lean) specializes that
result to one ownership table. [StrictFieldPoint](tools/FastpqStrictFieldPoint.lean)
connects the 64-bit five-limb arithmetic model to the strict key check
on the very same signed bytes. The proof starts at the transcribed
arithmetic equations. The Rust comparison checks the pinned Fiat
code and Iroha field operations on public fixtures.

From the repository root, run the standalone kernel checks, then
compare the two native images and the signed transaction paths.

```sh
bash formal/fastpq_ark/check_payment.sh --standalone
python3.12 -B scripts/formal/fastpq_decoded_image.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"
python3.12 -B scripts/formal/fastpq_decode_moves.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"
python3.12 -B scripts/formal/fastpq_observer_image.py --check "$FASTPQ_TEST_RLIB" "$FASTPQ_TEST_BUNDLE"
python3.12 -B -m pytest -q pytests/scripts/fastpq_{decoded_image,decode_moves,observer_image,signature_input,strict_field,opening_heap,export}_test.py
```

[FastpqTransferBridge](tools/FastpqTransferBridge.lean) reruns the registered
ordinary transfer model and checks the quantities in units of 10⁻²⁸.
It uses the submitted key at the non-genesis Initial executor, then
checks the current, hinted and final keys in the handler. The final
asset can differ from the first resolution when the scope was omitted.
It relates each witness to the principal debit and credit, including a
self-transfer. The full instruction accounts for burns separately.
`TransferBridge.policy_check` relates direct and role grants to the
registered source rule with the separate custody check.
`TransferBridge.admitted_witness` derives admission of the same witness
given custody clearance, 64-bit data space identifiers and matching
public context, identity and roots. The [authority replay](../../pytests/scripts/fastpq_authority_test.py)
compares the two extracted Rust predicates with Lean and an independent
decision table over typed fixtures.
`TransferBridge.authenticated_witness` also requires the block, signed
transaction and selected effect checks. It derives the resolved accounts,
quantity and preservation of any explicitly signed data space.
`TransferBridge.payment_witness` connects the concrete signed payment
to that same handler. Run the bridge in the complete Lean 4.30 workspace
with the ISI library.

```sh
cd formal/lean
lake build Iroha.Isi.Asset.NumericTransfer Fastpq.Security.ReturnedPayment
lake env lean tools/FastpqValidationFeeTests.lean
lake env lean tools/FastpqLoadedCalls.lean
lake env lean --root=tools -o .lake/build/lib/lean/FastpqTransferAuthority.olean tools/FastpqTransferAuthority.lean
lake env lean tools/FastpqTransferBridge.lean
```

[`VerifierTrace.Input`](Fastpq/Security/TraceData.lean) contains the
preflighted openings, digests including siblings, statement label and
worker schedule. The construction computes each initial composition value,
expands the compressed fibers, checks the roots and runs the degree scan.
[`TraceCalls.exact`](Fastpq/Security/TraceSchedules.lean) characterizes
all worker orders of the translated Merkle traversal. The proof recovers
a list of worker ordinals from each level's callbacks. [`VerifierTrace.logged`](Fastpq/Security/VerifierTrace.lean)
derives the receipt equations. The classical host admits only reads
already paid for in the shared table. In the quantum game each work label
identifies the submitted data and a copied log of the verifier's calls.
[`VerifierTrace.coverage`](Fastpq/Security/TraceAcceptance.lean) proves
that some schedule accepts exactly when the verifier without the log
comparison succeeds and the recorded callbacks constitute a valid
execution. [`VerifierTrace.cost`](Fastpq/Security/TraceAcceptance.lean)
gives the call limit even when digest values repeat.
[`VerifierTrace.initial_value`](Fastpq/Security/TraceAcceptance.lean)
identifies the first fold input with four 301-word dot products followed
by interpolation, the weighted quotient terms and the final mask addition.
The [composition check](../../scripts/formal/fastpq_composition_refinement.py)
compares these equations and the register order with the Rust query path.
The [composition replay](../../scripts/formal/fastpq_composition_replay.py)
compares the compiled Rust weight loop and all four limbs against Lean
and an independent Horner evaluation on five rows, including an accumulator
that wraps 149 times.

**Zero knowledge.** [`compiledSimulation`](Fastpq/Security/Privacy.lean)
gives equal event counts for the honest openings and a witness-free simulator
at fixed successful challenges. [`Retention.uniform`](Fastpq/Security/Retention.lean)
proves that disclosing the quotient pieces and the entire composition polynomial
leaves exactly one completion per compatible trace pad. The 78 high values
fix the quotient mask by interpolation. Subtracting the DEEP polynomial
then fixes the composition mask. [`Disclosure.independent`](Fastpq/Security/Disclosure.lean)
proves that the conditional trace-pad lists at any two batching scalars
are permutations. This permits guesses to depend on the scalar.

[`EntropyProgram.draw_eq`](Fastpq/Security/EntropyProgram.lean) flattens
the three Rust sampling loops into a single fallible word stream. It
proves the slice offsets, the five-attempt limit and the result of every
quartic constructor. Under uniform independent draws, [`EntropyProgram.joint`](Fastpq/Security/EntropySuffix.lean)
counts the masks and the next $n$ words at the actual cursor. Conditional
on success, the following words are fresh even when some coordinates
needed several trials. This conclusion requires no second random stream.

The [sampling replay](../../scripts/formal/fastpq_sampling_replay.py) uses
the locked `zeroize` dependency offline. It checks 25 individual word streams
and one complete draw with four rejected words before the first and last
coordinates of each array. [The Lean runner](tools/FastpqSamplingReplay.lean)
proves its tail-recursive fill agrees with `EntropyProgram.sample` on
every input. The replay compares the array lengths, every coordinate, the
number of calls and the two unread words.

[`ProverCoins.uniform`](Fastpq/Security/ProverCoins.lean) counts the raw
preimages of every mask triple in Rust order. Conditional on successful
sampling each has probability $p^{-573362}$. The exponent is
$301\cdot162+4(78+131072)$. [`MaskLawSchedule.counts`](Fastpq/Security/MaskLawSchedule.lean)
retains the ten public tapes and all six FRI coefficient lists.
[`MaskLawEndpoint`](Fastpq/Security/MaskLawEndpoint.lean) proves exact
equality for a common abort response and charges at most the sampling
failure probability for differing aborts.

For $m$ sequential adaptive requests with no intervening observer queries
during a reply, [`AdaptiveReplies.sequential`](Fastpq/Security/AdaptiveReplies.lean)
bounds the absolute difference in output probabilities by
$\min(1,m(272u+2tv+\epsilon_{\rm abort}))$. Here $k=p^4$, $L=2^{23}$,
$u,v\ge0$, $u^2\ge t/k$ and $v^2\ge(1+40L)/k$. The terms cover 136
programming batches, at most $t$ later reads and sampling failure.
Count each child and each retry as a request.

[`RawExecution`](Fastpq/Security/RawExecution.lean) evaluates the original
and replacement operations on a common sample space. A cut specifies how
the samples partition into histories and local coins, the gate action on
each sample and the measurement. The two descriptions at an internal cut
then give equal probabilities. [`RequestIteration`](Fastpq/Security/RequestIteration.lean)
works backwards from the final decision. Averaging the same transition
cannot increase the maximum difference between two future tests. Replacing
one more reply therefore adds at most the one-request error, even if the
histories reached in the two experiments differ.

[`RawGates`](Fastpq/Security/RawGates.lean) builds swap and XOR operations
from matrices with orthonormal columns. The XOR action is an involution
and can change the result only on a matching hidden entry. A common newer
write takes precedence. [`RawTransport`](Fastpq/Security/RawTransport.lean)
composes local basis equations in execution order. [`RawOperations`](Fastpq/Security/RawOperations.lean)
tracks the report register loaded by the translated sampler. The
[layout constructors](Fastpq/Security/RawLayouts.lean) derive the sample
partition and its weights. For a uniform auxiliary tape a permutation
and an inverse suffice for the equal-width layouts.

[`AdaptiveReplies.tested_example`](Fastpq/Security/BooleanReplies.lean)
needs circuit realizations only for Boolean decisions on the next
history. For finite output laws $P,Q$, a score $0\le f\le1$ obeys
$\sum_h f(h)(P(h)-Q(h))\le\sum_{h:P(h)\ge Q(h)}(P(h)-Q(h))$.
[`BooleanTests.maximize`](Fastpq/Security/BooleanTests.lean) groups
repeated outputs before taking this sum. Exchanging the laws proves the
other direction with the same budget. A single witness is fixed for each
history before the decision is chosen.

[`AdaptiveReplies.success_sequential`](Fastpq/Security/SuccessTests.lean)
also gives $\min(1,m2^{-72})$ without matching the two abort flags.
Here the circuit must realize the event “the real run succeeds and the
test accepts.” Write $A$ for acceptance, $U$ for a successful real reply,
and $P,Q$ for the real and simulated history laws. The simulator includes
its abort response. For $b=2^{-72}$, the one-sided estimate gives
$P(A)\ge P(A\cap U)>Q(A)-b$. Applying it to the complementary test
gives $P(A)<Q(A)+b$. This argument uses the same error budget even when
the real abort response depends on history.

[`RawOperations.RecordedTests.layoutTests`](Fastpq/Security/RawProjector.lean)
is a sufficient condition for the adaptive result. A single description
per history suffices if every supported output coordinate has the same
classical label for a given sample. The unobserved coordinates can remain
in superposition. The proof changes only the final accepting coordinates
when the Boolean test changes. A failure label never accepts on the
real side of this comparison.

[`Observer.routed`](Fastpq/Security/ObserverRouting.lean) needs only the
encoding of each finite key at the oracle operation and at measurement.
Each physical route is an injection on one finite list, so it has an
inverse. The construction follows the logical step forward and the
physical route backward to recover each intermediate wire. It checks
preparation, the controlled swap or XOR operation for both choices and
the final label. The sample layout recovers the operand on every supported
sample. `Endpoints.compile` supplies these derived wires to the circuit
proof, including when different logical steps merge.

[`Observer.sequential`](Fastpq/Security/ObserverCompiler.lean) specializes
the adaptive bound to a [finite control program](Fastpq/Security/ObserverCircuit.lean).
Each key pairs a work register with a public history or failure. The
original instructions may replace the report. Switched instructions
preserve the report loaded by the honest sampler. For each history,
`Observer.Verified` requires a sample layout for every batch and read,
and [wiring checks](Fastpq/Security/ObserverProgram.lean) on every key
for each packed sample. Lean compiles injective routes,
[controlled swaps and XOR reads](Fastpq/Security/ObserverGates.lean)
into basis-state operations and derives the final measurement for all
Boolean tests. This construction covers classical control in the
computational basis. The [Rust process callbacks](../../crates/fastpq_prover/src/backend/air/q77.rs)
report admission, completion and rejection events. They supply no
oracle circuit or wiring for this model.

[`Coherent.sequential`](Fastpq/Security/CoherentPrivacy.lean) handles
finite real-amplitude circuits with a measured history after each request.
The [gate checks](Fastpq/Security/CoherentCuts.lean) act on columns.
Linearity extends them to superpositions. A single draw may therefore
produce several possible histories. [CoherentBorn](Fastpq/Security/CoherentBorn.lean)
combines sample weights with squared amplitudes and proves that the
switched operations preserve the report. [CoherentPhases](Fastpq/Security/CoherentPhases.lean)
checks both branches of a two-path interference example.

[`ObserverReal.Generated.sequential`](Fastpq/Security/ObserverRealDevices.lean)
constructs the two oracle operations from their register layouts.
The [preparation](Fastpq/Security/ObserverRealGates.lean) runs the selected
prefix and retains its nonzero amplitudes. The batch operation allocates a
blank spare and exchanges the addressed cells. A read XORs the selected
answer into the response register. Transpositions extend each assignment
on occupied coordinates to a permutation of the workspace. A real
isometry after the operation can mix the amplitudes again.
The [decoder and suffix](Fastpq/Security/ObserverRealWiring.lean) return
the state to logical coordinates for measurement. [Compilation](Fastpq/Security/ObserverRealCompiler.lean)
derives the two executions at each cut and uses the same output labels
for every Boolean test of the next history. [`Linked.coherent`](../fastpq_ark/Linked.lean)
specializes this result to the q77 fields and real probabilities.

**Scope of the checks.** The main Lean project keeps the coding premise
explicit. The [curve interface](Fastpq/Security/Curve.lean) and
[`Agreement.correlated`](Fastpq/Security/MeasuredAgreement.lean) isolate
the unweighted result from the q77 verifier. A kernel audit of this project
alone does not discharge that premise.

Run `bash formal/fastpq_ark/check.sh` from the repository root with Lean
4.36.0 available to check the coding premise. The script stages the model
in a separate directory and builds the pinned ArkLib curve theorem.
[`Curve.proved`](../fastpq_ark/CurveProof.lean) connects that theorem to
the four larger domains. [The Appendix C results](../fastpq_ark/Verified.lean)
use the same interface as the standalone model. The script checks the
export for every requested theorem and permits only `propext`,
`Classical.choice` and `Quot.sound`. It then runs
`leanchecker --from-export` to replay the proofs and their mathematical
dependencies in an empty kernel.

* Both soundness proofs derive the receipt and the log checks from the
  verifier. The [compiler comparison](../../scripts/formal/fastpq_verifier_mir.py)
  selects the reviewed declarations and normal blocks. Lean parses the
  captured text and checks its control flow. The capture, the call-site
  interpretation and target layout remain trusted. The AArch64 results
  cover selected object code and linked instructions. The wrapper proof
  follows nested calls through register-directed returns for both result
  tags. TODO: extend translation validation through the verifier body,
  remaining code generation, external symbol binding and executable loader.
* The runtime uses allocator and visitor responses, live owners and
  coherent atomic observations. TODO: relate the history to native memory
  execution, including leaf callbacks, temporary buffers, heap ownership and unwinding.
* The single-transfer proof needs a refinement of the optimized Rust
  cryptographic kernels, subgroup predicate and platform dispatch. It uses
  JSON depth, general text services, state lookups, finalized
  block and preverified original data. The direct user specialization
  recovers the selected statement, sorted rows, paths, leaf commitments
  and root chain from the archive and source fields. The capture proof
  derives archive bytes and first-touch balances from modeled batches.
  The node must authenticate the initial state and applicable policy
  and supply a complete record of the native mutations.
  TODO: prove that the native wire and storage operations refine these
  steps, including refusal and fee admission, and extend authentication
  to the other instruction families.
* The quantum experiment uses a finite real-amplitude circuit with a copied
  verifier log. The observer is a mathematical input to the experiment.
  Rust implements the prover and verifier.
* The generated observer requires a packed sample layout at every batch
  and read, injective input and output routes, and real isometries.
  The workspace must hold the decoded physical output coordinates.
  Each conditional history must select the same gates and labels as the
  global circuit on its supported draws. The prefix and labels are fixed
  before the operand is drawn. The suffix may use that operand. Each
  request ends with a measured classical history. The counting argument
  assumes independent uniform input words and supplies no distribution
  for allocator or entropy-source errors.

The results concern ideal oracles. Concrete SHA3/SHAKE security, entropy,
side channels and knowledge extraction are outside these claims. The
displayed bounds do not establish 128-bit security for the whole protocol.

### Native AMX

| Theorems | What Lean establishes |
| --- | --- |
| `Trace.settlement_agreement`, `Trace.closed_later` | Across different participant roots and observation times, settled legs of one transaction agree on the Global outcome. Later steps preserve that outcome in the logical history. |
| `Resident.observed_iff`, `Resident.preserves_backing` | Publication retains all open escrows and only those closed escrows with a surviving prepared entry. Reclaiming the other closed rows preserves the required backing for every asset. |
| `Resident.validate_iff`, `Resident.exact_bound` | The ordered scan matches every escrow with a current Yes by transaction, effect and outcome, and checks each leg against its effect. A retail assessment must identify the original payer and exactly one payment. The number of resident rows equals the number of current Yes entries and cannot exceed the prepared table limit. |
| `all_timely_yes_commit`, `no_vote_aborts`, `Trace.decision_by_due_block` | Fresh authenticated Yes votes from all outstanding participants commit while height is at most the deadline and time is strictly before expiry. A fresh admitted No aborts. Once a due global block closes, a previously pending Begin has a permanent decision, with Abort if it was still pending. |
| `DecisionContext.cached_exact`, `DecisionContext.moved_handoff_exact` | Reusing the last matching open Yes gives the same retained epochs as scanning all votes afresh. Moving the verified successor and archiving the displaced epoch gives the same participant state as the handoff model after pruning. |
| `DecisionCoverage.validate_iff`, `RestoredDecision.restored_delayed_decision` | Given ordered, disjoint archived ranges and a valid live tracker, the restore scan accepts exactly when each unresolved Yes has begun by the tip and has coverage through the earlier of that tip and the saturating abort height. With ordered epoch numbers, a covering committee remains retrievable after arbitrary observations and consecutive handoffs. Its certified, included decision still verifies. |
| `HandoffSettlement.certified_release`, `HandoffSettlement.retry_preserves_ledger` | After any modeled handoffs, Commit pays the approved principal and any assessed fee from the original custody. Abort returns both to the payer. The debit and credit are exact after maintenance, including when the beneficiary is the treasury. Total supply is unchanged. Once the escrow is closed, retrying settlement preserves the ledger even if the prepared row has been pruned. |
| `RelayExpiry.scan_sound`, `RelayExpiry.discovers_first_decision`, `RelayExpiry.bounded_serviced_scan` | The Global expiry relay recovers the first authenticated decision when captured views cover its height. A Ready result certifies absence from the Begin through its captured end. With recurring successful service of outstanding height reads the scan terminates. With service at every modeled poll it needs at most `deadline + 2 − Begin height` polls. |
| `RelayDelivery.recover_terminal_iff`, `RelayDelivery.recovery_controls` | Given the reopened authenticated checkpoint for a selected carrier, a terminal result requires matching V1 identity words and the exact certified execution at its target. Either execution result survives a missing status locator. Incomplete progress and a target without this input still allow a corrected locator. |
| `RelayDelivery.search_advances`, `RelayDelivery.pruned_locator_requires_walk`, `RelayDelivery.unavailable_locator_discovers_tip`, `RelayDelivery.interrupted_search_controls` | After a completed walk, a pending or failed locator still permits a search through a higher independently observed applied tip. A miss on that path cannot authorize a retry. Canonical absence requires inspecting any unexamined suffix through the applied tip before retransmitting the same bytes. Each proof read and the first matching input still require independent authentication. |
| `RelayDelivery.extend_matches_verifier`, `RelayDelivery.rewind_clears_election` | A lower target restarts the proof walk under the original genesis trust. The restart clears the contiguous decisions and any older retained election evidence. |
| `RelayDelivery.earlier_execution_survives`, `RelayRestart.propose_checkpoint`, `RelayRestart.early_checkpoint_reopens` | When the walk finds the carrier before the locator's hint, the checkpoint records the actual height. This effective target is an admissible advance of the same identity. The restart and publication histories use the effective target for each advance. Their fixed-target progress results require that target to stabilize. |
| `RelayDelivery.custody_invariant`, `RelayDelivery.unique_application`, `RelayDelivery.prepare_requires_consent`, `RelayDelivery.fair_funded_replacement`, `RelayDelivery.exhausted_stays_unpaid` | For ordinary funded delivery, every superseded carrier has a certified rejection. Under consistent destination finality, at most one selected identity can have applied. A fresh Prepare requires consent. A durably selected replacement with certified execution is eventually recorded delivered when its locator stabilizes and reads and persistence succeed repeatedly. A certified rejection at the third ordinal leaves delivery unfulfilled permanently. |
| `RelayDelivery.pending_observation_step`, `pending_ack_iff` | For an admitted handoff with a pending carrier, one more observation within the remaining cadence preserves the selected identity and ordinal. Acknowledgement requires that same completed identity and a freshly verified execution receipt. This models the decision after prefix reads under the original lease and budget, assuming successful persistence. It establishes no timing guarantee. |
| `RelayRestart.restart_selects_named`, `RelayRestart.interrupted_retry`, `RelayRestart.fair_restart_recovery` | Reopening a previously durable Unix custody slot selects the authenticated original or its authorized replacement. Partial staging writes and stale comparisons cannot advance its cursor. After a rename and before directory sync, system recovery can retain either complete version. Once enough verified publications survive and the locator stays correct, the restarted relay reaches the original carrier's certified execution. |
| `RelayRestartWindow.observed_complete_then_rollback`, `RelayRestartWindow.reconciled_permanent`, `RelayRestartWindow.fair_sealed_recovery` | A read-only reopen can see a complete cursor after rename. A later system crash before directory sync can restore the previous cursor. Successful reconciliation makes the observed version durable across further crashes in that replacement window. Repeated visits reach certified execution when enough verified cursor advances survive and are synced. |
| `RelayReservation.visit_quota`, `RelayReservation.visit_preserves_obligation`, `RelayReservation.fair_reservation`, `RelayReservation.handoff_without_ack`, `RelayReservation.from_absence_to_history` | An ordinary slot consumes ordinary capacity. The exact carrier and handoff pair has a separate quota. Interrupted reservation can leave a partial group. Both recoverable directory images respect the quota. Repair preserves the exact contents of existing signed and in-progress records. Under the observation lease, one completed eligible visit makes the group durable. Even if each creator loses its acknowledgement, the next successful inventory sync makes both records durable when both names survive. A newly reserved ordinary slot can enter the authenticated replacement history. |
| `RelayReservation.can_defer_iff`, `RelayReservation.defer_preserves`, `RelayReservation.single_slot_progress` | Under the workflow runner and original observation leases, a Prepare grant refusal before signing can return only the exact identity-free ordinary reservation. Both recoverable images preserve the journals, approval floor, handoff members, signed carriers and proof checkpoints. With a single ordinary slot, confirmed removal lets the next completed visit reserve it for another source. Retrying the unsigned Prepare requires fresh admission. |
| `RelayHistory.history_window`, `RelayHistory.stale_writer_seals`, `RelayHistory.fair_durable_windows` | Before comparing the file digest, each publication syncs the custody directory. Across any sequence of replacements and crashes, the visible checkpoint is at most one authorized transition ahead of the durable one. Even a failed stale comparison can make the prior visible checkpoint durable. For a stable carrier with certified execution, recurring service eventually makes its completed cursor permanent when each counted advance survives to a directory sync. A later inventory or publication can supply that sync even if the writer lost its acknowledgement. |
| `RelayHistoricalHandoff.boundary_gate`, `independent_boundary`, `corrected_hint`, `signed_growth`, `next_effect_turn` | With the original lease and binding, independently verified success advances the schedule while unresolved local fee custody survives. A corrected status hint at the inspected height leaves the authenticated prefix intact. After a negative scan and successful publication of a higher bound, one carrier read leaves the next visit to the effect scan, assuming continued growth and available proofs. |
| `RelayHistoricalHandoff.publication_gate`, `observation_requires_effect`, `check_sound`, `split_budget`, `occupied_cold_recovery` | A failed native proof check precedes file publication. When a later pair fills the handoff quota, a cold predecessor scan can advance the schedule only with a verified successful execution of the requested effect. Fixed-source visits compose across read budgets. Progress assumes stable trust and lease, an adequate height bound, successful successor reads and no shutdown. The volatile cursor confers no carrier acknowledgement, signing authority or durable checkpoint. |
| `ready_closes`, `Trace.all_serviced_settle`, `Trace.eventual_atomic_resolution` | Starting from a pending Begin, eventual execution of a due global block and service of every outstanding funded leg imply a common time after which the global decision and all those settlements agree permanently. A matching admissible settlement attempt pays or refunds its escrow. |

Names in this table are under `Amx`. The trace reuses the native ISI models for the global coordinator and independent data space roots. Assumptions include consistent initial state, transaction identity binding, authenticated inclusion and finality, original custody, and representable block heights and times. Restore relies on the enclosing authenticated State or replay of certified handoffs for the provenance of each committee. Relay recovery assumes a stable finalized Global prefix and access to the original source. Ready permits an expiry submission. Global still checks admission and any intervening decision at execution.

In `Iroha.Isi.Amx`, `pays_requires_delivery` requires admission of the full payment before funding. The host checks the signed assessment against the original payment and policy, projects the balance after maintenance, checks incoming capacity, and validates the custody debit. The model treats these checks as host inputs. The escrow holds principal plus any quoted fee. On Commit the host supplies the receipt and billing update for the frozen assessment, even for a zero fee. The model executes the exact ledger movements and treats those record updates as abstract state transitions. `settle_policy_independent` shows that changing these checks preserves the result of settling a certified decision for fixed ledger, fees and transcript rules. Settlement still needs payable fees, a valid transcript, a registered receiver, adequate custody and representable balances.

The trace uses closed escrow history to prove agreement and solvency. Native State stores the `Resident.rows` projection. If the authenticated Global height already exceeds the deadline, a delayed settlement reclaims its row in the same publication. Restore validates the supplied rows directly and rejects even a closed orphan. The model assumes the surrounding graph validator enforces strict key ordering, account identities and asset scope.

The examples execute a two-participant vote at both deadline boundaries, a 40-unit payment and refund, settlement after three handoffs, and rejection of a substituted decision block. They cover an indefinitely idle pending Begin, a refusal before funding, and both certified outcomes after a policy change and revocation. The verified protocol is native AMX with transparent escrows. The restart theorems assume same-directory atomic replacement on a Unix filesystem that honors file and directory sync, a stable cooperative lock, the original owner and trust, and a previously synced slot for checkpoint replacement. The reservation model also starts from absence on the Linux, Android and Apple exclusive-rename paths. It distinguishes a visible reservation from a synced one, including the interval between publishing the two handoff files. The link-and-unlink fallback, whole-node crash recovery, the private-note protocol and real-network deadlines have separate qualification. [AMX protocol](../../specs/sumeragi.md) · [Payment policy and custody](findings/game_amx_kaigi.md#amx-payment-policy-at-prepare)

Run the native regression tests for authenticated replacement, durable cursor recovery, consent and ambiguous submission with these filters.

```sh
cargo test --locked -p irohad_lib --lib -- amx_relay::ledger::retry_tests:: amx_relay::ledger::approval_tests::
cargo test --locked -p irohad_lib --lib -- amx_relay::ledger::pending_progress_tests:: amx_relay::pending_custody::tests:: --test-threads=1
cargo test --locked -p iroha_payment --lib -- workflow::engine_tests:: workflow::journal_tests::
```

## Citizen referenda

`Iroha.Isi.Governance.CitizenReferenda` models the two governed implementations
`iroha.governance.referenda.v1` and `iroha.governance.referenda.keyless.v1`
([specification](../../specs/governance_pipeline.md#citizen-referenda)): the new instruction, and the `citizen` variants of the two
rebound ballot instructions. Titles and questions are lists of Unicode scalar values. Selectors are opaque numbers with
the two pure functions of the baseline ballots, the grammar and the typed-fingerprint shape. The model takes the
selected implementation, the network's voting policy and the derived protocol account IDs as inputs.
Each implementation selects the asset before looking up its fixed decimal scale in the ledger.
Creation fails if the selected definition is absent or lacks a fixed scale.
The model leaves root selection and address derivation to the runtime.
`CitizenBonds` adds the release of a bond and the change of an account's ID. A ballot of the citizen holds the bond until
the stored status of its referendum is closed. The citizen's own referendum holds it until the executing height is past the
window, whether or not the stored status was updated. `SignedBallot` models what happens to a signed ballot before it runs:
the binding of the transaction to its one ballot, and the check that reserves room for the penalty of a rejected ballot.
`LockDuration` models the shortest and the longest lock of a ballot. `Runtime.Foundation` models which founding recipe a
root owns ([specification](../../specs/live_runtime_upgrades.md#34-optional-signed-global-foundations)); its input is the publication history,
and how a recipe compiles is outside the model.

| Theorems | What Lean establishes |
| --- | --- |
| `authority`, `fresh` | Only a bonded citizen creates a referendum, and only for a selector that no referendum, election or lock uses. |
| `words` | The title has one line of 1 to 160 bytes and the question 1 to 2,000 bytes. Neither has control, separator or text-direction characters, or a space or line break at either end. |
| `window` | The start and the length lie within the published limits, and voting starts after the creating block. |
| `voteable` | The selector passes every selector rule of a ballot, the policy is frozen at creation, and voting needs citizenship only. |
| `original` | The original implementation freezes the configured voting asset, its scale and the original custody accounts. |
| `keyless` | The keyless implementation freezes the citizenship asset and its scale, registers distinct controller-free protocol accounts for bond escrow and slash receipts, and preserves the voting thresholds, minimums and conviction rules. |
| `live`, `creations_keep`, `one_open` | A proposer cannot create another referendum until the last voting height of the first is over, whatever ballots or creations by others come between. |
| `UnregisterCitizen.releasable` | A bond is released only when no Parliament attempt retains the citizen, every referendum with its ballot is closed, and its own referendum is closed. |
| `one_bond_one_referendum` | In every reachable state, two citizen referenda that are not closed have different proposers, and each proposer has a citizenship record. This also holds across releases and rekeys. |
| `replace_keeps_open_referendum` | A successful `ReplaceAccountController` gives the new ID exactly the open referendum of the old one. It is refused if the new ID already had one. `Finalize.referenda` and the `referenda` invariants of `AddSignatory`, `RemoveSignatory` and `SetAccountQuorum` state the same for the other ways to change an ID. |
| `others_kept` | Creation changes no other referendum or proposer, and no lock, bond or balance. |
| `CitizenCast.authority`, `CitizenUpdate.authority`, `citizenship_checks` | A voter signs for itself and has a citizenship record at the bond. No permission is read. |
| `CitizenCast.baseline`, `CitizenUpdate.baseline` | Without the addition, and for every other selector, the baseline ballot runs unchanged. |
| `CitizenCast.keeps`, `CitizenUpdate.keeps` | A ballot never changes the frozen policy, window or proposer of a created referendum. |
| `one_list`, `bound_ballot`, `unbound_has_none` | The binding and the penalty check agree on what a ballot is. The check is free of block-stopping faults exactly when it knows every ballot that the binding knows. The witness `update_is_a_ballot` shows the fault of a list without `UpdatePlainConviction`. |
| `reachable_never_faults`, `signed` | In every reachable state, whoever signs a ballot of any kind, the penalty check does not stop the block. This rests on `Owned`: every lock is stored under its owner, also after a rekey. |
| `reserved` | A penalty moves at most the locked amount, once, between the two accounts that the check reserved room for. |
| `shortest_exact`, `shortest_falls` | The reported shortest lock says the same as the duration rules of the handlers, and it never rises while the window runs. |
| `ballot_lasts` | A ballot that satisfies the rules of its referendum in one block satisfies them in every later block of the window, the limit included, if only the height has changed. |
| `range_exists`, `raise_allowed` | In every reachable state and at every voting height, the longest lock is the same for every voter and never below the shortest one. A voter with an unslashed lock can always raise the bond. |
| `CitizenCast.longest`, `CitizenUpdate.longest`, `longer_adds_nothing` | A lock in a citizen referendum keeps the limit, and a longer one would have the same weight. |
| `places_become_free` | In every reachable state, each lock of a citizen referendum expires at most `longestIn` blocks after the last voting height, whatever anybody votes and however often. |
| `Foundation.owns_signed_only`, `Foundation.baseline_owns_none` | A root owns the recipe that its genesis signed and no other, whatever it adopts later. A root founded on the recipe that combines SCCP and referenda owns neither of the two smaller recipes. |
| `reachable_covered` | In every reachable state, custody covers every citizenship bond, ballot lock and restitutable slash, also when citizen referenda are created and voted in. |

## Kaigi calls

`Iroha.Isi.Kaigi` models the call record in domain metadata. `Iroha.Isi.KaigiSession` models the typed calls of
the governed addition `iroha.kaigi.sessions.v1` ([specification](../../specs/kaigi_sessions.md)): the header, roster pages, seats, deposits and
the custody balance. Its catalog entries are the six wire identifiers of the addition and the `typed` variants of the seven rebound instructions.

| Theorems | What Lean establishes |
| --- | --- |
| `Op.sound`, `History.sound` | Every accepted instruction keeps the typed tables consistent: counts equal the stored rows, no bound is exceeded, no row outlives its header, and the account index lists exactly the accounts with a duty or a claim. |
| `Change.epoch`, `History.epoch` | The epoch never falls within one call instance, and two states of a call with the same epoch have the same roster and media keys. |
| `leave_available`, `evict_available`, `end_available`, `host_end_available` | A departure, a removal or an end is not refused for lack of room. Only a saturated 64-bit counter can refuse it. |
| `evict_bars`, `barred_refused`, `Op.barred` | A removed account has no live seat. It returns only after a new invitation, or after the host lifts the ban of a public room. |
| `History.sequence`, `transparent_sequence_restarts` | In a private call one seat owner never uses a participation sequence twice. A transparent call can start again at the same sequence. |
| `Claims.terms`, `repeated_voucher`, `Op.payment` | The host is paid at most the deposit, the price of the acknowledged time and the price of the metered time. The same voucher pays nothing once its time is metered and paid. Money moves only from the signer into custody, or from custody to the current host or payer. |
| `Refunds.closes`, `Op.conserves`, `Ledgered.backed` | Paid and returned amounts add up to the deposit when it closes. Each instruction moves custody by exactly the change of the open deposits. Over any history custody covers the sum of all open deposits. |
| `Touch.header_last`, `Touch.rows_kept`, `prune_runs` | No row goes before the retention time, the header goes last, and `max 1 (ceil (rows / 256))` runs remove a settled call. |
| `Op.readable`, `Ledgered.readable` | What an open deposit still holds is always a valid amount, so it can be returned and restored. A top-up that would break this is refused. |
| `coversAll_iff`, `Ledgered.restores`, `Ledgered.restores_from_empty` | The restore check of custody compares exact sums, however the amounts differ in size. Every State that typed calls reach passes the restore checks of calls, pages, seats, deposits and custody. |
| `routed_relay_not_retired`, `routed_relay_keeps_key` | A relay on an unexpired route can neither retire nor replace its key. |

Custody can hold more than the open deposits, because anybody can send assets to it and because the refund of an abandoned deposit leaves the money there.
The history theorems assume nondecreasing block times below the 64-bit maximum. The payment theorems assume that asset maintenance charges never touch custody (`Kernel.Clean`),
that the custody account signs nothing and belongs to no rekey lineage (`Surroundings`), that stored balances are valid amounts, and that an ID given up in a rekey is not registered again where the history cannot be followed (`NoReturn`).
The restore checks of other tables (relays, reports, domains, rekey histories), Torii readers, events and telemetry are outside these models. A [finding](findings/game_amx_kaigi.md) describes how a receipt could register a given-up ID under the baseline.

## Modelling rules

1. **Read the handler first.** Model what the code does, not what a comment, a name or a
   specification says. Follow every helper the handler calls until you reach a pure function, a
   table read, a table write or a primitive of `Iroha.Core`.
2. **Complete state effect.** Every table the handler (or a helper) writes is a field of the family
   state and is written by the model. Every table it reads to decide success is a field too. A
   value the handler only logs, meters or emits as an event is not state; say so in a comment when
   the event is consensus-visible and omitted.
3. **Guards in order, as decidable conditions.** Each rejection of the handler is a `require`,
   `expect`, `expectNone`, `requirePerm` or failing ledger event, in the handler's order.
4. **Opaque only where it is opaque.** Signature, proof, certificate, hash and canonical-encoding
   checks may be abstract predicates (fields such as `verifies : Args → Bool`). Arithmetic, bounds,
   counters, heights, permissions, ownership, status machines, replay protection and value
   movements may not.
5. **Value moves only through `Iroha.Core`.** Use `move`, `mint`, `burn`, `ledger (.relocate …)`,
   `ledger (.account …)`, `ledger (.define …)` and `ledger (.retire …)`. A helper that charges a
   fee, settles a maintenance charge, funds an escrow or pays a reward is a `move` in the model.
   Numeric quantities are `Nat` counts of `10^-28` units.
6. **`return` leaves the whole definition.** Inside `let x ← match … with`, `let x ← if … then` or a
   nested `do` of those, `return e` ends the surrounding `do` block with `e`; it does not bind `x`. End
   such a branch with `pure e`. (A `return` inside `fun … => do` only leaves the function.)
7. **No shortcuts.** No `sorry`, `axiom`, `native_decide`, `unsafe`, `partial` definitions inside
   statements, or theorems that restate a definition under a stronger name.

## What every instruction must prove

| Fact | Statement |
| --- | --- |
| `characterization` | `(exec …).run w = .ok ((), w') ↔ guards ∧ w' = successor`, the exact success condition and the exact successor state. For an instruction that never succeeds use `refusal` instead: `(exec …).run w = .error …`. |
| `effects` | `(exec …).Within c` for the smallest effect class `c`. The frame, conservation, no-escalation and backing theorems of `Iroha.Core` then apply without further work. |
| `authority` | On success the authority held the permission, role, ownership or signature the instruction demands. If anyone may submit it, prove a theorem named `…_permissionless` that exhibits success for an arbitrary authority. |
| `conservation` | For instructions that touch value: what each named balance and total becomes (for example custody in equals custody out, payout plus refund equals the locked amount), or that totals are unchanged. |
| `invariant` | The family's safety invariant is preserved: solvency of custody, status machine monotone, no replay (a nonce, nullifier, receipt or one-shot marker cannot be consumed twice), revisions strictly increase, quorum and bound limits respected. |
| `property` | Anything else worth proving. |
| `witness` | A concrete environment, authority, argument list and world in which the model succeeds (`Iroha/Isi/Witness`, attached with the `witness` command of `Iroha/Core/Witness.lean`). It shows that the characterization is not vacuous; an instruction that only refuses needs none. |

A characterization may compose shared sub-programs: where a handler calls the numeric movement
kernel, a batch loop or another instruction, its right-hand side can name that sub-program's own
exact run instead of unfolding it. It never mentions the registered model itself.

Every state-machine family must prove at least one invariant over *all* its instructions: define
`inductive Step : State → State → Prop` (or a list of commands) and prove that the invariant holds
in every reachable state, not only after one step.

Register each instruction with the `isi` command (see `Iroha/Isi/Kernel.lean`). Anchors in `rust`
are `path::text`, where `text` is a substring of exactly one line of the file: the line that starts
the handler item. List the helpers whose behaviour the model depends on as well.

## Conformance vectors

A source review pins a model to its handler. A conformance vector executes both on one input.
`Conformance/Vector.lean` describes the accounts, definitions, balances,
NFTs, metadata, direct grants, roles, scoped account aliases, triggers and retained contract
bindings in the initial world. Each family starts from the neutral tables used by its success
witnesses. A case specifies an authority, a world and an instruction.
`scripts/formal/isi_conformance.py --write` runs every case's registered model in Lean and writes
the outcome to `vectors/`. The outcome is the refusal class, or the observed balances, definition
totals with their mintability, accounts, NFT owners, asset and NFT metadata, transfer-control
records, direct permissions, role contents and memberships, registry ownership and metadata,
active data triggers and the family-specific registry rows afterwards. The exporter checks each case against the catalog and
requires its ledger trace to stay within the observed global balance partitions.

`crates/iroha_core/tests/isi_conformance.rs` builds the same world in a `State` after an
authenticated genesis. Roles and memberships are registered and granted by that genesis, the only
public way to seed membership. It then executes the instruction through the executor as the case's
authority, in a transaction with a call hash, and compares. The test owns the correspondence
between the two worlds: identities, decimal quantities, and the table from executor errors to
`Err` classes.

```sh
python3 scripts/formal/isi_conformance.py --check      # from the repository root
cargo test -p iroha_core --features iroha-core-tests --test isi_conformance
```

The domain-registration success runs inside a signed genesis. Its frame comparison uses a second
genesis with the same signer and setup, omitting only the instruction under test. Other
instructions run after genesis.

A changed model or case makes the committed vectors stale until `--write`. A disagreement is either
a model error (fix the model and its theorems) or a handler defect (record a finding). Vectors are
tests: agreement on the listed inputs says nothing about others.

After a success the Rust test also checks the frame. No balance, definition total or asset
metadata row may change outside the global partitions of the observed accounts and definitions.
The observed set contains every key the model's ledger trace touches, so the two comparisons
together cover those tables. The replay also compares registry rows outside the observed
identities. For a refusal it compares the exact error class and drops the transaction.

The projection omits events, permission epochs, cache invalidations and the per-transaction
counters of account admission. The lifecycle cases explicitly identify the indexes they observe.

The account metadata vectors use a root with application polls inactive. In
`MetadataPoll`, an active root routes `app_poll_register_v1` to self-enrollment and
rejects it if the anonymous ballot service is missing or the poll owner cannot be resolved.
Both ML-DSA owners require a single, directly signed self-write and a ready epoch on the
same network. The `strict_schedule` theorem separates their admission rules. The standard
owner checks the validated committee's signing algorithm and requires the PQ beacon under
NPoS. The threshold owner requires NPoS, a bootstrap or installed threshold beacon and a
nonempty committee in which every seat uses ML-DSA. The `mark_used_once` theorem proves
that a successful strict registration consumes the transaction-local authorization.
A refusal returns no successor state.

The `registration_window` theorem covers the threshold lookup on every enrollment.
Threshold polls must open after the block timestamp and within 30 days of it. They must
close after opening and within 90 days of it. The witnesses check both inclusive limits,
one millisecond beyond each and a closing time at the maximum timestamp.
All owners check the stored board's opening time, capacity and seat uniqueness. Only the
selected poll changes in persistent storage. Runtime selection, the executor's authorization
for this exact instruction, the ready epoch's fields, typed decoding, digests and encoding
are inputs.
The `one_seat` theorem rules out repeat enrollment for the same session. The witnesses
in `Witness/RegistryAccountSet.lean` exercise all three owners' admission rules, including
refusals for an unresolved owner, a missing executor mark or an ineligible schedule.

The Lean witnesses and focused Rust tests also exercise two cases outside these vector worlds.

- Direct account registration and fresh native multisig registration count the members of the
  revealed, validated controller. Outside initial genesis, implicit receipt with fewer than two
  members requires the global root. The handler rejects a private root with a policy error and
  missing or malformed scope with `invalid_parameter` before charging a fee or consuming quota.
  This check is separate from the executor's earlier scope check. See `RegistryAccountRegister`,
  `RegistryMultisigRegister` and `private_root_home_tests.rs`.
- For a signed SoraSwap input, `Transfer.grant_free_iff` assumes the host validated the live
  authorization and resolved the direct call, including its image, ABI and custody checks.
  Only the first queued instruction can use the matching debit. Only `swap_exact_in` permits
  a smaller positive amount. The transfer then uses the owner's ordinary movement checks.
  See `signed_swap_debit` in `AssetNumeric.lean` and the tests in `executor/swap_output.rs`.

| Vectors | Instructions | Cases |
| --- | --- | --- |
| `asset_numeric.json` | numeric `iroha.mint`, `iroha.burn`, `iroha.transfer` of `Asset` | 50 |
| `nft.json` | `iroha.transfer` of `Nft` | 12 |
| `asset_metadata.json` | `SetAssetKeyValue`, `RemoveAssetKeyValue` | 16 |
| `transfer_controls.json` | transfer availability, blacklist, outbound limits, holding limit | 20 |
| `permissions.json` | `iroha.grant` and `iroha.revoke` of `Permission` | 16 |
| `roles.json` | `iroha.grant` and `iroha.revoke` of `Role` | 9 |
| `nft_metadata.json` | `iroha.set_key_value` and `iroha.remove_key_value` of `Nft` | 10 |
| `account_metadata.json` | account metadata, protected keys and retail enrollment | 41 |
| `trigger_metadata.json` | trigger metadata, enablement and the active data-trigger index | 38 |
| `role_lifecycle.json` | register and unregister roles | 22 |
| `contract_permissions.json` | instance-scoped grants, revocation and role contents | 28 |
| `daily_limits.json` | DAY caps, clearing and SNS delegate authorization | 28 |
| `domain_metadata.json` | domain metadata and Kaigi relay allowlists | 28 |
| `definition_metadata.json` | asset definition metadata and issuer-only policy | 24 |
| `account_lifecycle.json` | register and unregister accounts | 22 |
| `domain_lifecycle.json` | register and unregister domains | 10 |
| `nft_lifecycle.json` | register and unregister NFTs | 15 |
| `definition_lifecycle.json` | register and unregister asset definitions | 19 |
| `ownership_transfers.json` | transfer domains and asset definitions, owner indexes and Musubi generations | 29 |

All 437 vectors agree with the Rust handlers. The daily-limit cases exercise the DAY-window
transfer control that the IVM host queues. The enablement cases exercise the host's boolean write to `__enabled`
on a registered trigger. Contract permission cases submit the scoped grant or revoke instruction
to the ordinary executor. These tests start at the queued ledger instruction.

Replay identified the following corrections to the models and their fixture worlds.

- **Unknown definition:** the executor refuses a mint, or a burn by a non-holder, as not found,
  before it consults permissions.
- **Unregistered authority:** a permission lookup reads the authority's account, so it is refused
  as not found. This applies to mint, burn, transfer and NFT transfer.
- **Burn beyond the balance:** the reward-custody precheck refuses it as an invariant violation.
- **NFT transfer:** the executor's `can_transfer_nft` runs before the handler's source lookup, and
  the handler's own repeat of it refuses as an invariant violation.
- **Transfer controls:** the handler, not the executor, checks authority, and refuses as an
  invariant violation.

- **Registry metadata and permissions:** the native issuer-only definition guard and retail
  enrollment issuer checks return invariant violations. The retained-contract permission preflight
  wraps bad payloads and missing retained authorization data as permission refusals.
- **Registration:** invalid asset definition names, descriptions and alias declarations, and
  missing alias-management authority for a definition or a new account, are native invariant
  violations. Genesis grants its signer three alias permissions scoped to the universal data space.
- **Ownership:** the executor checks the declared source and actual owner before native source
  and destination lookups. The linked source alias can affect the domain-transfer preflight.
- **Daily delegation:** failure to resolve the target's active SNS binding fails the native
  delegate authorization check. The definition owner can set the control without that binding.

No vector has shown a handler defect.

## Findings

When a handler does not satisfy a property it evidently should, do not weaken the theorem silently.
State the strongest true theorem, prove the counterexample as a theorem
(`theorem …_counterexample`), and record it in `findings/<family>.md` with the Rust location, a
concrete triggering state and the proposed fix.
