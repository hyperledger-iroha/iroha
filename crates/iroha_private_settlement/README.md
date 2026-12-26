# `iroha_private_settlement`

Internal native preparation for confidential atomic private settlement. This
crate owns the genuine wallet/prover/sealer orchestration, authenticated context
acquisition, encrypted prepared artifacts and preparation recovery. It depends
on the base `iroha` SDK and the native privacy engine; the SDK's prepared
settlement transport and durable submission workflow remain in `iroha::client`.

Construct `OneCallPrivateSettlementOperation::new(account, request, storage,
artifacts, wallet, verifier)` with an owned `iroha::client::AccountClient`, a
`OneCallPrivateSettlementRequest`, durable workflow storage,
`FilePrivateSettlementArtifacts`, a `PrivateSettlementWallet` and an independently
pinned `SumeragiFinalityVerifier`. Use
`OneCallPrivateSettlementOperation::with_source(account, request, storage,
artifacts, source, wallet, verifier)` when the caller supplies the authenticated
context transport. Both constructors preserve the same native preparation and
verification requirements.

A wallet that selected a received note has already read the pools at one certified
height. Nodes serve only their exact tip, so a second read of that cut fails once another
block commits. Pass the original proofs through `RetainedPrivateSettlementContexts` with a
verifier that has authenticated that height. The source answers only for the same height,
pools and order, and the operation verifies the originals again before it uses them.

The caller retains exact private business terms, original wallet reservations,
genesis/schema pins and the encrypted artifact key. The selected context authenticates
private-payment limits at the same World cut. The request names no audit capsule class:
each leg's governed audit policy revision fixes it, and the selected cut commits that
policy's digest. Before requesting a wallet opening or reservation for any leg, preparation
checks every leg's intent and the exact signed retention height (expiry plus the governed
retention window). Checking the padding class reads the authorized policy; exact sizing may
also read the staged wallet authorization.
It checks the actual proof, complete capsule and auditor threshold before publishing an artifact. Its carrier ceiling is
the smaller of the caller's allowance and the authenticated policy limit. Selected context is durable
before wallet work. One caller-key authenticated finality checkpoint retains only
the newest bounded prefix for that pending request and round. Every verified
advance is durable before another read, so cold retries with the original genesis
pins progress beyond the per-call read budget. The same exclusive preparation
lease covers reads, checkpoint publication and wallet work; corrupt or foreign
custody fails without restarting from genesis. Checkpoint bytes count toward the
existing artifact limits. Before any leg is reserved, the worker checks every leg in
leg order on that one worker and lease, in two passes. The first pass reopens and
validates each durable prepared leg against its original selected cut, never a
successor: its policy must recompute to the digest that cut commits, its capsule class
must equal that policy's class and the cut's governed mask must permit it, before any
proof reuse; it is charged once to the artifact budgets. For each other leg the first
pass opens the governed policy read-only, authenticates it against the digest the
selected cut commits, and checks its class against that cut's governed mask; an excluded
class is a generic `Binding` refusal before any leg's private sizing. The second pass asks
the wallet for `preflight_authorized` on each opened leg, which reports the exact canonical
plaintext length of the original authorization without reserving it. A leg whose length does not fit
the capsule class its audit policy revision fixes stops the call before any
reservation, proof or publication on any leg, with a local typed error mapped to
`ResourceLimitExceeded`. This first-pass refusal writes neither the code nor the
plaintext byte count to the journal.
Legs are then prepared in leg-ordered windows of at most four. For each window the
worker reserves the sized legs in leg order and requires each reserved
authorization to match its sizing exactly. It then constructs the reserved legs'
proofs together and validates, budgets and publishes the artifacts in leg order.
Every prover joins before a proof is used. The first leg in order that is absent,
refused or panicked decides the call after the legs before it are durable; a later
leg of that window may already be reserved, which a retry reopens. Beyond its own
worker an operation borrows at most three further prover threads from one
process-wide allowance, so concurrent sessions never multiply proof memory. This is pending-payment recovery, with no historical
State restoration or alternate checkpoint decoder. Prepared settlement reuses this
caller-key file owner through `FilePrivateSettlementArtifacts::finality()`. Its
single atomic record has fixed prefix, registration and terminal-outcome slots bound
to the exact prepared workflow and root. One-call handoff reloads the original
artifacts and limits that record to the remaining aggregate artifact allowance;
it does not obtain another full budget. `recover` reopens and
independently verifies the retained context and proofs without opening wallet
policies, reserving inputs, proving, signing or sending transactions. `prepare`
explicitly continues the same original preparation and returns its validated
`PrivateSettlementRequest` without uploading material, requesting committee
certification, signing or submitting settlement carriers. `run` uses that same
preparation path and continues to settlement without renewing its per-call read
allowance. `prepared_request` remains a read-only reopen and returns `None` for
an incomplete original. `max_finality_proof_reads = 0` permits reopening authenticated
originals and a retained verified terminal outcome without another finality HTTP
read; any required new proof refuses before HTTP or wallet work. A prepared request is not a settlement receipt and does
not release wallet inputs. Original artifact digesting, transcript checks and
final bundle assembly run on the canonical native worker while retaining the
same exclusive round lease through cancellation and thread-local cleanup.
Prepared materials feed
`AccountClient::private_settlement` with the SDK's existing
`PrivateSettlementRunOptions` and typed settlement results.

`FilePrivateSettlementWallet::open(path, key, maximum_total_bytes)` provides
bounded encrypted custody for funded and received notes. To reuse a pool,
call `scan_pool` with a verified pool cut, an independently selected certified
Global tip, the ordered receipt suffix and the one-time view and spending
credentials for expected local outputs. Supply the sorted activation commitments
on the first call only. `pool_cursor` reports the last durable position.
`IncompleteHistory` preserves it. After restoring a backup, obtain a fresh tip
and replay the missing suffix before spending. Keep the finality trust source,
wallet key and any outstanding workflow records independently recoverable.

`stage_received` selects one positive note by its public output commitment.
Before invoking the signing callback it checks the policy opening against the
selected pool's governance and any public padding revision, the original
reservation, the amount including reimbursement and both nullifiers. A class
mismatch leaves the received input available and the checkpoint unchanged.
The callback receives derived audit openings and nullifiers and returns the
signed terms and outputs. An exact retry reopens the original authorization
without asking the controller to sign again. Membership paths and input
secrets stay in native custody. To retain payer change, initialize the pool
checkpoint and bind the change keys with `watch_outputs` after staging and
before reservation by the prover. Verified settlement consumes the original
reservations and binds the watched keys to the exact receipt. Retry pending
cleanup on the same wallet before scanning beyond that payment. Call
`scan_pool` with the receipt suffix and omit keys already supplied to
`watch_outputs`. The scan verifies the actual append order and publishes
the new checkpoint, removing spent notes and retaining positive change. See the [pool replay rules](../../specs/private_settlement.md#private-note-proof-profile).

For initial funding, authenticate the opening with the selected context's
`verify_openings` before signing. The local `stage_authorized` call receives
the intent and opening without a certified cut. It rejects a substituted pool or policy
opening before creating the wallet lock or reconciling any interrupted write.
It stores only authenticated encryption of the native witness
codec and restricted openings, reserves active inputs across rounds, and never
generates keys or chooses replacement notes. The same wallet supplies every
original leg. Its `preflight_authorized` reads the staged authorization under
the custody lock with the same checks as a reservation and returns only the
non-witness inspection. Preflight creates no new wallet reservation, binds no
wallet reservation to a round, generates no proof and publishes no prepared
leg. Taking the wallet lock may recover an interrupted earlier write. On a
first-pass mask or fit refusal before any round binding, the journal retains
the round identity with no participant, transcript, custody handle or verdict.
The selected context is durable and a preparation finality checkpoint may also
exist. The workflow remains in progress. With the same staged authorization,
resuming the same request records the round as waiting and repeats the refusal
against the original cut. Requesting cancellation can leave this workflow in
the cancelling state indefinitely. The `run`, `abort` and `recover` methods
invoke `reconcile_verified` only after independently verified successful
Finalize or Abort execution, on the
original bounded worker and round lease. `VerifiedPrivateSettlementOutcome`
distinguishes settlement from abortion. One atomic publication consumes all
original live witnesses after settlement or releases their pending reservations
after an authenticated Abort. Call `abort(PrivateSettlementAbortReasonV1::Expired,
&options)` to close out a bundle. A verified Register requires global finality
through the inclusive expiry height. With the availability-complete original
manifest and an unsigned or verifiably rejected Register, the cursor must be
strictly past expiry. A signed Register with unknown outcome remains unresolved.
The sponsor pays under the original fee intent. Only verified successful Abort
execution releases inputs bound to a round; staged inputs never bound to a round
are released only by the withdrawal described below. Ordinary Abort requires a
verified Register, a cursor below expiry and either an unsigned Finalize or its
verified rejection. Each
carrier step owns one signed identity. Explicit retransmission reuses those
bytes. An eligible Expired child can sign its own first carrier after a previous
ordinary Abort. Recovery waits for the active call on the same handle and can
return a custody Busy error when another handle holds the action lease. Keys,
pending ciphertexts and terminal markers share the caller's finite store allowance.

`FilePrivateSettlementWallet::release_verified_abort` accepts only an opaque
`VerifiedPrivateSettlementAbort` issued by native successful execution verification
against the exact original manifest. It releases all matching pending legs in one
atomic publication and retains minimal aborted-intent markers across restart.
Those inputs can then be selected only through a new explicit authorization and
its independently authenticated context. Consumed inputs cannot be released.
Run and recovery observe an Abort before resuming committee phases, including
when it is the final block and Prepare never completed. A public status or receipt
DTO supplies only a locator; native successful execution must authenticate the
complete original manifest before local release. The immutable terminal slot
preserves its kind and original identity across later rejected carriers.

`OneCallPrivateSettlementOperation::withdraw_refused(&options)` releases the
staged inputs of an original that preparation refused before any round binding,
because the original cut's governed mask excludes a leg's capsule class or a
leg's exact authorization does not fit its class. Preparation, run, recovery and
Abort never call it, and no error, timeout or height implies it. After the
operation's call lock and call budget, it takes the round's proof lease and
keeps it until the native worker exits, even if the caller stops waiting. Under
that lease it rereads the journal, which must show a workflow in progress or
cancelling and this request's round with no transaction, participant,
transcript, custody handle or failure. It authenticates the original cut, reverifies the durable
selected context, which it never fetches or writes, and requires every
prepared-artifact slot to be empty and readable. The wallet then decides under
its own custody lock. It requires a record for every ordinal of the intent.
If every record is a never-bound staged original, it reopens all of them and
re-establishes the mask or fit refusal on its own material, recomputing each
exact length. It then publishes, in one atomic step, the release of their input
exclusions and markers that keep the receipt's redacted parts. If every record
is a matching marker of this request, round and cut, it returns the same
receipt without publishing; this covers a lost acknowledgement. Any other state
releases nothing. The receipt carries the round, the cause, the failing leg,
the class and a disposition digest, and authorizes nothing.

Withdrawal leaves the workflow journal unchanged. An active preparation that
reaches a withdrawn original returns the wallet's Withdrawn error. A cancelling
workflow can remain pending under read-only recovery.

Withdrawal retires this intent across requests in this wallet. Its legs cannot
be staged, opened, sized or reserved again. Reusing a released input requires a
new intent, explicit authorization and independent context validation. Local
withdrawal does not certify that an input is unspent on chain.

`PrivateSettlementWallet::withdraw_refused` has no default implementation. A
store that cannot withdraw must refuse. Its input, `PrivateSettlementWithdrawal`,
cannot be constructed, cloned or kept by a caller. A fresh receipt comes only
from `PrivateSettlementWithdrawal::decide` over the store's own reopened
originals and may be returned only after publication. A replay comes only from
`PrivateSettlementWithdrawal::replay` over markers read from the store's own
authenticated custody. Native and JavaScript clients have no withdrawal command:
the native session (`Prepare`, `Run`, `Prepared`, `Recover`, `Abort`) has
none. A holder using those clients must use the Rust operation on the same
wallet, journal and artifact directories to withdraw.

If local reconciliation fails after a verified terminal outcome,
`ReconciliationPending` retains that outcome, original optional carrier progress
and typed local cause. Reopening retries the same local cleanup without creating
another payment or discarding the authenticated result.

Prepared-artifact reads enforce the caller's wire-size cap before decoding. Their
cumulative decode allocation budget follows Norito's canonical policy for the
authenticated frame length, capped at 128 MiB; narrower enclosing budgets still
apply. A local read refusal does not replace the retained original.

The current full-World context transport requires `CanReadAllLedgerData`.
Selected data space grants do not authorize its unrelated row identities and
low-entropy values; scoped authenticated context proofs remain unfinished.
Whole-network one-call qualification remains open. The fresh-process recovery
and real-network harness is
[`atomic_private_settlement_onecall`](../../integration_tests/tests/nexus/atomic_private_settlement_onecall.rs).

The software wallet's supplied byte allowance bounds its complete plaintext index, including
inner encrypted originals and consumed/aborted-intent markers. Physical custody reserves one active
AEAD envelope and one native atomic staging envelope (each at most the allowance plus 28
bytes), plus an empty lock. Under that original lock, each writer validates the full three-file
inventory and removes at most one bounded interrupted native staging file before publication;
unknown files, excess stages, oversized extents, and replaced locks fail closed.

`NativePrivateSettlementHost` is the current typed Rust session owner. Supply an
existing Tokio runtime and explicit finite session, original-request, aggregate
artifact and prepared-result allowances. Call `admit` before copying boundary
inputs or constructing the original operation, then hand it to the admission
token's `open`. `start` accepts one Prepare, Run, Prepared, Abort(reason) or Recover command;
`wait` observes its exact ticket and `take` transfers its one result. Original
and prepared canonical accounting includes private terms, repeated manifests and
endpoint strings. Run and Recover reserve the protocol-derived terminal-result
allowance before admission. These are retained-value bounds, not RSS limits or
accounting for arbitrary custom provider error allocations.

`admission.open_source(originals, signed_genesis_wire)` constructs the concrete
native operation under that same supervisor. `NativePrivateSettlementOriginals`
owns the original `AccountClient`, typed request, independently selected
`SignedGenesisPinsV1` and World schema pin, plus `NativePrivateSettlementStores`.
The latter selects an absolute owner-private root, caller-retained zeroizing key,
and wallet capacity. The opener authenticates the exact signed genesis and checks
account, sponsor, network, chain, schema binding and all local allowances before
opening files. Certified World evidence still verifies the independently selected
schema before preparation or recovery can use wallet material. No remote response
supplies trust pins.

The root contains `workflows`, `artifacts` and `wallet`. The complete original
request, genesis, native pins and path share the host's original-value allowance;
the artifact and wallet capacities share its custody allowance. Opening creates
no journal, prepared artifact, reservation or transaction. Provision original
authorizations separately with the existing software wallet's `stage_authorized`
operation; `NativePrivateSettlementStores::wallet_directory` names the same wallet.
Cold reopen never stages witnesses. The existing `open(operation)` path remains
available for typed Rust callers with their own source, wallet and durable storage
owners. Both paths use one supervisor, command scope and native worker lifecycle.

Dropping a waiter never cancels an accepted command. `close` immediately marks the
session Closing, refuses further commands, then drains accepted work and destroys
unclaimed results. `shutdown` does the same for the host. The canonical native
worker's unique command scope tracks actual capture, result and thread-local
cleanup separately from the asynchronous command task; even a command panic must
join and drain before closure. Keep the supplied runtime alive until shutdown
completes. A prepared result or session close never releases reserved inputs.
`Verified { outcome, progress }` retains the canonical settled-or-aborted outcome;
pending local reconciliation retains the same verified outcome and original cause.

`admission.open_files(descriptor_bytes)` accepts the closed Norito-JSON layout
`iroha.private-settlement.files.v1` under that same admission before its first copy.
Its only fields are `layout`, `client_file`, `request_file`, `pins_file`, `genesis_file`,
`custody_key_file`, `custody_root` and `maximum_wallet_bytes`. Paths must be absolute;
unknown and duplicate fields are refused. The complete descriptor is limited to
`NATIVE_PRIVATE_SETTLEMENT_DESCRIPTOR_MAX_BYTES`. Native source reads enforce both
the individual format's limit and the remaining original-input allowance before
allocation. The same cumulative allowance includes every file referenced by the
no-environment client TOML parser. Signing-key references retain native private-file
custody and their existing 4096-byte parser ceiling. Custody keys are exactly 32 raw
bytes. Source files belong to the current native owner; they are never logged or
copied into the repository or workflow journal.

The restricted request file uses layout `iroha.private-settlement.request.v1` with
`intent`, `terms`, `schema`, `minimum_context_time_ms`, `endpoints`,
`retention_height`, `max_carrier_bytes`, `max_artifact_bytes` and
`max_total_artifact_bytes`; any other field, including a capsule class, is refused. Each
closed terms row has `asset`, `payer`, `recipient`, `amount`, `reimbursement` and
byte-array `memo`. Model values retain their existing
Norito-JSON representation; this file contains business data and no witness.
The independently selected pins file uses layout `iroha.private-settlement.pins.v1`
with `chain_id`, `network_id`, `genesis_hash`, `signed_genesis_sha256` (32 bytes),
`genesis_public_key`, complete ordered public-key `roster`, `mode` and `world_schema`.
The opener never derives those pins from the request, genesis or a remote source.

`host.stage_files(session, descriptor_bytes)` is explicit. Its closed layout
`iroha.private-settlement.stage.v1` has `ordinal`, `reservation_file` and
`opening_file`. The first file is the existing canonical opaque reservation frame
from `encode_atomic_private_settlement_reservation_v1`; the second is the canonical
`(PrivateSettlementPoolGovernanceV1, PrivateSettlementAuditPolicyV1)` tuple.
Staging authenticates the exact original intent, leg, controller signatures,
independent business terms and governed openings before the software wallet's one
atomic publication. Its input budget also counts the retained original. Only an
opener-issued original-request/wallet capability can stage; a typed custom owner
cannot obtain it by downcast. Reopen and Recover never stage. Discarding a stage
waiter or closing a session drains the accepted original command and does not
release reserved notes.

The Node N-API adapter in `iroha_js_host` projects these owners as opaque host,
ticket and outcome objects on its existing runtime. It has no imported handle or
verified-receipt decoder. Prepared material and public receipt byte getters expose
bounded canonical data, while native terminal authority remains in the issued
object. Each data export acquires a bounded lease from its original host before
queuing serialization; host shutdown refuses new exports and waits through actual
native result and thread-local cleanup, including canceled export waiters.
C/JNI delivery and installed/genuine-network qualification remain separate
open checks; workspace source and component tests alone do not establish them.

Known native World schema anchors select the compiled native family by default.
An integrator resuming a preparation created by the exact-schema SDK must call
`request.with_world_schemas(vec![original_schema])` before sharing the request.
That exact pin preserves the original request digest and journal/preparation ID.
Changing to an expanded family is a different authorization policy and produces a
family-bound digest under its own schema-set domain; do not change policy while
resuming an existing preparation.
The digest depends on the original request and sorted final policy, never the order
or history of policy setters. Each proof still authenticates its schema at its own
certified height; a family member is not a substitute for finality.
