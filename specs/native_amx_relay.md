# Native AMX relay service

`irohad::amx_relay` owns local signing, dispatch and recovery. The AMX consensus
instructions and `iroha_core::query::native_receipts` remain the authority for
obligations and source evidence. The service starts after authenticated State
replay and joins the node supervisor. Emergency Fast inspection never starts it.

## Custody and routing

The file-only `[amx_relay]` table belongs in a flat node configuration.
Compiled profiles exclude relay routes and settings from their
[per-node allowlist](references/configuration.md). The local settings are
listed below.

| Field | Default | Meaning |
| --- | --- | --- |
| `journal_dir` | `./storage/amx/workflows` | Existing owner-private `FileWorkflowStorage` directory |
| `poll_interval_ms` | 2000 | Observation cadence, bounded to 1–60000 ms |
| `max_source_heights_per_pass` | 32 | Nonzero bound, at most 32 |
| `max_finality_proof_reads` | 64 | Nonzero bound, at most 64 per observation |
| `max_pending_finality_walks` | 16 | 1–64 ordinary carrier checkpoint slots per signing account at each destination, plus two reserved handoff slots |
| `routes` | `[]` | At most 32 explicitly provisioned destinations |

Each `[[amx_relay.routes]]` contains `network_id`, `chain_id`, `scope_json`, `authority`,
`account_config`, `signed_genesis`, `signed_genesis_sha256`, `genesis_public_key`
and `fee_payment_json`. Each JSON field is one string containing its exact native
Norito type. `SumeragiRootScope` retains Global's required `"value":null`, or
Dataspace's exact parent network and full dataspace ID. `FeePaymentIntent` retains
its required `gas_limit` field (`null` for native carriers without executable gas).
TOML cannot represent these null values; the signed wire contracts are unchanged.
Other fields use
their native Norito JSON/TOML types; the digest is exactly 64 lowercase hexadecimal
characters. File paths resolve relative to the
node configuration. A route's SDK account file is loaded without environment
aliases and must match all three authority/network/chain pins. Its address
profile governs the destination's signed genesis account literals. A separate
recovery account file must declare the same destination profile. The account must
already hold the assets authorized by its exact signature-bound fee intent.
There is no validator-key fallback, automatic minting or inferred sponsor.

A private data space destination requires an authority-paid positive Nexus
limit in its signed genesis currency. Neither signing account can be the
root's sponsor vault custody account. The relay never draws on a customer
sponsor program for private delivery. Global routes retain their configured
fee intent.

Every private route requires `recovery_authority` and `recovery_account_config`
before its first start. They select a second funded account and SDK file on
the same destination. The primary account signs Prepare. The recovery account
signs only Settle and Global handoffs, using the same explicit fee limits.
Startup rejects either missing field, recovery settings on Global and reuse
of a recovery identity or SDK file in any other role across configured routes.
Only the Prepare signer needs the owner's exact debit consent. Paying for
settlement confers no permission to prepare the customer's debit.

Each account needs funds in its own restricted fee balance. Allow for multiple
paid attempts, including rejected executions and any required handoffs. Startup
checks the immutable currency and custody pins. The destination checks the
current rates and available funds. The relay isolates recovery spending from
Prepare traffic. The provisioning authority must keep the recovery key dedicated
to this role across processes and replenish its finite balance. The account
remains an ordinary account on the ledger. Other holders of its key can spend
its funds, and future rates may exceed the authorized cap.

For complete delivery, provision these routes across the participating nodes.
Each row describes the source ledger observed by the relay and the destination
on which its account pays for a carrier.

| Source | Destination | Work |
| --- | --- | --- |
| Global | Global | Expire |
| Global | Each participating data space | Prepare, Settle and Global handoffs |
| Each participating data space | Global | Prepared and participant handoffs |

An empty route list starts no signing workers. Each data space also needs its
authenticated parent registration and its own registration on Global.

The current debit-approval proof carries the complete World hash inventory and
the relay's full direct permission set. Torii requires an independently granted
`CanReadAllLedgerData` permission, checked before projection and again after
projection and egress waits. An exact `CanPrepareAmx`
debit permission, account read or data space read does not authorize this full snapshot.
The service does not grant broader access automatically. Prepare still independently
checks the exact current debit permission. Broad read access grants no monetary authority.
Revocation withholds a buffered response. A local capacity refusal leaves consent unknown.

TODO: replace this complete-snapshot transport with a scoped authenticated State proof
under G3. The accumulator needs every element preimage. The keyed row reader currently
requires Global, and `world.account_permissions` commits one `Permissions` set per
account. Selective disclosure needs a governed commitment to each direct grant or
a membership proof within that set, even when several grants coexist. Bind the grant,
both account keys and the asset definition to the same certified private data space
cut and independently pinned schema. Retain separate read authorization and revocation
checks through egress.

The owner grants `CanPrepareAmx` over the transaction ID containing the full
`AmxTransferLegV1`. Its required `retail_assessment` is the exact reviewed
customer quote for the governed payment asset, including a zero charge. Other
assets carry `null`. The carrier cannot supply or replace a quote through its
own fee metadata. Prepare validates the original parties and their DAY limits,
then funds principal plus the assessed fee in the same restricted balance
partition. Commit pays principal to the beneficiary and any fee to the original
policy treasury. Abort returns the full funded amount. The owner's monthly
payment counter and receipt advance on Commit only. A late decision belongs
to the original billing month and leaves the new month's allowance intact.

Signed genesis bytes must match the independently configured digest and signer.
The existing genesis authenticator checks the exact lineage, signed authority,
committee and proofs of possession. The resulting verifier must match the
opaque source intent's destination network, root scope and consensus instance.
Duplicate destination networks or invalid explicit custody fail activation. All routes
are validated before any worker starts. Each configured destination has one supervised
blocking worker, bounded by the 32-route limit; cooperative shutdown drains every worker.
No routes means no background signing and no journal directory creation.

## Original source and recovery

Core issues a move-only `NativeAmxRelayIntentV1`; its descriptor binds source
network, scope, height, carrier and a source discriminant: either the complete record key
or the exact current/next epochs of an authenticated boundary. It also binds destination network,
scope and instance. Descriptor bytes alone cannot authorize signing. Each worker
selects heights from authenticated State history and keeps the same State view
and proof job through local acquisition or allocation refusal. It does not scan
untrusted filenames to manufacture obligations.

The existing workflow engine persists unsigned preparation, exact signed bytes,
signed hash, entrypoint hash and dispatch intent before outbound effects. Its
CAS and exclusive runner lease own concurrency and restart. Before signing or
forwarding any resumed bytes, the private account and ledger adapters check the
actual canonical payload against the freshly authenticated original instruction,
pinned network and authority, exact configured fee, empty metadata and absent
attachments. Journal labels and checksums never authorize a different payload.
Signed dispatch additionally verifies the signature and both transaction identities.
There is no second
queue or acknowledgement journal. The plan identity binds authenticated source
coordinates, the exact instruction digest and any signed expiry wake coordinate;
endpoint, fee-cap and observation-cadence changes do not create a
new plan. Account authority remains the workflow's immutable binding; operators
must retain that authority and journal while its carriers remain unresolved.
Before scanning, the relay pins both original private signing accounts under
`<journal_dir>.finality/accounts/<network-hex>`. Changing the assignment at
restart is refused because another signer would select a different workflow
identity. Retain this binding with the journal and native finality records.
Changing the configured fee intent refuses signing and dispatch of an old payload;
it never creates another workflow identity. Read-only authenticated recovery still
accepts an already successful exact source delivery under its original signed fee
intent. A pending carrier with incompatible current fees remains unresolved until
its authenticated outcome is known or the operator restores its authorization.

When the last pending checkpoint was published before the workflow recorded its
outcome, recovery first reopens it under the original genesis and rechecks the exact
external input and its execution. A certified success or rejection takes precedence
over a missing or changed status response and suppresses another dispatch. A tip
that lacks this identity permits a corrected locator. A matching input with an
invalid payload or execution proof fails closed.

A pruned status can also precede the first proof read or interrupt a partial walk.
On canonical absence the relay reads one header from `/v1/ledger/headers?limit=1`
for the destination's applied height. This scan bound works without telemetry.
The relay inspects the unexamined suffix through that tip within the same proof budget. This caps a
previously inflated target on an idle root. When an unusable locator leaves no
unfinished target, the relay can inspect through the applied tip for a positive
result. A missing or stale locator cannot turn an unsuccessful search into
canonical absence. Neither a lower hint nor an interrupted
read discards the verified prefix. An exact miss permits only retransmission of
the retained bytes, and only after canonical absence. A transport failure alone
cannot authorize that retry. Read-only recovery uses the same evidence rules.

A status response supplies a destination height hint only. If the walk finds
the exact input earlier, the same publication saves its proof and actual height,
including on the last permitted read. Each pending obligation's
genesis-rooted verifier authenticates the certified block and exact transaction input/output.
The signed authority and original instruction digest must also match the freshly
authenticated source intent. Membership with rejected execution never confirms
delivery. A decoded completed journal is checked against fresh authenticated
execution before the service reports successful delivery. Transport rejection,
read failure, local limits and elapsed time never close a transaction identity.
Canonical absence permits only a retry of the identical persisted signed bytes.
A certified rejected execution or certified carrier expiry permits replacement
within the existing limit of three total identities. Each signature requires
a freshly authenticated original source intent, current fees and any required
debit consent. Retained custody must be identity-free or authenticate closure
of the exact prior carrier. A journal reset cannot authorize another signature
for an unknown or successful original. Exhaustion leaves the obligation unresolved.

The relay derives the carrier deadline from the authenticated transaction's
creation time and signed lifetime. On every visit it matches the exact instruction,
network, authority and both hashes before using that deadline. An unrepresentable
deadline supplies no expiry evidence. The original destination walk checks every
non-genesis block in sequence, including the target, within its existing proof
allowance. It stops at the first matching input even when the locator points
higher. A sealed reveal of the signed transaction also prevents a negative result.
Only a verified external execution proves delivery or rejection.

To close an unconfirmed identity the original walk must exclude it through a
certified block strictly later than the signed deadline. Equality is admissible.
Successive certified block times increase, and admission checks the lifetime
against the block's own time, including on re-proposal. The local signed record
binds the inspected prefix, deadline and identity to the original route and plan.
Recovery reimports its native checkpoint and rechecks the final exclusion before
the journal can discard the wire or rebind the slot. A handoff visit that inspected
the prefix before the wire was available may finish this check on reload without
a successor. A stale locator, incomplete prefix, status expiration or local clock
cannot close the carrier. An idle root at or before the deadline must retain it.
This proof neither decides the transfer nor releases escrow. Only the distinct
signed AMX deadline can authorize funded Global expiry work.

The SDK's validated queue backpressure releases the current dispatch ordinal
only when no earlier dispatch may have been admitted. The signed bytes and
native custody remain unchanged. A malformed response or a lost reply leaves
the submission ambiguous. A later capacity refusal cannot erase that ambiguity.
Reopening a signed AMX carrier with zero counted dispatches checks for certified
expiry before fee or grant preflight, including in read-only recovery. Expiry in
this state records zero dispatches and zero possible admissions. No send or fee
is inferred from the observation.
When a reopened Settle's first lookup leaves the same ambiguous identity and
dispatch ordinal, the relay can use the remaining poll interval for one more
lookup under the same proof budget and observation lease. Only fresh canonical
absence permits resending those exact bytes. This lookup cannot replace a
carrier or extend the dispatch limit.

Restart rescans original authenticated heights and resumes the same workflows.
The source scan repeats without requiring an additional payment or successor
block. Per-observation proof limits retain each admitted obligation's authenticated
progress in signed local custody, with three resident decisions per walk. The route's
existing account key signs local progress; only native finality verifies execution.
Custody lives in a sibling directory formed by appending `.finality` to the complete
journal directory name, then the destination network identity. A dedicated
recovery signer uses the sibling `<network-hex>.recovery` directory. It binds the original
genesis, root, chain, instance, signer, source-plan digest and exact instruction.
Carrier identity is retained before dispatch; the existing exact-carrier journal
remains the only outbound delivery owner.

Each admitted slot reserves its full maximum record size, one native checkpoint
plus a 64 KiB envelope. Alongside the configured ordinary slots, the route reserves
two slots for one handoff group, one live approval slot and one atomic staging slot,
with fixed zero-length locks. The maximum payload reservation is therefore
`(max_pending_finality_walks + 4) * MAX_PENDING_RECORD_BYTES` per account.
Private destinations reserve twice this bound. The recovery signer shares
the source scan and authenticated handoff order with the Prepare signer, with
a separate fresh-admission cursor and quota so a full Prepare queue cannot
consume the slots needed to settle existing escrows. Ordinary exhaustion
defers fresh carriers before signing, while admitted updates remain possible.
The dedicated handoff carrier and effect scan are admitted together, so a cold
route with full ordinary custody can still verify the authority needed to resume it.
The cold-restart test fills all 64 ordinary slots and both handoff slots, then
advances the approval floor. After reopening it checks each original signed
identity, checkpoint digest and authenticated height, including the handoff
inspection frontier. Neither the newer approval floor nor a fresh carrier can
replace an outstanding walk.
On a cold sweep an older boundary can encounter the pair already reserved for a
later handoff. Only the handoff matching that authenticated reservation may resume
through this capacity barrier. It still requires the original certified source,
route and workflow checks. A verified success proves the preceding authority
chain. A refusal keeps fresh work blocked and preserves the pair for retry.
The relay signs the canonical custody body, including the original checkpoint bytes.
For larger records it can store that body and its signature in a compressed Norito
envelope when the envelope saves bytes and fits the reader's limits. Compare-and-swap
uses the digest of the exact stored envelope. Recovery bounds decompression before
verifying the local signature and importing the checkpoint.
Publication precedes installing progress;
restart reauthenticates the signed record and imports its native checkpoint under
the original independently selected genesis. A corrected locator advances only
that pending walk and cannot lower the separately retained live approval floor.
Terminal retirement requires the exact carrier's authenticated outcome (or an
identity-free reservation), even if another carrier already delivered the business
effect. This is pending-obligation restart custody, with no historical restoration,
alternate decoder or repair of lost keys or malicious filesystem rollback.

Fresh admission keeps one finite source frontier and an exact `(height, ordinal,
source-plan)` cursor across capacity refusals. Completed early work cannot repeatedly
take a released slot ahead of a waiting original. Existing authenticated pending
reservations continue independently of that cursor. If the source catches up after
restart, each complete traversal can reach already admitted carriers up to its own
fixed source tip. Beyond the fresh frontier an ordinary scan cannot reserve a new
group. It rechecks pending presence under the original observation lease so a
concurrent retirement cannot authorize readmission. The separate handoff pass
retains priority. Missing handoffs still block later dispatch, and the existing
per-pass height and proof budgets apply to the extended traversal.
A signed expiry wake is checked
before fresh reservation; ready expiry work reserves its original slot before Decision
observation. Scheduling state grants no completion or replacement authority and is
discarded on restart. The native pending records supply the retained obligations.

The `decision_amx_relay` source reader separately authenticates the original Begin
and Decision at their selected heights on the same Global root. Begin binds the
transaction and participant set; the retained replayed Global registration binds
the child network, scope and consensus instance. Registration cannot be replaced,
and verified committee handoffs preserve that lineage. The funded Decision graph
moves into `SettleAmxV1` only after both original archive namespaces are rechecked.
Refusal after instruction admission retains that exact graph for retry. The reader
does not depend on a current unpruned transaction entry or a later Global block.
A successful Settle can retain a Decision before Prepare, so authenticated delivery
is not by itself a receipt for completed participant monetary effects.

## Allocation and publication

The Global coordinator charges each proposed generation to the original State
execution pool while the current and undo generations remain readable. Register,
handoff, Begin, vote, expiry and pruning use the same immutable representation.
The canonical State value excludes allocation ownership. The recorder reserves the
exact canonical AMX frame, key and index node together. Deadline processing stages
every required Abort in a private batch before publishing the pruned generation.
A failed reservation leaves the original generation in place. A successful overlay
moves its admitted writes into the parent. State witness capture takes the original
AMX buffers and their charges into its sorted output.

Snapshot restore decodes current and undo generations from the borrowed cell.
The original State pool funds the row tables, participant and vote arrays, both
committee arrays, proof bytes, validator text and compact keys, per-row
allocation records, final ledger and shared header. The decoder checks array
counts before reserving backing and retains Norito's cumulative logical
allowance. A failed restore releases the partial generation and leaves the
original field available for retry. Network identities, digest bytes, tagged
scalars, decisions, beacon bindings and epoch authorization use fixed inline
destinations. The complete value still has to validate and match the canonical
cell bytes.

The participant authenticates signed Global genesis and its actual H2 execution
anchor with the funded prefix reader. Terminal archive selection charges original
headers, certificate metadata and tables, payload availability, authority and
schedule storage. The immutable parent reader binds the complete SignedBlockWire
before admitting the table ledger. It charges the entrypoint, output and AXT
envelope arrays and their temporary element spans to the same pool. The
output Merkle cache uses funded leaf spans and one exact node array including
the ragged parents. It consumes canonical leaf hashes directly, without an
intermediate queue or a second leaf hash. Canonical comparison sees the
installed arrays and reconstructed cache. Shared readers retain the original charges
until the last reader releases the block.

Only full verification can install a portable checkpoint for reuse. A staged
recovery cannot lend one. Before reusing that proof the reader checks the chain,
network, marked journal and original manifest, genesis and frame digests through
the native successor using one pool-funded 8 KiB window. A refused read retains
the source for retry, including after the successor entered the gap cursor.
The returned receipt keeps its schedule coverage after the walk retires.

Native completion selects the captured bindings and retained restrictions from
the current root by borrowing dependency edges. The execution pool charges the
pending stack and the visited IDs. Each reachable ID enters once and a growing
array retains its previous backing through the copy. The dependency walk keeps
the original last-in, first-out order for failure reporting, then sorts the
result to emit the canonical selection. It reserves the selection arrays,
operation arrays and wire strings in the execution pool before materialization.
The ordinary registration path still includes the originally selected host roots.

The same pool charges every other walk of a native capture. Creating one charges the
visited IDs, the pending stack, one mark per binding of the selection and the list of
reached implementations, then the capture's three arrays and wire strings. Those last
charges stay with the prepared capture until it is published or dropped. The check that
a root still executes a capture's closure charges that closure while it runs, and
restore validation charges each execution context it resolves. Retirement accumulates
the closures of all live captures in one charged sorted set, which its caller keeps until
it has read the pins. Every charge returns when its owner drops, on success and refusal.
A refusal defers the instruction, activation, retirement or restore that needed the
walk. It never rejects the work, lapses a change or invalidates a snapshot.

TODO: account for persistent capture storage, nested transaction bodies, result maps,
receipts and diagnostics. Measure combined peak storage across cold
startup, independent full proof verification and recovery with overlapping State
generations.

## Current delivery boundary

The supervised source scan emits Begin as Prepare to each original participant,
Prepared to its Global coordinator, and Decision as Settle to every participant. One canonical `.ami` frame stores
Begin, Prepared and Decision scalar coordinates from the actual execution witness.
A Decision retains its original Begin height before the Global entry is pruned, including
an Abort emitted by the same pruning block. Replay regenerates the same frame. The
reader authenticates the complete original witness before advancing over an ordinary
height with no AMX records; a positive count requires the complete original frame.
Every Decision row and its Begin participants are authenticated before the existing
source-bound delivery reader constructs each target instruction. A frame or selector
never grants signing authority, and no second index or outbound journal is created.

Begin delivery additionally authenticates the original successful signed `BeginAmxV1`
input. Pending Prepare admission retains that original shared block owner and its input
indices; no transaction DTO replaces the authorized full terms. A foreign Begin never
creates debit consent. The debit owner must issue the exact direct `CanPrepareAmx`
permission to the configured relay (an explicit self-grant is also valid). The permission
binds parent and child genesis, child instance, dataspace, exact debited asset, and the
canonical transaction digest including every leg, height deadline and signed expiry.
Role grants, holder redelegation and implicit consent from the carrier's key are refused.
The private root checks the executing account against the debit owner on Grant
and Revoke, including native boxed execution and installed executors. Deferred
multisig instructions use the account of the proposal. A Global or genesis
permission cannot bootstrap private debit consent.
Native Prepare rechecks the current grant before escrow; later revocation does not block
settlement or release of an existing Yes escrow.

Before voting Yes the bank checks the original scoped payment to the recipient.
Closed incoming transfers, insufficient holding capacity and missing or stale
customer quotes produce No without posting a debit. A failed read or resource admission
cannot be converted to No. Funding must still pass the ordinary debit controls.
For each capped balance, ordinary credits and further Prepares include the
outstanding Yes amounts that could pay it on Commit or refund it on Abort.
The beneficiary reserves principal, the payer reserves the total refund and
the policy treasury reserves every outstanding assessed fee. An enrolled
payer's monthly position stays reserved until decision or rollover. The DAY
debit counts funding once even if a later Abort refunds the escrow. Open
assessments keep the earning policy and its reward month available.
The bank derives these reservations from the bounded participant entries and
their original escrow records, including on restart. A decision held before
Prepare creates no reservation. The monetary table has one row per retained
Yes, bounded by `MAX_AMX_PENDING`. Authenticated pruning removes a closed
record together with its expired prepared entry. An open Yes and all required
decision verifiers survive. When a delayed decision closes an already expired
Yes, that same transition can retire its record. Signed block history still
proves the effect, and custody remains a protected account.

Only a verified Decision consuming that exact unsettled Yes authorizes the
custody movement. A subsequent reduction of the holding limit, closure or
change in ordinary usage policy cannot prevent the original delivery or
refund. The new policy still governs subsequent payments. The custody source,
protected destinations, balance scope, accounts, conserved amount, transcript
and certified execution remain mandatory.

Before a fresh signature and again after the SDK's asynchronous transport preflight,
the service verifies the exact grant in a complete authenticated private World cut.
The prepared request remains unsent through this check and the durable publication
of dispatch intent. A transport preflight, grant or proof refusal before publication
consumes no dispatch ordinal. Earlier ambiguous submissions remain unresolved, and retry
still requires fresh exact absence, the same signed bytes and current consent.
The account-authenticated bounded proof route and async SDK reader bind the
requested relay, terms, schema and
independently verified block. The selected height cannot move below the route's separately
retained live approval prefix. An earlier pending carrier's replay cannot lower that
floor. A historical proof, including one fetched after restart,
cannot establish that no later revoke exists; the native use-time check remains decisive.
Evidence unavailability or original memory refusal preserves the unsigned workflow
reservation or exact signed identity for retry. If debit authorization fails before
the first signature, the runner returns only the unused ordinary finality slot under
the original observation lease and a digest comparison. Even a one-slot destination
can then admit a Settle for an earlier Yes. The original journal and live approval
floor survive. A retry must reacquire capacity and verify the grant again. Signed
or proven custody, including a rejected predecessor, cannot yield through this path.
Read-only recovery of an already finalized carrier does
not require a still-live grant. Grant admission, relay proof verification and native
Prepare use the same exact comparison. It streams the expected canonical payload,
including the inline account identifier, against the stored bytes without allocating
another permission or parsing the stored JSON. Alternate spellings do not confer consent.

The same source scan discovers each authenticated final-epoch boundary before taking the
zero-record fast path. Its original complete certified scheduling result determines the
next epoch; an `.ami` record, supplied committee or successor block is not required. A
Global boundary targets every immutable registered participant, bounded by the existing
256-registration limit. A private boundary targets its original registered Global parent.
The original header, quorum certificate and result bytes enter the source pool before
materialization, then move through a retryable funded action into the existing
`RelayGlobalAmxHandoffV1` or `RelayAmxHandoffV1`. Final source checks precede graph release.
Before each ordinary sweep a route captures an applied tip and probes H2 or
the first height after its latest confirmed handoff. The certified carrier supplies
the inclusive epoch interval. The route offers the last height if already applied,
then probes the next epoch. Each probe and each offer consumes one unit of
`max_source_heights_per_pass`. The cursor keeps only the captured tip and the next
action across polls. It retains no State view, proof, lease or growing height list.
A refused probe, a discontinuous interval or an unavailable offer leaves the
remaining work to ordinary discovery from H2. Restart reconstructs the cursor
from authenticated history. These scheduling hints grant no authority to deliver,
confirm a result, replace a carrier or release escrow.

Ascending source-height discovery and destination verification preserve sequential
handoffs. Each finite source sweep pins its original authenticated end height; continuous
new source traffic cannot postpone a historical retry forever. If a handoff has no
authenticated successful outcome, a bounded ephemeral
route barrier defers later deliveries for that route; other destinations continue.
The barrier retains the earliest unresolved source position across passes. A later
refusal to classify pending custody cannot displace it. A new pass admits earlier
ordinary work and retries that exact boundary before later deliveries. An earlier handoff
already authenticated during this process cannot reset a later bounded recovery scan.
It also remembers only the latest authenticated successful boundary within the process.
An earlier pending carrier still receives read-only outcome recovery across this barrier;
the scheduling hint cannot close that carrier or authorize signing or retransmission.
Its source network/scope, exact carrier and destination root binding scope the cursor;
a changed binding discards it. Process restart starts again from original history.

A fresh relayer can encounter an old handoff after independent carriers have advanced
the destination beyond the retained verifier epochs. Before opening or resuming its
workflow, the same adapter scans the pinned destination's certified history for an
exact successful handoff effect. Public node status supplies only an untrusted upper
scan bound. Each candidate's direction, dataspace, original source header and original
certified result must match the reconstructed opaque source intent; the pending finality
verifier authenticates its exact signed input and successful execution. An interchangeable
valid quorum witness may differ, but rejected inclusion or a reported destination epoch
never closes the barrier. An exhausted local workflow does not block this read-only recovery.

On restart the handoff slots can already contain a later reservation that still
needs dispatch. If capacity prevents an earlier boundary from reserving the pair,
the route first checks that the earlier original has no pending slot under its
exclusive observation lock. It then verifies the earlier effect directly from
destination genesis, using the same native proof and successful execution checks.
Only a positive match advances that route's scheduling barrier. This read cannot
create, retire or modify a reservation, a workflow, a fee identity or a checkpoint.
An existing carrier continues through its ordinary custody owner.

One route can retain one volatile historical prefix, bound to the exact plan,
instruction, effect and destination instance. It shares the signed genesis and
retains at most three decisions between proof checks. Each visit reads at most
`max_finality_proof_reads` proofs, one at a time, under the existing route worker
permit during verification. No transport body or proof remains in the cursor.
Shutdown drops this progress. A failed verification requires a fresh walk. No
absence, capacity result or unverified tip authorizes a handoff.

Each observation has the existing proof-read bound. An unfinished effect scan retains
its authenticated prefix, contiguous inspected height and finite captured destination
tip in its original pending slot. A generic later prefix cannot replace inspection of
earlier blocks for this exact effect. The captured tip advances only after that finite
scan completes. A local refusal is neither absence nor delivery. A retained positive
checkpoint is reauthenticated under the original genesis and its exact successful
effect is checked before recovery reports success. Under the matching observation
lease, an independently verified success advances the authority barrier even if
the original local signed carrier remains unresolved. Its workflow, fee identity
and pending slots still require independent outcome recovery before retirement.
Restart reconstructs the same source deliveries and reauthenticates their bounded
progress.

If status overstated the tip, a later hint equal to the inspected height lets the
ordinary workflow checks resume at that verified prefix. This leaves the stored
target and proof intact. A missing successor, a lower hint or a failed proof
cannot establish a miss. Neither a hint nor a miss proves an execution or grants
permission to retry.

When a completed negative scan sees a higher tip and an original signed carrier
exists, the relay first publishes the new finite target under the original
checkpoint digest. It then checks the exact local identity read-only, sharing
the same proof budget. With one read per visit, the next visit resumes the
unfinished effect scan even across restart and continued destination growth.

The two-bank acceptance cases run one four-validator Global root and two
independent four-validator bank roots. Run the [network checks](../integration_tests/README.md#autonomous-two-bank-amx-acceptance)
on the same source as the daemons and their audited fee policy.
In the paid commit case one bank starts with exactly one Prepare fee on the
primary account. The audit verifies the original Settle signed and paid by
the recovery account, an empty primary fee balance, the remaining recovery
balance and the total burned supply at the original cut and after restart.
Consensus deadline progress must be carried by real committed obligation work;
local polling is never permission to release escrow or produce empty blocks.

The current native candidate binds a mandatory signed `expires_at_ms` into the complete
AMX transaction and Begin. Successful Global Begin discovery also emits a funded
`ExpireAmxV1` intent targeting that same Global root, including after its live entry was
pruned. The original Begin supplies its wake coordinate; local time only schedules this
work. Native execution chooses Abort at the signed ledger-time boundary or after the
height deadline. Neither polling nor an expiry carrier's rejected inclusion releases escrow.

Before dispatch, a bounded local reader searches authenticated Decision history from
the original Begin through `min(deadline + 1, captured_tip)`. Its one continuation per
configured route retains the original paid source through partial acquisition. A borrower
which has not issued its owned source stays with the same State view through refusal.
Other historical Begins cannot reset the active cursor. A second observer can
retire that exact reservation between turns. When custody reports its absence,
the worker discards only the corresponding local Decision scan before filtering
by the fresh frontier. A failed read preserves the scan. Absence establishes no
carrier or business outcome and cannot authorize a new admission.
Ordinary delivery continues between bounded passes once original source issuance
permits yielding. Discovery verifies
the complete common source before selecting the configured destination, then acquires only
that destination's target proof and instruction. A pre-issuance refusal retains its worker's
original State view and graph while other destination workers continue independently.
Global expiry has its own same-Global destination and is selected before unrelated
participant Prepare acquisition. The original allocation pool remains shared and bounded;
worker separation does not promise progress through pool exhaustion or fairness among
obligations within one destination. The issued-read poll bound does not bound a refused
source acquisition. An absent record establishes only that captured prefix; native
expiry execution handles any subsequent competing decision. Every cached positive is
read and authenticated again. A verified Decision suppresses new expiry submission;
an existing exact carrier journal then receives only read-only outcome recovery. Its
unknown or rejected carrier is never relabelled Applied because another carrier decided
the obligation. Restart reconstructs authority from history without an extra journal.

The independent-root tests cover an idle deadline across a pre-expiry relay
restart with one bank offline, a delayed first bank Prepare and a delayed
deciding vote. The first Prepare case limits Bank A’s ingress, loses the route
and a second voter, and restarts the Global sender. The same unexpired signed
Prepare must reach Bank A after the signed Global freshness interval. The test
compares its complete certified wire, escrow and journal identity before the
certified Abort and refund. The interval measures elapsed time for the bank
delivery. CT5 constrains the Global candidate timestamp.

The deciding vote case limits the Global ingress queue, requires more definite refusals than the
ambiguous dispatch bound, then takes the route and a second voter offline.
It checks cold recovery of the original signed No and a certified Abort after
the signed genesis freshness interval. CT5 applies to the candidate block.
The stale candidate and first-signature refusal controls run in the simulator
and native executor. Fresh proposals retain the same signed input while choosing an authenticated
timestamp above the deterministic floors; retained same-view output and certified replay
keep the original timestamp. A local stale-time refusal is neither rejection nor absence
and cannot authorize a replacement identity. A valid pre-expiry PrepareQC can finalize
later, so the signed deadline is not an absolute wall-clock finality bound.

Focused daemon tests use genuine exact-quorum certificates over explicit
synthetic execution outputs, including rejected execution, substituted history,
source-intent and resumed-payload substitution before signing or dispatch,
proof-read refusal, no successor block, and durable
ambiguous-submit restart with one signature and identical retransmission.
The file-backed interruption test covers ten publication boundaries, from
planning through the last outcome write. At each boundary it exercises both
an uncertain write and a test process exiting without running destructors.
The next runner reopens the journal and pending custody. Separate signer and
transport receipts detect a second signature or admission. The checkpoint controls
cover a pruned locator, an incorrect target and both terminal execution results.
The handoff catch-up control additionally executes real native Global boundaries, delivers
them through different funded participant accounts, replays the participant from signed
genesis, and recovers both effects with a fresh verifier at the final tip. Its DKG sessions
are explicitly proved component prestate. These tests do not establish whole-network
payment qualification.

The Unix `native_amx_network::crashes::` cases exercise those ten publication
boundaries on a validator of the Global root. Each starts with fresh roots and a
certified Begin. The disposable launcher exits during the first Prepare workflow
for the selected bank. The exit receipt identifies one local workflow and proves
no execution result. The ordinary daemon resumes from its own State and original
journal. The test compares the surviving identity and retained wire to the
independently certified Prepare, requires exactly one finalized attempt, audits
principal and fees on the three roots and checks that the tips remain idle.
The ordinary daemon has no crash selector.

The silent-bank case checks that Global returns from restart at the first Yes
while the signed deadline is still in the future. It requires the funded Expire
to be the only input at the next Global height. It checks the escrow refund against that
certified Abort before restarting the other bank. The returning bank still has
an authorized Prepare in flight. A prior Settle holds Abort and the subsequent
Prepare records No without a debit. If Prepare executes first, the funded leg
records Yes and Settle refunds it. Global ignores votes on a decided exchange,
so the test independently verifies the late vote against the bank's signed
genesis, exact Prepare block, result and execution order. Only then does it
compare the complete receipts across the final restart.

### AMX approval read observations

Every Torii build exposes the signed AMX approval route, including builds without
`app_api`. The first-release approval SDK performs one signed read per invocation. Only the
closed `amx_approval_read_failure` Norito envelope permits bounded read scheduling:
`CutChanged` (409) follows validation of the original stable native publication,
including a valid genesis peer behind the selected tip; `Capacity` (429) retains a
named local read/admission/allocation/egress refusal. The exact canonical request
and canonical account header are hashed into the observation. Before account
authentication completes these are request identities only. The unsigned response
never proves account authorization, observed finality, proof absence, or any
monetary outcome. Successful responses retain independent finality and exact
approval verification.

Current full-ledger permission is acquired through the existing nonblocking
State authorization owner at entry, after projection and after exact-byte egress.
Only the AMX route uses this scoped helper. Core cut acquisition validates the
same native publication before reporting a differing height, rechecks a captured
generation race, and preserves a producer's original rejection before its final
revalidation. Missing capture, same-height corruption, scope mismatch, bad proof,
poisoned/changed readers and invalid encoding remain terminal.

The network fixture retains one absolute phase deadline across HTTP, polling and
`retry_after_ms`; deadline diagnostics retain the original typed acquisition
cause. It authenticates the World before recognizing explicitly named prior
balance tuples as pending. Unknown balances and invalid proof are terminal.
Daemon workflow classification is a separate owner: this change does not claim
that existing daemon reservation recovery distinguishes every terminal SDK error.

Snapshot construction preserves the original request pool's `AllocationRefusal` and
`ChargedBufferError` through the existing World projection visitor. Occupied finite
capacity and an admitted backing allocator failure are temporary read refusals;
`ExceedsLimit`, demand overflow, malformed rows, custody mismatch and invalid proof
remain terminal. An empty request budget therefore remains a typed policy refusal,
not a retryable capacity observation. The retained native-cut mutex still uses its
existing blocking acquisition: this change does not promise a nonblocking route or
complete retry coverage of every concurrent publication schedule.

The AMX permission consumer also preserves its original scratch-pool refusal,
prepaid decoder-control refusal, checked comparator `AmxError::Resource`, and
response producer's typed query failure. Counter admission uses the existing
Norito prepaid-context owner with the request's original pool. Only actual
capacity/allocator/enclosing codec refusals permit bounded read retries; short
reservation geometry, AMX validation/proof rejection and encoding failures stay
terminal. Consumer errors win over later cut revalidation. Other resource-name,
reserve and authority projections still map their existing String callback
errors to terminal snapshot errors; this AMX correction does not broaden them.

Early request decoding and native source admission retain the same distinction.
The original body, decoder scratch, decoder-counter and source charges preserve
`AllocationRefusal`: a demand exceeding the pool policy or overflowing its geometry
is terminal, while sufficient finite capacity occupied by retained work is temporary.
The counter uses Norito's original prepaid owner, preserving actual allocator
refusal separately from short reservation geometry. Oversized canonical bodies and
invalid native source limits are terminal before proof production. Temporary early
refusals can carry the same exact request-bound unsigned observation; terminal
refusals never acquire that retryable envelope. These changes preserve the original
request, worker and response lifetimes and the current-permission checks.

Shared native projection producers retain one typed error through their existing
encoder and root reader. Fixed response or source bounds, impossible backing
demand, committee geometry, unsupported checked JSON and serialization drift are
terminal. Occupied-pool, original admitted allocator and enclosing codec refusals
retain their original causes until HTTP projection. The second current-root read
uses the same canonical root parser and preserves its local refusal. AMX passes
encoder failures as callback errors, so later cut rechecks cannot replace them.
The existing response backing and aggregate memory permit still survive through
the last transmitted byte; no alternate encoder or changed proof limit is introduced.
