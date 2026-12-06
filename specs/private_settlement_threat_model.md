# Atomic Private Settlement V1 Threat Model

## Status and scope

This document models the first-release `AtomicPrivateSettlementV1` path. It is
implementation-coupled security evidence, not an independent review. The
path is a compiled first-release capability with no node enable flag or service
activation/notice schedule. Native profile, committed-policy and independent
pool-policy checks remain mandatory. Production qualification remains open
until the cryptographic, fault, leakage, performance, build, and external audit
evidence in `specs/private_settlement.md` has passed.

The model covers:

- the public and principal-authenticated Torii routes in
  `crates/iroha_torii_shared/src/route_catalog/private_settlement.rs`;
- the restricted encrypted sidecar store in
  `crates/iroha_core/src/private_settlement/sidecar_store.rs`;
- capsule encryption in
  `crates/iroha_core_privacy/src/privacy_engines/atomic_private_settlement/audit.rs`
  and auditor approval in `crates/iroha_core/src/private_settlement/auditor.rs`;
- four-validator availability, Prepare, and Commit certification in
  `crates/iroha_core/src/private_settlement/{availability,phase,protocol}.rs`;
- proof verification and fixed-shape note transitions in
  `crates/iroha_core_privacy/src/privacy_engines/atomic_private_settlement/`;
- the atomic carrier and WSV transition in
  `crates/iroha_core/src/private_settlement/{carrier,global_state}.rs` and
  `crates/iroha_core/src/state.rs`.

Client endpoint security, operating-system hardening, signing and decryption
custody-provider behavior, and legal sufficiency of regulator access are
deployment concerns, but their failure modes are considered where they cross
the protocol boundary. Every provider must meet the same qualification contract.

## Conservative deployment assumptions

Unless an operator establishes stronger controls, assume all Torii routes are
internet reachable; capsule plaintext is regulated, high-sensitivity financial
data; auditor signing and decryption keys are held by independently controlled,
authenticated custody providers that do not persist plaintext private key
material in configuration, repository files, or logs; and validator consensus
keys are never reused as auditor keys. Provider implementation details remain
deployment-owned. The protocol rejects identical signing,
encryption, and consensus keys even when an auditor is also a committee
validator.

The security argument assumes:

- standard cryptographic assumptions hold for SHA-2, Ed25519, X25519,
  ML-KEM-768, XChaCha20-Poly1305, and the pinned IVM private-note STARK profile;
- every participating dataspace has an exact four-validator authority with at
  most one unavailable or Byzantine validator;
- a policy-satisfying set of auditors is available and validates plaintext
  independently before signing;
- global consensus finality and mandatory signed RS16 DA/RBC behave according
  to their existing Iroha 3 assumptions;
- clients generate witnesses locally, verify public bindings, and do not send
  spending secrets to Torii, Python, committee validators, or auditors;
- operator clocks are irrelevant to safety: expiry and policy validity use
  authoritative block heights.

Loss of auditor availability stops liveness but must not weaken privacy or
atomic safety. Compromise of a threshold of authorized auditors reveals the
capsules they can decrypt and may authorize policy-invalid plaintext if they
collude, but it must not let them forge committee QCs, create valid ZK proofs,
or obtain note spending secrets.

## Assets and security objectives

| Asset | Objective |
|---|---|
| Account, asset, amount, memo, business result, note openings, and view data | Confidential to the governed local auditors; absent from public state, ordinary-validator views, errors, logs, events, and telemetry |
| Spending authorities and prover witness | Never included in audit capsules or network payloads; zeroized at terminal wallet boundaries |
| Pool roots, nullifiers, commitments, encrypted outputs, receipts, and replay markers | All-leg atomic integrity and deterministic replay protection |
| Audit policy, key epoch, approval threshold, and authority roster | Governance integrity, exact-context binding, and fail-closed rotation |
| Encrypted sidecars and staged deltas | Durable availability through expiry/finality; access limited to exact principals |
| Auditor, availability, phase, and consensus private keys | Purpose separation and confidentiality/integrity appropriate to each role |
| Consensus and coordinator liveness | Progress with one unavailable validator per exact four-member committee and sufficient auditors/global quorum |

## Trust boundaries and data flow

```text
client wallet
  | encrypted capsule + proof + opaque fixed-shape delta
  v
restricted Torii/DA ---- committee validator (proof only)
  |                              |
  | capsule                      | 3-of-4 Prepare/Commit votes
  v                              v
authorized local auditor    complete-bundle coordinator
  | approval                     |
  +------------------------------+
                                 v
                     sponsor-signed global carrier
                                 |
                                 v
                   one atomic StateTransaction / receipt
```

The public boundary intentionally exposes network and bundle identifiers,
ordered dataspace routes and participant count, authority/expiry/finality
heights, opaque pool identifiers, roots, nullifiers, commitments, ciphertexts,
availability and proof digests, key epochs, QCs, sponsor, public fee intent, and
terminal status. It does not promise to hide timing, traffic volume, stable-pool
activity, participant count, or the fact that a named dataspace participated.

## Attacker model

In scope are unauthenticated remote clients, authenticated malicious clients,
one Byzantine validator in each exact four-member committee, unavailable or
restarting nodes, malicious relayers/sponsors, compromised non-threshold
auditors, storage readers, packet observers, and parties able to delay, replay,
drop, reorder, or substitute network messages. Also in scope are crash and disk
faults at every documented persistence boundary.

No attacker is assumed able to break the cryptographic primitives, control two
validators in an exact four-member committee, compromise a policy-satisfying
auditor threshold while also violating the auditor trust assumption, or violate
global-consensus safety. Those are explicit assumption failures and require
governance suspension, key rotation, incident response, and potentially
capsule rewrapping.

## Principal threats and controls

| ID | Threat and impact | Existing or required control | Residual risk / release evidence |
|---|---|---|---|
| APS-T01 | A public caller fetches proof or capsule material. | Canonical account signatures protect uploads/status; identity-bound signatures authorize exact committee members and governed auditors; the capsule read is a signed read-only `POST` whose strict body carries the complete access policy. Core treats that body as evidence, resolves historical and current policy revisions from one committed `StateView`, reads exactly one content-addressed sidecar, rejects consensus-key reuse, and maps the current signing key to a stable historical auditor identity and wrapped DEK. Denied, missing, and retention-expired reads return the same unavailable class; restricted responses use `no-store`. | Traffic observers still learn endpoint timing and response sizes. Denial, policy-substitution, stable-identity, and packet-capture tests are release gates. |
| APS-T02 | A capsule, wrapped DEK, policy, route, bundle, leg, historical authority, or key epoch is substituted. | XChaCha20-Poly1305 authenticates the padded plaintext, whose padding is all zero and is checked on open, so each plaintext has one valid frame per class; X25519/ML-KEM-768 wraps the random DEK independently to each governed auditor. Capsule AAD binds the exact authority digest and `authority_context_height` with every settlement context field; wrap AAD includes that complete capsule AAD plus the exact auditor, recipient hybrid key, and KEM ciphertext. Approval signatures use their own domain and bind the full route with lane incarnation, the statement/proof/capsule/delta/policy digests, the authority digest and `authority_context_height`, and expiry. | Cryptographic implementation and AAD completeness require independent review and adversarial vectors. |
| APS-T03 | A validator, sponsor, or ordinary status caller learns plaintext or local audit progress from its protocol view. | Committee APIs return proof plus opaque delta, never capsule plaintext; ordinary leg status omits approval counts and the governed threshold; the carrier contains only the public allowlist; proof statements use salted asset bindings and fixed ciphertext shape. | Stable pool, route, roots, timing, participant count, and single-asset dataspace inference remain public/linkable. Differential leakage results must report this honestly. |
| APS-T04 | Dummy activity or unused fixed slots leak cardinality, prevent successive spends, or permit value creation. | Exactly two input and three output slots are encoded. Positive inputs require membership; zero inputs are virtual dummies with the same hash/path topology. Activity is fixed by the private value, and a bundle/leg/slot/domain-bound memo gives each virtual dummy a fresh commitment and nullifier. The relation enforces balance and forbids the directional public-balance bridge. | AIR, activity, nullifier, and three-output constraints require independent cryptographic review plus positive/negative proof tests. A wallet regression exercises two successive frontier appends without a second bootstrap. |
| APS-T05 | One leg commits without every other leg. | All Prepare QCs precede one sponsor-authorized complete-barrier control carrier. Commit voters require that exact barrier and all of its opaque resource rows in replicated WSV before signing; every Commit QC binds the normalized complete bundle digest containing every certified statement and authority index. Commit QCs do not mutate WSV; one global `StateTransaction` validates every leg and the exact lock set before infallible financial writes and lock removal. | Global-consensus safety is inherited. Byte-identical failure tests, TLC models, crash cuts, and real-process visibility assertions are mandatory. |
| APS-T06 | A stale root, duplicate nullifier/output, old epoch, cross-route alias, or replayed bundle is accepted. | Committee-local staging durably reserves pool heads by `(route, pool_id, epoch, root)`, nullifiers by `(route, pool_id, nullifier)`, and outputs by `(route, pool_id, commitment)`. The complete Prepare registration independently installs consensus-replicated opaque pool-head/nullifier/output/recipient locks, rejects conflicts against active locks and finalized state, and is idempotent only for the exact barrier. Finalization rechecks current WSV roots, epochs, governance, unique exact-route state keys, prior receipts, abort markers, and the exact registered lock set. | Restart/finality reconciliation must rebuild both lock layers and release only exact terminal/expired reservations; disk corruption must fail closed. |
| APS-T07 | A caller-selected, stale, forged, or malformed roster/quorum bypasses a committee. | At `authority_context_height`, every node resolves the exact ordered lane/dataspace roster and active incarnation from consensus state, requires the resolved authority height to match, enforces exactly four validators with `f = 1`, and verifies their BLS proofs of possession. Certificates require exactly three distinct canonical signers over purpose-separated bodies. | Safety assumes at most one Byzantine validator per state-anchored committee. Historical-roster, withheld, delayed, reordered, and healed-vote controls remain release evidence. |
| APS-T08 | An auditor signs plaintext that misstates the proved input notes or violates local policy. | The AIR computes the required public `audit_input_commitment` from both exact ordered note openings, including value, authority digest, rho, blinding, and memo. The auditor decrypts locally, recomputes that binding and canonical activity from the capsule, checks all other commitments and policy/key validity, and signs a purpose-separated approval under the `audit-approval-signature:v1` domain, which no availability, phase-vote or payer signature shares; at Prepare each participating committee validator revalidates the approval threshold against the full leg payload. The global receipt carries the leg's delta and phase certificates, not its approvals. Payer signatures and a self-consistent capsule alone cannot replace this input binding. | A policy-threshold compromise defeats content-policy assurance and capsule confidentiality for that policy. Separate organizations and independently qualified custody controls are recommended. |
| APS-T09 | Policy/key rotation makes retained capsules undecryptable, invalidates historical receipts, lets a newly added auditor inherit old ciphertext, or lets stale in-flight approvals cross the boundary. | `RotatePrivateSettlementPoolPolicyV1` requires privacy-governance authority, the exact predecessor digest, immutable route/pool/asset binding, the next revision, a newer key epoch, and activation at its inclusion height. It preserves the pool frontier/replay sets and a gap-free public revision lineage, rejects a same-height receipt for the exact route/pool, keeps pre-rotation finalized receipts restart-valid as historical evidence while rejecting exact replay without mutation, and makes old-policy in-flight bundles fail closed. A successor-policy read requires the same stable auditor identity in the historical policy and wrapped-DEK set; approval submission still requires the historical policy itself. The software retained-key provider selects the exact governed historical key instead of trial decrypting. | Operators must retain retired decryption keys or govern and test capsule rewrapping through the retention period. Qualified custody and rewrapping evidence remain deployment-controlled release gates. |
| APS-T10 | A malicious sponsor changes the public fee or reimbursement terms, or gets reimbursed on failure. | The manifest and proof bind the exact public fee intent, sponsor, reimbursement commitment, and designated reimbursement leg; the third output is created only in the atomic global transition. | Public fee and sponsor identity are intentionally visible. Fee-quote freshness and operational sponsorship availability affect liveness. |
| APS-T11 | Oversized proofs, capsules, auditor rosters, participant lists, or carrier records exhaust CPU, memory, disk, or network, or a policy weakens the governed auditor floor. | Configuration and hard protocol bounds cap 2–255 legs, proofs, the whole canonical capsule (AAD, ciphertext, framing, and every wrapped-DEK row), the complete canonical sponsor-signed carrier transaction, padding classes, retention, file count, and total sidecar bytes. Coordinator/WSV preflight includes registered instruction framing; Torii and the core one-shot binding include authority, metadata, fee intent, and signature. Configuration proves each padding class can fit the conservative complete envelope for the governed minimum approval count; admission rejects an actual canonical capsule over the byte limit or a policy threshold below `default_min_auditor_approvals`. Canonical-account authentication reads at most 12 MiB of a settlement body (0 bytes for authenticated `GET`s) before buffering it and answers 413 above that. The identity-bound signature middleware reads at most 12 MiB of an auditor `POST` body and 0 bytes of the committee-proof and test-network `GET`s, never more than the operator-wide `max_body_bytes`, before any signature work, and answers 413 `operator_signature_body_too_large` above that. Proof and roster cryptography, signing, sidecar reads and writes, proof-sized response encoding, and the committed-state request policy of the share, upload, vote and certificate routes run on the blocking pool. Each such job first takes a permit from one of three node-local pools (canonical-account, identity-bound, and unauthenticated bundle-status and receipt routes), each of `max_inflight_requests` permits, and one account holds at most `max_inflight_requests_per_account`. A job without a permit is shed with 503 `private_settlement_overloaded` or 429 `private_settlement_account_busy` and `Retry-After: 1`; no request waits for a permit. A native proof verifier that stops on a local resource limit, on the share or the Prepare-vote route, answers the same 503 `private_settlement_overloaded` with `Retry-After: 1`, and one that stops on a local invariant or profile fault answers 503 `private_settlement_service_unavailable`; no verdict is stored for either stop, and the Prepare-vote route then signs no vote and stages nothing. Other errors returned by the Prepare signer, including sidecar read or staging failures, return 400 `private_settlement_phase_rejected`. Earlier HTTP gates and worker failures retain their own responses. A committee-proof read refuses a key outside the leg committee from the in-memory index before it reads a record. | The in-flight bounds cap concurrent admitted jobs, not request or connection rates: Internet-facing deployments still need connection and rate quotas. Work before a permit is outside these pools: transport, signature verification, JSON decoding of the bounded body, the committed-height sample, the active-configuration check of the authenticated read routes, and handler checks that need no committed-state policy. The three pools share Tokio's blocking pool and the sidecar store mutex, so one class can delay the others' store access without taking their permits: a public status poll for a known bundle reads that bundle's local records under the mutex. Carrier submission classifies and sizes the carrier before ordinary transaction ingress, outside these pools. Many sponsor accounts can share the canonical-account pool, and each fresh signed retry costs a signature verification; there is no per-principal rate limit or Prepare vote memo: no verdict is stored for a verifier stop, and a later admissible request that reaches the verifier can run it again. Larger auditor rosters consume capsule budget. N=255 codec/wire-size tests and N=2/3/4/8/16 resource measurements are release gates. |
| APS-T12 | Crash/restart loses a staged delta, emits a QC before durability, permits Commit before global registration, or leaves locks forever. | Sidecars use owner-only directories/files, create-new temp files, canonical decode/re-encode checks, fsync-before-rename, directory fsync, a single-writer lease, and an independent local inventory. Restart refuses a missing obligated record. Prepare QCs are issued only after local durability. The sponsor waits for the exact registration transaction's global state-resolved `Applied` status before Commit fanout; every Commit voter rechecks the exact replicated lock. Finalization/abort removes the full registered set atomically and deterministic block-start expiry sweeps stale sets. | Every persistence cut, including global lock registration, global receipt publication, and startup reconciliation, must be tested on real processes; this revision does not yet meet that. Persistence-cut, abort and expiry evidence at this revision is below the real network: sidecar-store in-process I/O cuts, including the abort and height-expiry terminal writes, and refusal of a missing obligated record (`sidecar_store/crash_tests.rs`, `missing_prepared_record_refuses_restart`); coordinator crashes inside Prepare against simulated committees (`operation/tests/crash_recovery.rs`); abort and block-start expiry on an in-memory State (`global_state.rs`, `global_state/tests/`); and the TLA+ models in `formal/private_settlement/`. On real processes, `atomic_private_settlement_real_process_fault_harness` runs thirteen trials: nine authenticated Torii route-loss trials, three route holds released by `Pass`, and one restart trial that stops with SIGTERM and restarts one validator per committee and one global validator and kills and recovers the coordinator child. The real-process leakage harness injects no fault; it scans non-packet sources of one N=3 run and neither captures packets nor compares variants. No test crashes a real node at a persistence boundary, loses or corrupts its storage, aborts after partial Prepare, or reaches expiry on a real network; [Real-process fault evidence at this revision](private_settlement.md#real-process-fault-evidence-at-this-revision) lists every gap and carries the `TODO:` for these trials. Erasing the Kura root for resync erases the inventory and records together. A whole-store rollback to an internally consistent copy or a single leg restored to an earlier valid phase with the same payload digest can also escape detection. After `Corrupt` or a known erasure or rollback, preserve the files and withhold availability and Prepare signing until independently authenticated current committee evidence accounts for every outstanding leg and its latest phase and reservations and the repaired store passes startup, or all possible obligations have verifiably terminated or expired at a finalized height. Preserve restricted material through its retention height. A populated pre-inventory store refuses startup. Drain it under its existing software and satisfy retention before provisioning fresh custody. Storage media/fsync honesty remains an operator assumption. |
| APS-T13 | Logs, metrics, errors, snapshots, Kura artifacts, or SDK exceptions reveal canaries. | Public DTOs are redacted; error codes are stable and non-oracular. The one-shot driver runs fault and single-variant leakage jobs and owns the loopback packet capture. Benchmark jobs use a retained session; the leakage audit compares variants: it scans multiple encodings and compares public shapes and capture-derived traffic counts of two single-variant runs in which only secrets change. The release tooling retains and independently replays the unfiltered pcap, exact restricted source bytes, and all-peer atomicity observations instead of trusting digest projections. | Allocation dumps, host compromise, and privileged debugger access are outside protocol confidentiality. Release evidence must include sanitized captures and a documented allowlist. |
| APS-T14 | An incorrect compiled proof profile, insufficient fixed slot limits, or invalid protocol/pool policy reaches admission. | Torii and WSV admission independently require the exact native compiled IVM private-note profile, adequate fixed slot limits and permitted V1 policy. Independent pool-policy governance notice remains required; no node enable flag or service activation schedule supplies authority. | Compromised software, governance or keys can violate the intended trust assumptions. Reproducible build, SBOM, signed baseline, and independent audit evidence remain qualification obligations. |
| APS-T15 | A malicious client or Python integration exfiltrates the witness. | The Rust wallet owns witness bytes in an owner-only one-shot bundle; Python receives only an opaque handle and public result; terminal success or failure consumes and zeroizes secret material. | Host-process compromise can inspect memory. Wallet APIs must document the boundary and avoid debug/serialization traits for secret types. |
| APS-T16 | A coordinator crashes after a committee durably records a Prepare or Commit QC but before the sponsor receives it, then reconstructs a different valid 3-of-4 signer set. | The prepared-bundle digest commits to every signed body and authority index but normalizes quorum-equivalent signer bitmaps and aggregate signatures. The collector queries all four roster endpoints and takes their replies in roster order. A strict read requires three bound replies. It cryptographically validates returned certificates and bundle bindings and canonically selects an equivalent QC. A completed leg can return without redistribution; otherwise the QC is fanned out again and re-queried for the same durable certified body. Equivalent replay after `CommitCertified` is write-free and cannot regress lifecycle. For a staged member whose Prepare QC handoff was lost, the coordinator attempts a repair before Commit voting from the live registered barrier once that member's valid recovery read reports no Prepare QC. The repair is best effort: the member may return no usable read or refuse the write, and a successful write restores only that prerequisite of its Commit vote, subject to every other check and only while the registration stays live. Past the Prepare deadline and until the Commit deadline, Torii accepts only a Prepare QC with the same certified body and authority catalog index as that leg's registered certificate at the authenticated height, from any genuine signer subset or valid encoding, and the store still requires the member's own staged record, the expected body, a valid aggregate signature, a height at most the expiry and no conflicting certificate; the repair creates no vote. | Concurrent coordinators can choose different certificate encodings, but those encodings certify the same body and produce the same Commit digest. The finalized receipt retains the exact QCs presented in its carrier, while the Commit signature proves the certified statement rather than unique historical signer-subset provenance; deployments needing that provenance must retain the authenticated coordinator transcript. Real-process crash/partition tests must still prove convergence, receipt validity, and no partial visibility with one unavailable or Byzantine validator. |
| APS-T17 | Reusing an output recipient/view key links otherwise private notes across legs or later bundles. | Public statement and delta validation require three distinct non-zero recipient identifiers; the all-leg Prepare barrier and final receipt reject reuse across legs. Committee Prepare checks the globally derived recipient index, and global planning checks it again before any write. Finalization inserts all three recipients atomically into a permanent index; restart deterministically rebuilds that index from canonical encrypted outputs and rejects duplicates or index drift. | A malicious client can still publish linkable rejected material or reuse a key outside this protocol. V1 does not claim to hide network-level pre-publication behavior; wallet guidance, denial tests, and leakage reporting must state that limit. |
| APS-T18 | Snapshot rollback, malformed schema, or corruption silently drops private-settlement replay or active Prepare-lock state. | Snapshots require the exact current `World` schema, including all eight canonical settlement maps; missing, reordered, renamed, additional, or retired fields are rejected. Populated roots, nullifiers, outputs, replicated staged locks, receipts, and terminal markers remain committed. The snapshot-skipped recipient index is reconstructed from canonical outputs and cross-checked during decoding. These schema checks do not grant a signed World export execution authority: positive-height startup requires replay from the original signed genesis and every native certified block. | Operators must retain complete certified Kura replay history and the original signed genesis; a signed snapshot export does not replace that evidence. |
| APS-T19 | A sponsor, or many sponsors, upload restricted material that no settlement will use, to exhaust sidecar disk or record capacity, starve other sponsors, pin storage indefinitely, or crowd out material that a certificate depends on. | Custody starts only at the availability-share route, which accepts only provisional material. Before native proof verification, Torii checks that the current committed World entitles the leg (no committed receipt or abort for the bundle, pool governance and restricted policy digest, route/pool/asset binding, pool retirement after expiry, the current pool head, unspent nullifiers, fresh outputs and recipients, and the successor frontier), and repeats that check on a fresh committed view as the last step before the durable write. The store precheck then passes an exact durable retry without a reservation, refuses other material for the same digest or bundle leg (409) and a digest or leg another request is admitting (503 with `Retry-After: 1`), and otherwise checks capacity for the exact canonical record and reserves it until the write takes the reservation over. Every upload, exact durable retries included, then needs a successful native verification of its exact verifier input or the store's remembered positive verdict for it: a record on disk proves its bytes, not that its proof verified. The store bounds that work per exact verifier input (canonical intent, statement and proof bytes, genesis hash and authoritative height): at most one verification of an input runs concurrently. A remembered verdict is looked up first and decides at once, passing or refusing the upload, even while every verification slot is busy; only an input with no remembered verdict meets the running limit, and it is refused with 503 `private_settlement_admission_pending` and `Retry-After: 1` while the same input is being verified or while `sidecar_max_records` verifications run. Definitive verdicts are remembered in memory only, at most `sidecar_max_records` of them with the oldest forgotten first, never derived from a record or persisted. A retry after a resource limit or invariant fault, after its verdict was forgotten, after a restart or at a new height is eligible for a fresh verification if it passes the earlier checks and finds a free slot. A proof that does not verify is refused with 400; a verifier resource limit, a failed allocation while it checks an opened proof row included, answers the retryable 503 `private_settlement_overloaded` and an invariant or profile fault 503 `private_settlement_service_unavailable`, and neither is remembered. Only a successful verification mints the verified upload that the write consumes; it owns the exact material, borrows the admitting store and holds that admission's reservation, and the write repeats the checks under the store lock and takes over only that reservation, by digest and ticket. Capacity is a per-sponsor quota on unbound records and bytes (`sidecar_max_unbound_records_per_sponsor`, `sidecar_max_unbound_bytes_per_sponsor`), a record count and a byte total that reserves 1 MiB per live record for later growth. A new record is at most 11 MiB. Promotion, approvals, certificates and terminal evidence are never evicted, and never refused for the configured count or total. On a retained record, only a persisted Prepare certificate or the committed finalization ends its sponsor charge, the latter as a `Finalized` lifecycle or a release marker; a local vote or an Abort does not. Pruning ends the charge by removing the record. A record is unbound exactly while it has no persisted Prepare certificate, is not `Finalized` and carries no release marker, whatever its other lifecycle. A provisional record kept by a signer that missed promotion, or a record still `Collecting`, is released by the committed receipt that binds its exact material, through a durable accounting-only marker in the record; its bytes stay until pruning removes it. Promotion and restart keep the marker, and a certified record promoted under another valid availability certificate for the same body is released by a verified receipt that finalized the same payload. A provisional record that a verified receipt does not bind is set aside in memory, so later pages skip it and a repeated observation reads nothing. The signed retention height must equal expiry plus the committed `sidecar_retention_blocks`, and expiry is at most `max_expiry_blocks` after the authority-context height. Every record keeps its signed retention: reconciliation moves unresolved nonterminal records to `Expired` after expiry and releases their staged reservations, and terminal and provisional records become eligible for pruning only once the observed authoritative height exceeds their signed retention height; a certified record must also be terminal. A successful post-page prune removes every record already eligible at that page's sampled height. Neither the signed height nor the first page after it guarantees deletion: a certified record past retention can still be nonterminal until its own page is reconciled, and a failed disk operation interrupts the scan and stops the fail-closed worker. A single committed terminal row for another final manifest of the same bundle is set aside, so it cannot stop reconciliation; a receipt and an abort for one bundle together are refused as a conflict, whichever manifests they name. A snapshot taken before an authorized writer advanced a record from a newer committed view is reported as a stale observation that writes nothing; the worker rereads that bundle's rows from a new view, so an ordinary block between snapshot and reconciliation does not stop the reconciler. The store rebuilds its accounting exactly from the records on open. | Quotas are per sponsor account and per validator. A failed attempt that no Prepare certificate or committed receipt released charges its sponsor until pruning removes it. It becomes eligible once the observed height exceeds its signed retention (by default expiry plus 1,000,000 blocks) and, if certified, it is terminal; a successful post-page prune removes every record already eligible at that page's sampled height, and neither the signed height nor the first page after it guarantees deletion. So a sponsor whose unbound records fill `sidecar_max_unbound_records_per_sponsor` at one validator cannot store new material there until one is pruned or released (an exact retry of durable material is not refused for capacity); releasing the charge at expiry would let one sponsor fill the store over successive expiry windows. Each entitled upload needs a valid proof against the current pool head with unspent nullifiers and fresh outputs, but nothing is reserved globally before Prepare, so many sponsor accounts can upload conflicting legs and fill the global capacity until retention; global refusal then blocks new custody. It undoes no settlement already admitted, but it can delay a bundle already started that still needs new custody at that validator. Admission accepts a proof of the settlement relation, which balances inputs against outputs and accepts an all-padding zero-value leg, so proof acceptance shows a relation-valid, unspent transition from the current head, not a funded input or note ownership. Custody is therefore available to any registered account that passes the structural sponsor check, within its per-validator quota: at the defaults (`sidecar_max_records` 256, `sidecar_max_total_bytes` 3 GiB, 32 unbound records per sponsor, new records at most 11 MiB plus a 1 MiB growth reserve) eight sponsor accounts can fill one validator's empty store with zero-value legs until each record's retention, at most `max_expiry_blocks` (7,200) plus `sidecar_retention_blocks` (1,000,000) blocks after its authority context. Eight is not a minimum: retained records that no longer charge a quota still occupy the store, so fewer accounts can fill a store that holds them. The SDK sends at most one concurrent request per active leg and member in a fan-out pass (a certificate handoff can skip a member that did not respond); this is a concurrency bound, and recovery, votes, certificate handoff and admission retries are separate sends that can contact the same member again. An on-chain sponsor permission is an owner decision recorded outside this model. TODO: retained provisional custody is not readable by committee or auditor routes, and historical reads require the current configuration to be active (see "Restricted confidential availability" in the spec). Entitlement is checked at the current head, so a later conflicting finalization leaves a stored leg unusable while it waits for retention. A receipt or abort that commits after the write's fresh view and before the signature is not seen, because committed state is read without ordering against block commit; such a share is unusable and its record stays charged to its sponsor until pruning removes it, unless a committed receipt that binds its exact material releases the charge earlier; an abort alone does not. A provisional record's set-aside mark is not persisted, so each restart verifies the deciding receipt once more per record. The 1 MiB growth reserve was sized by inspecting the later additions for small approval sets, not by a bound or a measurement: a record that grows by more is still accepted up to the 12 MiB readable bound and can push stored bytes over `sidecar_max_total_bytes` by the excess, and a transition past 12 MiB is refused. Operators must provision disk above `sidecar_max_total_bytes` for file replacement, staging and the inventory. Open decodes every record into memory before it reconciles interrupted promotions, so restart memory grows with the store. Quota-isolation, retention-reclamation, certified-retention, pre-verification refusal, overload and restart-accounting tests are release gates. |

## Privacy statement and residual leakage

Content confidentiality is a protocol objective. APZ1 randomizes adjacent
quotient blocks under the committed profile. The private-note proof profile
gives the fixed-position evaluation argument and the outstanding obligations
for adaptive Fiat–Shamir challenges and unsalted Merkle frontiers. Production
proof confidentiality remains unqualified. The related IVM private-note
(IPS1) and PQ-MASP (PQS1) profiles still open adjacent quotient blocks without
independent boundary masks. This confidentiality finding remains open for both
(see [ZK-AUDIT-37](zk_cryptographic_audit.md#zk-audit-37-atomic-private-settlement-disclosed-adjacent-quotient-blocks)).
Relationship anonymity and traffic-flow
confidentiality are outside the protocol objective. A public observer can correlate stable opaque pool
identifiers and successive roots, see which dataspaces participate, count legs,
observe sponsor and fee data, and measure phase/finality timing. If a dataspace
hosts only one CBDC, its opaque pool activity can support asset inference even
though no literal asset identifier appears. Network-level padding does not hide
the number of protocol phases or participants unless a deployment adds an
independent cover-traffic layer, which V1 does not claim.

Auditors see exact parties, asset, amount, memo, policy references, view data,
and note openings for their local leg. They do not receive spending secrets or
other dataspaces' capsules merely by participating. Ordinary validators can
verify the proof, approvals, current root, fixed nullifier/output shape, expiry,
and durable availability while remaining unable to decrypt the capsule.

## Incident and governance response

- Suspected proof-profile or state-machine defect: stop affected local signing
  and admission processes, preserve incident evidence, and coordinate recovery
  with a corrected release. There is no generic protocol-suspension or node
  enable switch. Do not reinterpret existing receipts or accept a transparent
  fallback for private bundles.
- Auditor signing-key compromise: retire the key epoch, raise or replace the
  policy threshold through the governed rotation instruction, reject stale
  approvals and old-policy in-flight bundles, and audit approvals issued during
  the exposure window. Do not place a same-pool finalization at the rotation's
  activation height.
- Auditor decryption-key compromise: treat all capsules wrapped to that key as
  exposed, rotate/retire the key, rewrap retained capsules where policy permits,
  and preserve evidence required by the retention regime.
- Validator/phase-key compromise: replace the committee incarnation through
  governance; old-roster votes cannot be mixed with the new authority.
- Sidecar corruption or ambiguous finality: fail closed, reconstruct from
  authenticated restricted DA and immutable WSV receipts, and never release a
  nonterminal reservation merely because a local file is missing.

## Required closure evidence

This threat model is closed for release only when all of the following are
archived against the exact commit and manifest hashes:

1. independent review of the AIR, dummy selectors, asset/capsule bindings,
   reimbursement relation, cryptography, and cross-dataspace state machine;
2. focused and workspace tests, strict clippy/format, ten randomized seeds,
   two-hour soak, serial privacy-release checks, reproducible build, and SBOM;
3. real four-validator-per-dataspace fault matrices for N=2,3,4,8,16 with
   mandatory DA/RBC, one-validator restarts, authenticated loss/partition
   controls, all persistence cuts, and continuous no-partial-visibility checks
   (this revision does not yet meet this item: its real-process harness runs
   no persistence-cut, abort or expiry trial);
4. canary and differential leakage analysis across Torii, restricted/public
   P2P, block wire, Kura/merge, snapshots, queries, events, logs, and telemetry;
5. latency/resource distributions and transparent-AMX controls on pinned
   hardware, with raw CSV/JSON, configurations, captures, plots, limitations,
   and signed baselines in a DOI-backed artifact.
