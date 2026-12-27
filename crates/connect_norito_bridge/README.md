# Native SDK bridge

`connect_norito_bridge` exposes the current ABI-34 C and JNI bridge to the SDKs.
The ordinary Rust target emits `cdylib`, `staticlib`, and `rlib` outputs; Rust
consumers and tests retain the `rlib` interface.

JNI entrypoints use `jni` 0.22's FFI-safe `EnvUnowned` and borrow `Env` only
inside the native-call scope. Pending Java exceptions retain their original cause;
unexpected Rust panics become Java runtime exceptions. Rust worker upcalls retain
only a global Java object, use a bounded local frame, and detach their scoped
thread attachment before returning to background work.

Detached scaffold inspection exposes a single `SetAssetFiLinkV1` as
`asset_fi_link_set`, retaining all twelve instruction fields. The reference
digest is raw 32-byte lowercase hex, without typed-Hash parity or normalization;
all four revisions retain the complete u64 range and controller remains an
explicit canonical address or null. FI attestations and mixed or Batch
executables are not admitted as owner FI-link consent. Swift
and Kotlin expose a distinct typed case. Applications must still compare the
complete instruction and envelope with their independently admitted wallet,
FI, UID/controller and fee context before permitting an owner signature.

A single direct `TransferToLinkedFiV1` has a separate `asset_fi_link_transfer`
inspection with exactly five signed fields: `asset_definition_id`, `account_id`,
`amount`, `expected_link_revision` and `expected_policy_revision`. Swift and
Kotlin preserve the decimal amount as text and both complete u64 revisions.
This inspection contains no FI destination or reference evidence. Applications
must authenticate the current native relationship before signing and join the
retained original to certified historical execution before reporting completion.
The typed inspector alone does not enable defunding or waterfall execution.

The Apple owner is `scripts/build_norito_xcframework.sh`. It builds five
`staticlib` slices using the source-sealed `apple-release` Cargo profile and
whole-graph ThinLTO. Its final bridge optimization level is O1 so the ThinLTO
pass does not reapply O3 to the broad data-model modules. Dependencies retain
the release profile's crypto O3 and data-model O1 settings. The build preserves
symbols and the existing unwind behavior.

Every slice retains authenticated RustCrypto Cargo provenance, rejects duplicate
or retired PQClean archive members, and passes complete-archive C link checks.
The native host check exercises ABI identity, every ML-DSA/ML-KEM parameter set,
and tamper rejection. Static XCFramework layout, headers, exports, and authenticated ZIP
limits remain enforced by their existing owners. SwiftPM is the sole supported
Swift delivery path; qualify the packaged archive and an ordinary Release SDK
consumer. Profile selection alone is
not evidence that a candidate passes resource, SDK, or device qualification.

`connect_norito_domain_id_validate_v1` admits only exact canonical ASCII
`domain.dataspace` identities through the native pinned UTS-46 owner. Its 127-byte
input bound is checked before reading or allocating. SDK callers must retain the
provided spelling and reject missing native admission; this API does not normalize
Unicode input or provide a managed fallback.

`connect_norito_name_validate_v1` admits exact canonical UTF-8 `Name` text through
the pinned native NFC owner. It checks the 255-byte bound before reading input;
reserved separators, controls, whitespace and noncanonical NFC spellings are
rejected without normalization. C/JNI, C# and Apple artifact admission require
the symbol explicitly; ABI identity alone is insufficient.

Norito layouts are explicit arguments (`norito.md`, "Dense layout"); nothing
infers a layout from bytes, and the current layout keeps its bytes, versioned
submission wire and hashes. `connect_norito_transcode_instruction_v1` transcodes
one instruction envelope payload between its current-layout Norito frame and its
bare dense payload, keyed by wire ID: the payload must be exactly the canonical
payload of the instruction the data model registers under that ID, and an
unregistered ID returns `CONNECT_NORITO_ERR_INSTRUCTION_UNREGISTERED` so the SDK
keeps that envelope opaque. Swift, Kotlin (`NativeInstructionLayoutBridge`) and
C# use it for typed dense instruction bodies.
`connect_norito_decode_signed_transaction_json_v1` takes a layout and an
archive format (versioned for the current layout only, bare or framed) and
replaces the retired current-only `connect_norito_decode_signed_transaction_json`.
`connect_norito_sign_transaction_payload_v1` signs a bare or framed payload
through the data model's `try_sign_with_layout` after binding the expected
network; it returns no transaction identity, because a dense one exists only
after a governed activation. The `encode_*_signed_transaction` family signs the
current layout through the same path. C/JNI and C# artifact admission require the
transcoder explicitly.

KAGEMUSHA canonical wallet objects are owned by
`iroha_data_model::kagemusha::kagemusha_wallet_v1`. The bridge retains one native
runtime or admitted wallet per opaque handle.

Public mobile packages ship with no wallet application issuer. Without one, C/JNI installation
returns `ARTIFACTS_UNAVAILABLE` (-4) for well-formed requests before acquiring a
platform or creating an owner. Supplying signed originals alone cannot activate
installation. An application that needs this path must independently bind an
immutable issuer at trusted Rust startup with
`kagemusha_wallet_ffi::bind_native_wallet_issuer`. The bridge refuses rebinding.
Neither C nor JNI exposes this function. The bridge verifies the
signed `ApplicationReleaseV1`, authenticated genesis, finalized asset registration
and complete financial graph before acquiring platform custody. Neither build
environment variables nor account keys establish application trust.

Trusted Rust embedding code can open an existing credential through
`kagemusha_wallet_ffi::start_native_wallet` with independently deployed
`NativeInstallationConfigV1`, an authenticated native genesis owner, the signed
verifier pack and inventory, the exclusive Advance provider and its sole original
key source. The loader qualifies the complete 22-route graph before registering a
runtime. This handle lacks the application binding required to start enrollment.

C/JNI open begin (`connect_norito_kagemusha_wallet_open_begin_with_account_key_v1`,
JNI `openBeginWithAccountKey`) accepts only bounded credential, Enrollment
CertificateSet, AccountId and asset-scope originals and the account's 32-byte Ed25519
key. Native checks the key against the account (single-key class, curve `0x01`, canonical
key, `AccountId::new(key) == account`) before it retains or uses it, reconciles the actual
enrolled slot and returns a fresh 32-byte account challenge. Open finish
(`connect_norito_kagemusha_wallet_open_finish_with_account_key_v1`, JNI
`openFinishWithAccountKey`) takes the key begin retained, then the existing Ed25519
account signature over that challenge. A refused key or signature keeps the same pending
challenge and unadmitted custody; a repeated begin returns that same challenge.
The five account-key JNI methods (`openBeginWithAccountKey`, `openFinishWithAccountKey`,
`enrollmentWithAccountKey`, and Spartan `beginAccountWithAccountKey` and
`authorizeAccountWithAccountKey`) are exported only under their JNI long names, which
encode the parameter list (for example
`Java_..._KagemushaWalletNativeV1_openFinishWithAccountKey__J_3B_3B`): a Kotlin declaration
with other parameters fails to link with `UnsatisfiedLinkError` on its first call.
`open_cancel` abandons the challenge. Repeating finish after lost
output returns the same still-live admitted handle; closing never resurrects it. Internal registration failure
retains an initialized owner until promotion succeeds. No foreign digest, proof
verdict or replacement payment key can open a wallet.

Typed setup and lifecycle calls cover Bootstrap, the open Request, the payer companion,
durable Credited intake and guarded deferred Archive, direct time exchanges, Load, Send, Receive, policy refresh, Unload and
Retiring. Request and payer-companion setup outputs are canonical object frames; peer
transports carry `KagemushaWalletEnvelopeV1` frames. Typed native `envelope`/`original`
helpers wrap or extract Request, Payment and Credited with exact scheme/kind and full-frame
bounds; they return no monetary verdict. Direct-time cancel only discards an opaque token.
Exact retained Payment bytes and durable completion remain native responsibilities.
Exact-byte output retries, credit-status reads, Send/Unload reviews and discarded review
tokens leave local lineage folding running. A review authenticates its current source
under the wallet owner lock; execution after hardware approval takes payment priority and rechecks that source before
proving or committing. Polling an unavailable credit opening returns `FoldRequired` without
cancelling the proof that makes the value onward-spendable.
The embedding app must provision signed complete artifacts/configuration; the
unprovisioned runtime fails unavailable. Full real-wallet and physical-device
qualification remain open.

Observation selector 4 takes an empty identity and returns diagnostic UTF-8 JSON
(`iroha.kagemusha.fold-metrics.v4`) in DATA kind 12 with zero sequence/detail. Its
131,072-byte limit is specific to this selector; financial DATA limits do not change.
The open, non-closing handle is still required. The call reads only the bounded
background log, acquires no custody and does not cancel or schedule proofs. Unknown
selectors, malformed inputs and closed handles fail explicitly.

The log keeps the latest 64 `records` (fold turns) and 16 `nativeWork` entries
(Request, Bootstrap, Credited, execution, reviewed execution, speculative Send or
selected bridge fold calls).
`counts.subProofs` and `nativeWorkCount` count all entries since this owner opened.
For each oldest-first ring, total minus retained length plus one is the first
observation number; hosts reset deduplication on owner reopen and report skipped
entries if the ring was overwritten. `returned` means the Rust call returned `Ok`,
never a monetary completion or custody verdict.

Each row has `startedNativeMicros` and `endedNativeMicros`; the snapshot has
`sampledNativeMicros`. These share one process-local monotonic origin, survive
owner reopen and reset on process restart. A host brackets the observation call
with its own monotonic clock. With the bracket converted to outward-rounded whole
microseconds, the native-to-host offset is bounded by `[before - sampled - 1,
after - sampled]`. Mapping an end mark adds one microsecond to the upper endpoint
for its own truncation. These values are not wall time or a completion verdict.

A core fold row ends at the core publication/report boundary, before the bridge's
archive close, custody exit and final durability fence. Work kind `fold` ends after
the unchanged bridge run/fence; its `foldRecordId` names the exact owner-local core
row captured on that calling thread, never a racy latest-row lookup. Other work
kinds have a null `foldRecordId` and end after their native operation body, before
the outer exporter fence; the app span measures full SDK return. No-selected-work
fold attempts are omitted, which does not establish zero waiting or cancellation
effort. `returned` remains only call success, including on a core row whose later
bridge fence failed; core outcomes are not rewritten.

Native work rows add nested `bridgeMicros`: `scheduler_wait` includes priority
admission, cancellation and joining existing proof work; `wallet_lock_wait` is
owner mutex acquisition; `custody_admission` is the existing custody gate. SDK
worker permit/start delays are separate SDK observations. These durations overlap
the enclosing interval. Background fold publication lock wait is already included
in its core `publish`; the work interval additionally covers initial owner wait.

`admissionCount` and the last eight `admissions` on each native work row observe
existing capacity checks, without any extra probe or changed policy. Phases are
`before_prove`, `before_commit`, `speculation`, `intake`, `intake_memory`, `blacklist`;
results are `passed`, `storage_shortfall`, `memory_shortfall`, `probe_failed`.
Requirements are the existing analytic storage/memory values. Both available
values are null for a failed probe; memory alone may remain unknown after a real
successful probe, preserving the existing storage-only decision. Count greater
than retained length exposes lost details; retained retries may have no check.
These checks do not reserve or measure allocator pages.

Snapshot `processScratch` reports the existing process-wide MSM scratch
`limitBytes`, `inUseBytes`, `peakBytes`. Its peak is the maximum of independently
sampled in-use and historical peak values, an observed lower bound on the actual
lifetime peak during the nontransactional sample. It covers only charged kernel
scratch, excluding input slices, retained tables, allocator overhead and worker
stacks. `processPeakRssBytes` is a separate host process-lifetime RSS high water
mark, or null when unavailable. Neither is a per-operation or total-Native
allocation peak. Compare peaks only across matched fresh-process trajectories.

Fixed admission storage allocates nothing in capacity/commit hooks. The fold/work
rings reserve their bounded storage fallibly; refusal drops only diagnostics and
clears the retained suffix while counters preserve visible loss. Poisoned log
locks recover their observation state. JSON allocation belongs only to selector4,
never the return path of a monetary operation.

Fold `ordinal` is the head's durable sub-proof count when the turn began and `stages`
the head's whole schedule with Ω, or null for a turn that ended before reading it;
together they say how far a head's fold has come.
Fold `micros` retains its eight enclosing phases. Each row also has `verification`
counter deltas (including verification/generator memo hits) and nested `engineMicros`
for `key_import`, `key_rebuild`, `witness`, `prove`, `self_verify` and `commit`.
The physical witness timer excludes logical source construction. Fresh-proof
acceptance includes required accumulator decisions and immediate output construction;
`commit` includes transition validation and durable Advance, not just storage writes.
Do not sum nested durations with enclosing phases. No timing or counter affects
admission, monetary results, retries, scheduling or cancellation, and none is signed
or persisted by Native. See `kagemusha_wallet_state_v1/fold_metrics.rs` for fixed
field names, outcomes and bounds.


Initial enrollment requires an application-bound runtime. Native verifies the signed
session token and its proof of possession against the application release before
starting enrollment with the selected scheme and policy originals. Apple requires
the pinned App Attestation root DER. Android supplies its root in the leaf-first
`KeyMint` chain, which the issuer checks by SPKI against the policy's root set.
A policy naming an unimplemented or unqualified vendor adapter fails installation.
The typed C/JNI enrollment begin accepts a retry ID, the account original, the account's 32-byte Ed25519
key and the asset original, returning native-selected
issuer dispatch DATA. The signed pre-key permit must pass native scope, signature and elapsed-time
checks before the existing-account challenge can authorize hardware generation. Android E5
evidence is the `KeyMint` chain only (2–8 DER certificates, at most 65,536 bytes in all): no
Play Integrity token, Google account, vendor online verdict or second attested key. Native
retains the exact account-authorized E5 and issuer-signed E6 before returning them. Complete-source loader handoff preserves the same opaque handle
and exclusive provider on failures. `beginEnrolled` still requires a fresh existing-account
signature through ordinary original admission. No foreign liveness or hardware verdict
can substitute for issuer checks. The E6 transport bound is separate from Payment10KB.

The enrollment handle's explicit `abandon` action permanently closes an unused enrollment
before runtime handoff and returns an explicit result: result 58 (`LocalAbandoned`) for a slot
that never had an enrollment marker, which has nothing to submit, or result 28 with the exact
retained signed Abandonment frame (`Abandonment(frame)`) for the holder's account to submit
until its finalized inclusion is authenticated. Native refuses once Bootstrap commits.

Every operation runs the design §5.3 runtime capacity check on the phone before it proves its
step and again before it commits. The bounds come from the installed relations: free custody
storage must cover the operation's reservation plus the largest fold-witness schedule, and
memory available to the app (`MemAvailable` on Android, `os_proc_available_memory` on iOS) must
cover the largest installed relation's peak proving memory. A shortfall is the typed failure
`-12` (`CONNECT_NORITO_KAGEMUSHA_WALLET_NOT_ENOUGH_STORAGE`) or `-14`
(`CONNECT_NORITO_KAGEMUSHA_WALLET_NOT_ENOUGH_MEMORY`): nothing is debited or credited, the
receipt or Payment stays deliverable, and the holder retries after freeing space. It is never a
device verdict. An unanswered memory probe evaluates storage only. Retained outcomes and resumed
selections never depend on current capacity.

Recovery polls inspect source-selected Pending custody without payment priority, so a
wallet with nothing selected keeps its active fold and retained fold workspace. An observed
Pending selection takes the existing payment priority, then Native rechecks custody before
resuming its frozen operation. Inspection errors remain errors; an absent selection retains
the existing no-operation result. Core's deferred receipt queue retains exact originals
before verification and separates receipt rejection from unfinished verification. Its
bridge intake selects exact Send/receipt custody before verification. ABI 34 requires a separate
exchange identity on mutation/review routes: synchronous begin precedes worker or UI queueing,
end fences new calls, and already accepted calls retain the exact owner through response delivery.
The Native scheduler owns exchange occupancy and Archive admission. Queue selector56 observes a
receipt,57 retries one retained verification, and58 performs bounded recovery/reconciliation or
one guarded drain. Direct Archive selectors3/41 and nonretaining delivery54 are retired;44 is
anchor-only observation. A fresh mutation waits for the source-selected Archive covering fold
without wallet or Payment ownership. Expected maintenance returns typed DATA, never a success
alias. The existing worker discovers retained work on open, independently of activity.
Each bounded pass recovers selected Pending, verifies one receipt, performs one eligible
fold sub-proof and attempts one exact guarded Archive. Authenticated pre-Bootstrap Enrollment
parks without granting fresh-work readiness. Intake, exchange release, activity and publication
notify this same worker; a relative timer rechecks the oldest receipt's Native wall age without
turning elapsed sleep into admission authority. Operational failures remain visible until
observed and explicitly retried; internal notifications do not clear them. Compilation, SDK
execution and physical-device qualification of this source remain open.

Wallet close keeps the exact owner registered until its worker has joined successfully.
A worker panic remains a failed join on every retry, including concurrent join callers;
consuming the thread handle does not establish successful cleanup. Closing fences activity
and keeps custody owned when joining fails.

Issuer refusals carry the closed `u16` codes 1–12 of the design's refusal table. Core and the
SDKs relay a code unchanged; `connect_norito_kagemusha_wallet_enrollment_refusal_v1` (JNI
`KagemushaWalletNativeV1.enrollmentRefusal`) returns its holder class (1 Phone, 2 App,
3 Attempt, 4 Account) for the evidence platform, and refuses zero, unknown and
platform-inapplicable codes as protocol errors. Closing the handle only releases ownership. Abandon output is published
before an immutable digest selection, and nothing is returned until both are durable; a missing
selected original is refused. Recovery may complete a missing selection for a present valid
original. This local mechanism does not establish protection against complete filesystem rollback.

### Fee payout State evidence

Wallet setup selector 25 takes three canonical Norito originals: selected State
evidence (at most 32 MiB), the immutable payout record (at most 1,024 bytes), and
`(RootSelectionV1, Vec<DefinitionDescriptorV1>)` (at most 16 MiB). The descriptors
must be exactly the selection's installed storage definitions, identified by
their content hashes. Swift and Kotlin expose these inputs as
`acknowledgeFeePayout(creditId, state, payout, selection)`; the bridge transports
the supplied bytes to the native owner and does not fetch payout evidence itself.

The Rust SDK's `AccountClient::state_rows` signs the exact JSON POST for
`LEDGER_STATE_ROWS_POST` and decodes its native `KeyedStateRowsV1` projection.
`Kagemusha::fee_payout_rows` selects exactly these two ascending positions:

| `CanReadStateRow.table` | `CanReadStateRow.key_hex` |
| --- | --- |
| `world.kagemusha_wallet_ledger` | Lowercase hex of the bare Norito encoding of `KagemushaWalletPayoutKeyV1::Fee(credit).ledger_key(scheme)`: ledger key components `(5, scheme, credit, [0; 32])`. |
| `world.runtime_selection` | Empty string (the singleton cell). |

Grant each permission directly to the wallet's canonical account; a full-ledger
reader can also use this route. The row-read permission definition must be
activated in committed runtime selection. The producer checks current grants,
including revocation, and only serves its current certified Global tip.

Native verifies the exact two rows with `KeyedStateRowsV1::verify` against its
selected certified block and checks the selection cell against the supplied
bundle before acknowledging a fee or releasing retained originals. An absent
payout remains an error. The certified selection's commitment profile selects
one evidence decoder: keyed blocks use keyed rows; retained pre-cutover LtHash
blocks still require their authenticated `WorldStateSnapshotV1`. There is no
try-one-then-the-other decoder. The schema bundle is caller-supplied;
`/v1/runtime/release` only reports identities/support and cannot supply it.

### X.509 ownership-signing preparation

`connect_norito_zk_x509_prepare_ownership_signing_v1` and its Kotlin JNI adapter accept
one bounded canonical Norito `PrivacyStatementV1::IrohaZkX509StarkP256V1` and
return the ordinary native holder's exact public signing message and SHA-256
digest. A P-256/SHA-256 message signer signs the message; a prehash signer signs
the digest. Signing the digest with a message signer hashes twice and fails
ownership verification. Normalize the signature to low-s fixed 64-byte `r || s`
for the witness constructor. The subject signing key stays with the caller.
Both C output buffers use `iroha_privacy_free_buffer`; failure publishes neither.
This signing preparation does not authenticate governance State or provide
proving, paired-host transport, transaction submission, or release qualification.

### Retail fee assessment markers

The assessment carries a 50-byte account ID commitment. Multisig members
stay in the controller, so adding members does not enlarge the encoded
assessment. The bridge bounds the input JSON and the complete marker at
4,096 bytes each. The 31-byte prefix leaves room for 2,032 canonical Norito
bytes in lowercase hexadecimal. A refused C call clears both output fields.

## Native payments

The C `connect_norito_native_payment_*_v1` functions and Kotlin/JVM
`NativePaymentNative` methods share the [mobile payment owner](../iroha_mobile_payment/src/lib.rs).
It manages bounded inputs, the handle registry, signing sessions, receipts and
the asynchronous runtime. It uses the [shared payment engine](../iroha_payment/README.md)
for journals and recovery. The engine's mobile HTTP adapter supports the
capability probe, transaction submission, settlement lookup, carrier status
and Global finality proof reads. The bridge does not link the Rust client SDK.

Open a session with independently pinned signed genesis, explicit account and
network settings, a journal directory and a finality directory. Supply the
software signing key, optional API token and a separate 32-byte finality key
as runtime inputs. Keep the finality key and both directories across restarts.
Each exact request has its own encrypted finality record.

Creating an operation binds payment terms and fees without sending anything.
Submit authorizes at most one new transaction per call. A replacement needs
an independently verified ledger rejection and explicit `retry_rejected_step`
on that submit. The journal holds at most eight transaction identities, including
the original. Resume can retransmit an existing carrier.
Recover only observes. Cancellation stops observation and leaves the durable
operation available for recovery. Wait joins accepted blocking work before
releasing its permit. Close all handles, including returned byte handles.
The allocation budget covers retained bridge bytes and receiver snapshots.
Workflow storage, transport and encoding scratch have separate limits.

A successful bridge call reports that the call completed. Only a verified
receipt can authorize inbox credit. An independent receiver checks consecutive
finality proofs and the expected payment intent. A full return has its own
expiry, fees, workflow and receipt linked to the verified original.
