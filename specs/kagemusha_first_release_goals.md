# KAGEMUSHA first-release qualification goals

This execution plan closes the existing [single-design §10.1 requirements](kagemusha_single_design_proposal.md#101-first-release-completion-sequence).
It does not change the monetary, platform, size or performance requirements.
All goals remain open until their stated evidence exists for the candidate.
The [evidence gate](kagemusha_evidence_gate.md#8-recorded-results) records
qualification; the [native finality goals](kagemusha_native_finality_goals.md)
and [compact artifact contract](kagemusha_compact_artifact_goals.md) retain
their component ownership.

## Candidate and first-release rules

- Work in the existing checkout; preserve concurrent changes. Do not create a
  branch, worktree or commit without the owner's request. Use `git rm` for
  tracked-file deletions and format only changed Rust files with edition 2024.
- Finish implementation and focused regressions before the qualification
  capture. Obtain the owner's frozen-source window before building the shared
  release candidate; a merge or unresolved conflicts must be concluded first.
- Delete replaced implementations, unused dependencies, layouts, aliases,
  exports, fixtures and fallback decoders after migrating retained behavior and
  assertions. Keep one current implementation. Rejection tests for retired input
  remain useful; retaining an old decoder or key fallback does not.
- Keep exact commands, source/compiler inputs, lockfile, signed catalog, key,
  native-library and SDK hashes under `target/qualification/`. Retain failed and
  interrupted attempts. A changed consumed input requires affected evidence
  to be repeated; a historical pass never qualifies a new candidate.
- Keep software fixtures, local four-validator networks, live Taira and physical
  devices separate. No component test or host timing closes a phone requirement.

## Ordered goals

| ID | Owner / existing goals | Completion result |
| --- | --- | --- |
| KR0 — Coherent candidate | Release/native/SDK, G7 | Capture the frozen source and actual compiler dependency closure; regenerate and strictly admit the complete source profile for each selected engineering and production installation, with matching registry DATA; rebuild CLI, Core, Core-ZK, Android, Apple and host native consumers; rerun host JNI and the complete host journey. Run the M3 `prepare` → `run` → `summarize` protocol with three fresh-process blocks, process CPU for one worker, observed elapsed time for four and kernel RSS. Record actual current route/program counts rather than copying an older catalog. |
| KR1 — iOS release and restore | Native/Swift, G2 | Trace Selected, journal, signature, anchor and exposed Payment through interrupted/ambiguous writes, concurrency, restart and replay. Exercise supported stock-device backup/restore and migration schedules. A released Payment must exclude an old head under the same usable key through a nonrollback authority, or make that key unusable. Retain the existing double-anchor-loss counterexample until an actual platform guarantee excludes it; Keychain readback and additional writes alone do not close it. |
| KR2 — Complete monetary lifecycle | Wallet/Core/SDK, G4/G5, NF1–NF6 | Execute enrollment → activation → funded Load → offline A→B→C → Unload → once-only ledger payout. Include receiver restart with a fresh-ID duplicate Receive, reverse-direction payments, Receive folding, ArchiveReceive, ArchiveStatus, fees, quota/lease controls, local blacklists and charge continuations. At every durable boundary cover crashes, lost acknowledgements, exact retries, duplicate credits, conflicting inputs, invalid proofs and stale state; preserve conservation and every committed payment. Run host, four local validators and live Taira separately. |
| KR3 — Physical phones | Android/Swift/carriers, G2/G4/G7 | On the specified Pixel 6 / Android 17 and iPhone 16 Pro Max, retain actual key attestation/App Attest, activation, funded Load, bidirectional offline payments over each supported NFC/QR/Nearby carrier, restart/interruption and Unload. Record actual model/OS/build/carrier; a different phone or a simulator does not close this goal. Request concrete unlock, biometric and tap actions when the device harness is ready. |
| KR4 — Complete envelopes and resources | Model/proofs/SDK, G1/G4/G7 | Retain genuine canonical Request, Payment, payer companion, both Credited forms, CreditStatus and Lineage envelopes for every current supported selector. The payer companion and simple session-control frames are ≤2,048 B; Request, Payment and Credited envelopes, with their required dependencies, are each ≤10,034 B (§8). On a declared physical-device/OS/carrier population measure two-second p95 durable completion, cold opening, peak memory, retained storage, energy and separate time until received value is spendable. Preserve failed, cancelled and slow trials; calibration cannot convert a failure into a pass. |
| KR5 — Proof correctness and privacy | Proof owners/independent reviewer, G3 | Run genuine native/circuit binding mutations for every consumer, Ω opening and both exposed accumulator decisions. Discharge [C12](kagemusha_c12_composition_v1.md) for the actual setup, every operation's compiled Q prefix, RP57 interfaces, exposed challenges, adaptive histories, retained private state, checkpoints, retries and joint folding/publication, with explicit assumptions and independent review. Regenerate descriptors, keys and catalog and rerun affected genuine proofs after any construction change. |
| KR6 — Retirement and generated delivery | Component/release owners, G6/G7 | Remove every confirmed superseded implementation and its unused build edges without losing assertions or runtime bindings. Regenerate OpenAPI manifests, `release/openapi-cargo-lock-v1.txt`, environment inventory, panic-boundary inventory and release feature-graph seal from the final source. Prepare a concrete dependency-budget baseline for owner review. Update concise source-adjacent truth and coordinate affected public documentation in `iroha-docs`. |
| KR7 — Verified delivery | All component owners, G7 | Rebuild matching consumers and pass focused regressions, required workspace tests, applicable strict clippy, Kotlin/Swift/Python/JavaScript/C# suites and release checks on the identified candidate. The final §10.1 report names defects/regressions, artifact identities, network/device measurements, cryptographic assumptions, and every remaining external dependency with its smallest necessary decision. No unexecuted or failed requirement is marked complete. |

KR1 and the independent proof, lifecycle, retirement and harness work may proceed
while the KR0 freeze or a physical dependency is unavailable. Final qualification
must still use matching inputs after those changes.

KR2 has two distinct scheduling prerequisites before the phone journey:

- Qualify the implemented phone-probe bindings from actual OS foreground and
  charging observations to the existing `setActivity` API. The bindings await
  initial publication, use independent control queues and retain failed cleanup
  ownership. Compile matching consumers and execute the authored regressions;
  on physical phones cover activity changes during a synchronous fold, close
  failures, teardown and reopen without stale callbacks reaching a new owner.
  Source review alone does not qualify OS notification timing or fold progress.
- Qualify the implemented Core admission, Native source barrier and current-ABI C/JNI/SDK
  integration around the [deferred ArchiveSent queue](../crates/iroha_core_zk/src/kagemusha_wallet_state_v1/deferred_archive.rs)
  required by §5.3. Exact Credited originals enter custody before verification;
  first verified receipt and age observations remain bound to their actual Send.
  Only exact Archive Complete permits dequeue. Definitive receipt rejection
  advances intake; local read, resource and verifier failures remain retryable.
  Core owns logical exchange leases, accepted child calls and a private dispatch
  permit bound to the current source and exact queued request. SDKs register
  exchanges before worker/UI waits, join accepted tasks before end and retain
  exact cleanup ownership on failure. Fresh mutations require an exchange;
  public raw commit and direct receipt-to-Archive entry points are removed.
  Selected Pending recovery precedes new idle admission. Immediately before an
  unselected Archive, Native requires no open/requested exchange, empty fold
  backlog and at least one of actual charging, at least 16 deferred steps, or
  oldest age of 24 hours. Native wall time governs only this local age alternative, never monetary
  authority or the §7 time-control clock. One Archive runs at a time. Later fresh
  head mutations wait outside Payment priority for its covering fold; delayed
  speculation cannot interrupt that fold. The current selected head reconstructs
  this obligation after restart. Typed preflight refusals preserve only an exact
  unused review; operational failures do not masquerade as retained reviews.
  The existing maintenance worker now discovers retained work on open and
  performs bounded recovery, receipt verification, eligible folding and exact
  Archive dispatch. Exchange release and intake notify it; oldest-age timers
  requery Native source and time. Qualify this automatic progress, event/park
  races, explicit retry of observed failures and close ownership; source
  integration alone does not establish runtime liveness.
  Rebuild matching current-ABI consumers and execute authored queue, admission,
  recovery, cancellation and lifecycle regressions, genuine native fixtures,
  four-validator journeys and phone probes. Source checks and read-only delivery
  projections do not establish runtime durability, liveness or phone timing.

### Ordinary redemption accounting

The proposed native implementation `iroha.kagemusha.redemption.v1` rebinds
`KagemushaWalletLedgerV1` through the governed catalog. It leaves the baseline
selection unchanged. The first cut requires the original binding and no retained
issuance or payouts. Earlier payout records lack the asset incarnation, so an
unindexed root with issuance retains its completion graph until an authenticated
migration can prove the allocation. Each restored generation with unattributed
issuance must still execute the ledger interface and its bound implementation.
The Spartan guard remains independent.

For each root, immutable scheme and asset registration (including the reserve
account and balance scope), remaining principal equals funded Loads minus gross
paid Unloads minus paid fee credits. A Load's separate online charge never
increases the principal. Offline movement conserves it. Begin, Append, abandoned
stages and refused transactions discharge nothing. Finalize and a direct Unload
each discharge the actual reserve debit, including any charge split. A Send fee
remains inside principal until payment of its own credit ID. Exact retries return
the existing record before entering the batch. A deposit alone creates no claim.

Ledger tags 19–22 encode one checked u128 balance per funded registration,
Unload and fee attributions keyed by replay identity, and one u64 count of
positive balances per root. Each attribution binds the asset, scoped reserve
digest and exact Norito payout. One transaction commits these rows, the original
receipt or replay marker and the numeric effects. A payout adds three index
writes and an issuance adds two. Both snapshot generations reconstruct totals
from the immutable history with checked carry and one accumulator per
registration. With or without indexes, the sum of next Load ordinals across
wallets in each registration must equal the retained issuance count. Each
issuance requires its event path and the total path count must match the total
issuance count. A reusable bitmap checks distinct in-range ordinals for each
wallet in canonical key order. It needs one bit per ordinal of the largest
wallet, rounded to bytes, bounded by half the snapshot row count in bits.
Together these checks cover every ordinal from zero up to each next Load,
regardless of request order. Each positive bucket must have a validated original verifier
installation for its scheme and sufficient numeric balance in its exact registered
reserve on the same cut. The asset incarnation, scale and balance home must
match. Excess deposits never increase the liability. A fully drained bucket
requires no positive balance. Only restoration scans these buckets. Each funded
generation also needs an executable redemption closure under its own published
selection. A completion-only restriction preserves redemption. Disabling that
path is valid after the last claim drains.
Activation reads ordered tag ranges and the count, without
enumerating wallets. Disabling or rebinding a required dependency is refused
while exposure survives. Completion-only admits payouts and retains replay
evidence. A drained registration and unrelated reserve funds can remain after
disablement. This candidate has no authority to activate itself.

## Verified source starting points

The supplied older capture is not the current catalog or size authority:

- The current model's Payment overhead is **1,394 B**, its sigma capacity is
  **3,520 B**, and its Omega transport capacity is **5,120 B**. These are
  structural capacities, not newly measured genuine proofs. See
  [`kagemusha_wallet_v1.rs`](../crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1.rs)
  and its `size_tests` and role-capacity tests.
- Current `SigmaRelation` supports **four Send masks (0–3)** and **one Receive
  selector (0)**. Blacklists are local policy, not an additional proof selector.
  Ordinary and renewed Receive are distinct recursive variants and both require
  qualification. The compiled route domain has **22 routes**; the checked-in
  registry contains **18 Q-program indices** as DATA. Derive actual admitted route
  and program counts for each selected installation rather than copying registry
  data or the historical 52-route / 32-program capture.
- The [native exchange procedure](../crates/iroha_core_zk/src/kagemusha_wallet_enrollment_v1/tests/native_exchange.md)
  and its `controls`, `fee`, `online_charge`, `send_recovery` and
  `message_census` modules provide artifact-dependent host entry points.
  The fresh-ID duplicate Receive after a fully folded receiver restart is
  already asserted in `native_exchange.rs`; the renewal continuation also
  exercises reverse B→A spending of received value and receiver renewal after
  the Request. Matching execution remains required for both.
- The real network owners are
  [`continuation.rs`](../integration_tests/tests/kagemusha_network_setup/continuation.rs)
  (`execute_four_validator_monetary_continuation`) and its `fee` module.
  The maintained [acceptance controller](../scripts/kagemusha_network_acceptance/README.md)
  keeps the fresh genesis owner, native DKG, catalog and six monetary handoffs
  attached to one live four-validator occurrence. Rebuild both daemon and harness
  from the same captured source; controller tests alone do not qualify that journey.
  The [engineering issuer composer](../integration_tests/tests/kagemusha_network_setup/continuation/issuer/README.md)
  prepares the same-network configuration from explicit worker, platform and application-session scope originals;
  its empty eligibility table grants no approval. Native compilation, Linux startup
  and actual online enrollment remain separate acceptance steps.
- The iOS residual model is
  `wallet_advance_v1_crash_matrix_keychain_multiple_write_loss_remains_unqualified`
  in [`crash_matrix_tests.rs`](../crates/iroha_core_zk/src/kagemusha_wallet_advance_v1/crash_matrix_tests.rs).
  It is a counterexample under modeled storage loss, not proof that stock iOS
  permits that schedule. Physical adapter probes alone do not test native Payment
  release or establish the missing persistence guarantee.
- Apple's [Keychain data-protection contract](https://support.apple.com/guide/security/keychain-data-protection-secb0694df1a/web)
  excludes the selected `kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly` class
  from backups, synchronization and escrow, and makes its items unusable on
  passcode removal/reset. That supports the adapter's restore-policy choice;
  it does not establish durability of an acknowledged anchor update. Apple's
  [disk-write guidance](https://developer.apple.com/documentation/xcode/reducing-disk-writes)
  also describes `F_FULLFSYNC` as best effort under sudden power loss. Neither
  API acknowledgement closes the physical refinement required by KR1.

## External dependencies and owner decisions

The frozen-source window is required for the shared candidate rebuild. Source
inspection, implementation and component regressions can continue meanwhile.
Before the first signed live Taira operation, prepare the exact operation and
obtain the owner's approval under the repository's Taira skill; keep signing
inputs runtime-only. Minamoto remains read-only.

Physical authentication, transport contact, power-loss and supported restoration
steps require the actual specified devices and owner action. A different device
set, changed envelope/performance requirement, or replacement for an unavailable
iOS primitive requires an explicit design decision. New external crates, commits
and the proposed dependency-budget baseline also require the stated owner
decision. Do not request these decisions before the concrete work is reviewable.

The [device checklist](kagemusha_evidence_gate.md#6-complete-device-exchanges)
records the selected models and current availability observations. Capture
actual hardware identity before declaring the device population; do not transfer
captures between models. The four-validator monetary harness requires the maintained
controller, actual issuer configuration and a catalog built from that campaign's
actual emitted genesis; starting its ignored test alone cannot complete the campaign.

## KR1 Payment publication contract

The stock-phone provider refuses new Send under both current anchor policies.
After resolving existing requests, the state owner refuses fresh Send before
financial review, speculative proof, durable preparation or capsule publication.
Resume rechecks the complete Selected marker after reading the frozen original,
including its operation and sequence. Source changes require a fresh observation.
A Selected Send remains pending through restart, even with a staged completion.
It cannot be refunded, re-signed, or promoted to Released. Reopening a Released
Send does not authorize Payment delivery through operation retry, request retry,
native peer export or Spartan completion lookup. A missing publication premise
leaves private history in place for reconciliation, Archive and outstanding
claims. The host unit-test model can explicitly assume irreversible succession.
There is no corresponding production callback, runtime option or simulator grant.

Opening Send requires a persistent non-replayable commitment covering the
installation, scheme, wallet, key identity, slot, selected generation,
predecessor, successor, operation and capsule digest. Before the first byte of
a Payment can leave, every supported restoration of an older head must either
detect that commitment and refuse the head, or permanently lose use of the
same payment key. A call returning success, a matching read, backup exclusion,
and two independent writes do not supply this contract. Keep KR1 and KR3 open.
Diagnostic history containing Send or ArchiveSent, a fee claim containing a
Payment and CloseLoads with a signed Send package also require that authority.
Refusal precedes selecting a new CloseLoads plan and covers previously selected
ones. Spartan CreditStatus from a later Send also carries the signed statement
and proof. Only Receive-based evidence remains available on these providers.
Private receipt reconciliation checks the exact retained completion without
publishing it. A Spartan ArchiveSent recovery witness includes the original
Send completion. Rust preparation and resume expose only an opaque review,
its display fields and identity. The runtime keeps the frozen witness private. The owner retains unpaid claims, permits proof of final payout
and preserves native conversion of an already held claim frame. Managed
credit-ID lookup still requires a private export. Setup selector 60 lets a
holder supply an already held Payment, its completed Request and the historical
beneficiary to a wallet of that scheme with at least one released head. An
unrelated later Pending operation does not block conversion of caller-held
originals (selectors 21, 22, 26 and 60). The provider still reconciles its
authenticated incarnation. No private claim or snapshot is read. A pending
Bootstrap cannot admit these conversions. Native returns the canonical
ledger claim only after the existing binding checks. This supplies no fee
index, signature or settlement verdict.

During a later Pending operation the wallet can reconstruct a prior completed
Unload from its exact retained request, enrollment account and charge originals.
Setup selectors 33 and 37 can return a previously certified Unload or Activate
outcome for the exact signed wire. Activate requires a retained attempt and
reports the family's winning confirmation if one exists. A rejection applies
only to its own attempt. No unresolved read returns Awaiting while Pending.
These reads do not accept new attempts or ingest finality. They check the
inherited checkpoint, indexed sequence and predecessor capsule, then recheck
the checkpoint and complete Pending marker before reporting a result, including
an invalid request, a conflict or a proof rejection. Pending and unfinished
local reads retain their original errors.
While a later successor is Pending, setup selector 19 can replay only a signed
non-Send CloseLoads original under its existing request ID in the inherited
checkpoint. Native checks the source, credential, proofs and signed bytes,
then rechecks the checkpoint and pending marker. The lookup neither resumes
the selected operation nor creates or signs a plan. A private-only fee claim or closure that depends on disclosing
a Send needs a governed resolution or qualified custody. Earlier installations and restoration of older heads still
require separate redemption and retirement review.
