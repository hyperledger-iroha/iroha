# Nexus Fees and Sponsor Programs

Nexus fees use a quote-to-sign protocol. A transaction always carries a typed,
signature-bound `FeePaymentIntent`; fee sponsorship is never inferred from
metadata and never falls back to charging the sender after a sponsor rejection.

Authenticated genesis bootstrap execution is additionally fee-exempt.
When Core applies the genesis block against an empty committed block history,
it bypasses fee-intent admission and fee settlement so bootstrap state does not
depend on balances, sponsor revisions, or receipt leases that genesis has not
created yet. Public fee quotes and every non-genesis transaction retain the
strict quote-to-sign, admission, and settlement rules described below.

## Committed root monetary policy

Genesis authors exactly one `root_fees_v1` custom parameter containing
`RootFeePolicy`: typed currency, sink, sponsor custody and claim-exempt account
identities plus the four decimal rates. `StateParameters` retains its validated
projection beside the original canonical parameter. Each block and quote view
captures that exact version; same-block `SetParameter` instructions cannot change
that block's admission, charge, output receipt or execution-policy commitment.
Restore rebuilds the projection from the original parameter bytes. Missing policy
is permitted in the empty State before H1. Ordinary execution and quotes require
the committed policy.

During authenticated global genesis with AXT source receipts, an intermediate
receipt projects the actual State around each original transaction. With an
empty block history, the fee policy remains absent until its signed instruction
executes. That projection grants no spending or fee authority. Sealing H1,
publishing or restoring committed State, and validating subsequent blocks still
require the authored policy.

A fresh `GenesisBuilder` authors the recipe's fee declaration when the caller
does not supply one. Editing an unsigned manifest preserves its existing
declaration or replaces it once, for example to bind generated custody.
The builder retains the manifest's account discriminant across edits. It
validates the original declaration under the original root scope before
accepting a replacement for the selected scope. A missing, malformed or
wrong-network declaration cannot be repaired by rebuilding. The builder rejects
multiple explicit fee assignments, including identical values in different
batches, before constructing the parameter snapshot. Validators independently
check that signed H1 contains exactly one original declaration and that its
payload matches the executed parameter.

Global execution burns the exact signed network XOR currency. A data space root
burns its own registered currency restricted to that data space and requires positive base
and gas rates. Public claim exemptions and public sponsor vaults cannot authorize
private-root fees. The typed sink remains the receiver for SCCP and SoraCloud fee
transfers; alias changes cannot redirect it. Currency and sponsor custody are
immutable after H1. Only an initial genesis with empty committed history may
use Global scope before the signed metadata slot is installed. Replaying a
height-one header restores neither this exception nor permission to change
currency or sponsor custody. Authorized changes of rates, sink and Global claim exemptions
apply from the next block. Signed fee limits, sponsor authorization, rejection
charging and conservation rules remain mandatory.

Nonzero SoraCloud uploaded-model charges resolve both currency and sink through
the shared execution-custody policy: authenticated H1 uses its already-authored
policy and ordinary blocks use the frozen predecessor. HF shared leases retain
their explicit lease currency and use that same sink. Local recipe copies and
ordinary pending or applied sibling parameter updates cannot redirect either
charge. Missing required policy is refused; a zero uploaded-model storage price
requires no monetary transfer or policy lookup.

Node configuration has no monetary fee table or settlement-mode switch. Genesis
recipes explicitly author the intended defaults. Mainnet source-template
materialization binds the operator's accepted canonical XOR into both NPoS and fee
policy before signing. Startup retains both the signed execution-policy and Nexus
context digest checks; deployment readiness reads the fee policy through the
canonical authenticated-original-genesis helper.

The causal regression changes only a mutable process-local copy after identical
H1: the previous executor rejected a signed maximum of one or charged two instead
of one. This does not demonstrate two differently configured fresh nodes passing
startup: their signed-genesis digest checks already refused mismatches. The new
regressions additionally cover complete State results, receipt identity, committed
updates and final-tip certified replay. Full candidate compilation, generated
fixtures and network qualification remain pending.

A signed `FeePaymentIntent` selects the authority or one exact sponsor program and
immutable revision, plus a positive gas limit where required and canonically ordered
maximum charges. Retired fee metadata remains rejected. Successful public SORA v2
claims compare the authority directly with the committed typed exemption set.

## Quote, sign, submit

Clients should use the following flow:

1. Build one exact unsigned `TransactionPayload`. Fix the chain, authority,
   executable, timestamps, nonce, metadata, payer, exact sponsor-program
   revision, and gas bound. Charge maxima may initially be empty.
2. Account-sign `POST /v1/fees/quote` with JSON
   `{"payload": <payload>, "authority_witness": <witness>}`. The request
   signer must be the payload authority. Meter the same witness that will
   accompany the signed payload.
3. Inspect the returned ledger observation, canonical route dataspace, charge
   components, sponsor capacities, debit source, and recommended intent.
4. Verify that the quote retained the selected payer, exact program revision,
   and gas bound. Replace only `payload.fee_payment` with the returned intent.
5. Sign and submit that exact payload.

The quote endpoint normally authenticates against the authority's committed
account record. One narrow bootstrap exception permits a canonical single-key
authority that is not yet committed when the payload's first instruction
registers that exact authority. Torii verifies the request with the
supplied key and checks its commitment against the canonical `AccountId`.
Aliases, multisig witnesses, other endpoints and registrations of a different
account are excluded. Private sponsorship further requires a sole bare
registration and prior enrollment for that exact identity. If the account already exists, its committed controller remains
authoritative.

Torii derives routing through the same queue router used by admission. The
client cannot provide an authoritative route override. Because fees depend on
ledger state, a quote is an observation rather than a reservation; queue
admission repeats the checks and creates deterministic maximum-bound
reservations to prevent concurrent oversubscription.

For private sponsorship, account-sign `POST /v1/fee-sponsor-programs/effective`
with the exact program ID. The caller checks the data space, program, next
height and selected revision. In Rust use
`effective_private_fee_sponsor_program(&id, expected_dataspace_id)` followed
by `confirmed_intent(approved_revision, gas_limit)`. A changed revision
requires fresh approval. A prospective account must already know the pinned
program and revision to quote its registration. A registered sponsor, manager
for that sponsor or enrolled beneficiary can read one program. Native owner
listings require the sponsor or manager. The private program directory is
closed to general ledger and account grants. A private quote exposes capacity for this
draft alone. Each capacity equals the one charge bound and the projected
floor is zero. A wallet must request a fresh quote for a different payment.
The queue uses actual internal limits. Private vault, program, transaction,
block and beneficiary capacity refusals share `program_transaction_limit_exceeded`
on quote and submission. Repeated decisions can still reveal whether a
specific charge fits. Authorized readers of the underlying ledger can see
balances, enrollment transactions and receipts.

Rejections include a stable fee code, whether retrying can help, the observed
height, the exact program/revision when applicable, and remediation guidance.
Important codes include `invalid_fee_intent`, `program_not_found`,
`revision_not_active`, `program_not_active`, `beneficiary_not_eligible`,
`operation_not_allowed`, `operation_denied`, `invalid_gas_limit`,
`signed_limit_exceeded`, the three deterministic budget-exhaustion codes,
`vault_insufficient`, `authority_payer_insufficient`,
`relay_capacity_unavailable`, and `invalid_program_configuration`.

## Sponsor programs

A `FeeSponsorProgramId` is the canonical `sponsor-account/program-name`
literal. Program state and funding are consensus-visible:

- `staged`: being provisioned; it cannot sponsor transactions.
- `active`: the active immutable revision may sponsor eligible operations.
- `paused`: deliberately stopped; new sponsorship is rejected.
- `closing`: new sponsorship is rejected while obligations drain.
- `closed`: permanent tombstone; the identifier cannot be reused.

Revisions are immutable and monotonically numbered. The requested activation
height is an earliest bound: consensus postpones the switch until every
unexpired allocation from an older revision has ended. Once activation is
scheduled, old-revision leases must expire before the effective activation
height, so the worker can continue serving the old revision without stranding
locked vault capacity. A revision contains:

- an eligibility mode (`enrolled_only` or `enrolled_or_route_default`);
- ordered allow/deny rules over exact signed operations;
- per-asset transaction, block, program-epoch, and beneficiary-epoch limits;
- a reserve floor and deterministic epoch length.

Rules do not contain wildcards disguised as empty selectors. Native
instructions select an exact registered wire ID and, for asset transfers, may
select an exact asset definition. Contract calls select an exact contract
address, deployed code hash, and entrypoint set. Raw and proved IVM operations
select an exact code hash. A matching deny rule overrides an allow rule.

Eligibility is represented by explicit on-chain enrollment records. On
Global, a data space may name one exact default program with
`fee_sponsor_program_id`; this grants route-default eligibility only when the
active revision permits it. It does not change the program/revision named in a
signed transaction.

Each program has isolated per-asset vault allocations backed by the committed
`root_fees_v1.sponsor_vault_custody_account_id`. Funding moves assets into
custody and credits only the exact program vault. The program record contains
one mandatory, immutable `payout_account`; creation rejects an account that is
not registered, and that account cannot be unregistered while the program is
not closed. `WithdrawFeeSponsorProgram` carries only the program, asset, and
amount: it has no caller-selected destination. Only the exact sponsor account
may authorize a withdrawal, never a program manager, role, or delegated
withdrawal token, and Core releases value only to the recorded payout account
in a paused or closing lifecycle state. One program cannot consume another
program's balance.

On Global, every sponsor asset must use the `Global` balance policy.
Staging, funding, lease registration and asset-policy migration preserve
that rule. An authority can pay a restricted PipelineGas asset directly
from the exact route bucket.

### Independent private data spaces

A signed child administrator foundation can activate
`iroha.dataspace.fee_sponsorship.v1` through the
[governed change process](runtime_upgrades.md#independently-governed-child-roots).
The catalog entry, route default, publication and scheduled change confer no
spending authority. During emergency containment new sponsored charges stop.
A child without this selection continues to require direct fees.

- New governed private deployments sign the `iroha.dataspace.fee_custody.v1`
  selection into H1. It rejects ordinary custody credits even before activation.
  A previously governed child can adopt the guard first and drain earlier
  deposits under the existing owner's authority. This grants no new right to
  debit a keyless account. A root lacking a signed administrator foundation,
  a distinct fee custody account or authority to clear a prior deposit cannot
  solve those omissions through a node configuration change.
- At cutover the signed private currency must be local and restricted. Its
  registered custody must be separate from the sink, free of ordinary funds,
  retail enrollment and conflicting escrow obligations. Sponsor records and
  receipt allocations must be empty except for drained closed records and
  immutable revision history where the governed successor permits them.
  A retail DAY asset requires customer identity and reserve handling
  incompatible with this fee account. It can
  be the payment principal when the fee currency is separate.
- The signed child owns a single World and one immutable fee currency.
  The existing vault and counter keys identify a program and definition
  within that World. Funding, queue holds, withdrawals and burns all use
  `AssetBalanceScope::Dataspace` with the signed child ID. Every charge
  checks the local physical balance and the program's own allocation.
  Only a typed deposit, verified charge or authorized payout can move that
  backing. No receipt lease, public vault, second gas charge or private
  claim exemption participates.
- The payout account must be the sponsor itself. A delegated manager cannot
  redirect funds or bind another account to the program's lifecycle. Pause
  or close the program before withdrawing its remaining balance.
- Only `EnrolledOnly` is allowed. A private allow rule can cover a Log,
  an individual payer-owned transfer of an exact local asset, or one direct
  `SettleAtomic` payment under `iroha.settlement` with an exact asset, one
  payer-owned movement and no escrow legs. Contract rules pin a live local
  address, code hash and nonempty entrypoint set. Multisig requires the
  enrolled contract-call selector. Opaque actions, generic multisig approvals,
  transfer batches and unbound IVM programs cannot authorize payment.
  Each operation is checked and any matching deny prevails. An
  `iroha.register` allow authorizes only a previously enrolled single-key
  signer registering itself as the sole instruction, with no controller,
  metadata, alias, UAID or opaque IDs in the account builder.
- A `private_payment` selector binds `wire_id`, `asset_definition_id`,
  `recipient` and an inclusive positive `max_amount`. It requires a single
  direct movement. A broader allow for the same wire and asset cannot
  coexist with a bounded allow. On a deny rule the selector refuses every
  payment to that recipient, whatever its amount: `max_amount` bounds only
  an allow. A `beneficiary_limit` selector on an allow
  rule sets a revision-wide `per_epoch` ceiling for one `beneficiary`, up to
  the ordinary beneficiary cap. Each identity can have one such limit.
  A limit alone authorizes no operation or enrollment.
- A private revision has at most 256 selectors. At most 16 private programs
  may schedule activation for one height. A derived index recovers due work
  from the canonical program rows. Quote and block application recheck
  remaining funding, enrollment, asset and contract bindings and containment.
  A failed due check clears the schedule and preserves the prior lifecycle.
  A higher revision may supersede an unscheduled stage.
- One immutable revision sets a single budget for the root currency.
  The per-transaction cap, block cap, program and beneficiary epoch caps,
  and reserve floor all apply on admission. Settlement repeats the checks
  and records the actual debit, including chargeable business failures.
  Counters are shared across revisions and re-enrollments. Epoch length
  stays fixed. Epoch number is `(height - 1) / epoch_length_blocks`. An
  idle root advances no windows. Each debit removes at most one expired
  block, program and beneficiary row before inserting the current rows,
  bounding rows per program by two plus peak distinct spenders in one epoch.
  Historical costs remain in the certified receipts. Each close attempt
  clears at most 64 counter rows. Repeat closing while the program remains
  `Closing`. After all programs have closed, all enrollments have been
  removed and every obligation has drained, the administrators can govern
  the whole instruction family back to custody protection. Closed program
  identifiers remain reserved.
- Fund the sponsor's own maintenance transactions separately. In particular,
  [AMX recovery](native_amx_relay.md) uses funded authority accounts. A
  private relay route requires a separate funded recovery key for Settle
  when Prepare funds are exhausted. Global handoffs use their own route.
  Provision for retries and rejections. Key isolation is enforced across
  configured routes. Other holders of the same key can still spend its funds.

#### Four-validator qualification

The [paid private sponsorship test](../integration_tests/tests/support/private_fee_sponsor.rs)
starts four validators from the signed genesis of an independent private data
space. The [run instructions](../integration_tests/README.md#running-tests)
cover both the standalone child and the same journey with a live Global parent.
The following heights describe these runs.

| Height | Verified outcome |
| --- | --- |
| 3–14 | The administrators scheduled the change at 3. All four validators attested and the root selected sponsorship at 14. An ordinary custody credit had already failed under the guard. |
| 15–16 | The sponsor funded 100,000 local units and scheduled revision 1. A pre-enrolled signer registered itself at 16 using that pinned revision. |
| 18–19 | The permitted transfer moved two units. A second transfer with insufficient principal was included and charged, leaving one unit with the payer. Wrong-recipient and over-limit requests failed admission. |
| 20 through the final tip | The 15-unit beneficiary limit survived revocation and re-enrollment. Two beneficiaries submitted concurrently at rollover. All four validators restarted and recovered the same final tip without a successor block. The spent limit still applied. |

Each validator supplied a genesis-verified history with five successful
sponsored inputs and one paid rejection. The authenticated fee receipts
totaled 33,522 units burned and the custody query returned 66,478.

#### Eight-validator parent anchoring

The [parent test](../integration_tests/tests/support/private_fee_sponsor/anchor.rs)
verified two disjoint four-validator committees. After child restart the owner
paid for the Global lease, registration of the signed child genesis and every
successive compact anchor. The child stayed idle. Each Global validator verified
the record writes against the certified child decisions and recovered the same
history and owner-paid receipts after parent restart.

Both runs used `d2d8339f75` on `aarch64-apple-darwin` with mandatory network
execution. The two rollover inputs occupied two child blocks on `release` and
one on `deploy`. Each additional child block required one more paid anchor.

| Validator profile | Child tip | Global tip | Global owner burn | Validator SHA-256 |
| --- | ---: | ---: | ---: | --- |
| `release` | 26 | 28 | 53.589241724 | `89b5233780b05631540ff873dea19f7f64e67655e8afe50326b58dafee5684d5` |
| `deploy` | 25 | 27 | 51.452934976 | `51ea8996ec7521e283d0d668893662718c05f22af0fc3805eb8344274fea1642` |

The digests identify the locally exercised validators. [Release admission](../docs/source/sumeragi_prebuilt_bundle.md#consumer-contract-and-qualification)
requires independently trusted manifests and a supported launch host.

### Pipeline gas

The committed `ivm_gas_tech_account_id`, `ivm_gas_accepted_assets` and
`ivm_gas_units_per_gas` parameters are the only pipeline fee authority. Missing
fields use protocol defaults. The receiver is a canonical encoded account, with
its carried prefix validated independently of node address settings; aliases
cannot change its identity. Views and block execution use one validated
projection, frozen from the predecessor for the entire block, so a committed
change applies to the next block. Node `[pipeline.gas]` settings are rejected.
Malformed committed fields fail validation or restoration rather than selecting
a local/default fallback. Core keeps the original parameters and their validated
fee and execution-limit projections in one MV value: commit, retained predecessor
and rollback move them together. Binary/JSON serialization commits only the original Parameters
layout; restore rebuilds the projection. Failed validation or a local decode
refusal changes neither value, and ordinary projection reads do not decode.

Governed `ivm_gas_units_per_gas` updates are validated atomically before they
enter consensus state. Asset identifiers must be canonical and unique, TWAPs
must be positive decimals, and liquidity/volatility labels must be known. A
zero `units_per_gas` remains valid when Nexus already settles gas through its
own component. Restoration validates all three fields before runtime use; a
malformed persisted snapshot is refused. Execution consumes the validated
predecessor projection and never refreshes it from transaction-local writes.

Receipt-lane spend leases are source locks. Only the program sponsor or a
delegate holding `CanManageFeeSponsorProgram` may register one. Registration
rejects future source heights, recomputes the proof's source-state commitment
from the authoritative exact program vault, permits at most one unexpired
lease per `(program, revision, asset, dataspace)` route, and rejects any live
aggregate whose unspent remainder would exceed that vault. Allocation submission
requires the program's existing permission and canonical native proof; no retired
node-local fee relay worker supplies monetary authority.
Registration has no fee exemption. Like any business rejection, a refused
registration pays for its actual work, including its transaction bytes and the
gas of verifying its proof. That gas is the committed ZK verification
schedule's proof base and six public inputs, plus one gas per eight proof-blob
bytes, the SCCP light-client rate. The schedule's own per-proof-byte rate is set
for small SNARK proofs; at that rate an ordinary FASTPQ proof alone would exceed
the shipped 1,680,000 block gas limit. Every ledger rule (lease binding, live route, scheduled activation and capacity) is
applied before the proof is verified, so those refusals perform no verification.
Resubmitting the stored payload in the block that stored it is a no-op without
verification; in a later block it is refused as a rebound lease. The verified statement's slot and transaction set must be the source
height and claim digest. Its roots are the proved transfer's own touched-balance
roots, not ledger state, so the proof does not by itself authenticate the
funding transfer.
Withdrawals must leave every unexpired lease remainder intact, and final close
waits until executed receipt usage has been merge-settled.

Verified allocation, executed-usage, and merge-settled-usage records are
native-authored consensus state. Contracts may read and enumerate their
canonical keys, but generic IVM state syscalls cannot create, overwrite, or
delete them; updates must pass through the validating native allocation and fee
settlement paths.

## Stock race terms

A Stock race moves small stakes and replays a large public input. Its fee
depends on the root's committed prices and the work and bytes charged.
`iroha_data_model::nexus` defines two governed records for a Global root.

- `stock_race_tariff` sets the instruction rate to 0.0001 XOR and the gas rate
  to 0.000000005 XOR. It keeps every other field of the current policy.
  With zero base and byte fees, the maximum replay charge is 0.0076 XOR.
  The helper refuses a policy if a replay can exceed the wallet limit or a
  full dispute can consume the 1 XOR a driver stands to win. The default
  genesis byte rate alone exceeds the wallet limit for a maximum-size replay.
- `stock_race_sponsor_revision` builds an `enrolled_only` program revision for
  Open, Join, Start, Checkpoint, Settle, Claim and Expire. Its budgets are whole
  races at the current rates. Forced dispute steps are left out, because a driver
  who stalls could otherwise spend the program's money.

The sponsor is an addition. A paused, empty or exhausted program never prevents
an account that pays its own fee from settling or claiming.

The lower tariff applies to every transaction on the root, not only to races. A
full block of gas also becomes cheap, so operators must judge that effect before
they enact it. Gas weights and block limits do not change.

`taira_stock_race_fees` prints the tariff, its exact rollback and the sponsor
revision from the body of `GET /v1/parameters`. It sends nothing. A revision can
be staged only after the Stock definitions are active, because the root must have
selected every instruction that the revision names.

## Reservations and settlement

Queue admission reserves the deterministic quoted maxima authorized by the signed
intent against ordinary authority balances or exact sponsor-program vault and budget
capacity. Existing receipt-lane sponsor allocations retain their native source-lock
and usage checks.
Reservations are released on every queue exit: routing or push failure,
rejection, expiry/culling, proposal removal, queue clearing, and commit.
Rechecks subtract existing reservations before admitting another transaction.
A sponsor hold counts against the next block and epoch budgets for as long as
its transaction waits, including after the height or epoch it was quoted for.

A wallet can directly sign a swap on the active reviewed
`dlmm_router::dlmm.universal` or `dlmm_pool::dlmm.universal` instance
without a trading role or transfer grant. The immutable root call authorizes
one input debit from the signer's global balance to the invoked subject.
The asset and quantity must match the signed direction and arguments.
Only the generic pool call `swap_exact_in` can use a partial amount.
Batches, triggers, attachments and nested invocations cannot use this
consent. Each new image requires review and a matching runtime pin.

A direct authority-paid sale of the quote asset into global network XOR
can cover the quoted fee shortfall from its output. The router accepts
`route_swap` with `input_is_base = 0` and `route_exact_in_quote`. The pool
accepts `swap_exact_in_quote` and `swap_exact_in` with the quote asset.
Admission checks the code hash, lifecycle, custody account, router pause
state where applicable, network XOR definition and spendable input.
All fee components must resolve to one global network XOR balance.
The signed limits and actual opening balance remain unchanged.

For such a call the queue holds the signed input once and permits one
pending sale relying on proceeds per authority. After the contract credits
the trader, normal fee settlement must succeed and leave at least the
opening XOR balance. A shortfall rejects the business overlay. The usual
rejection fee attempt can use only pre-swap funds and may itself fail
if those funds are insufficient. The queue limit bounds concurrent
requests locally and does not guarantee payment for rejected work.

Execution is ordered as reserve, execute the business payload, then settle:

- Admission, routing, configuration, and internal execution failures do not
  charge a fee.
- A business-level rejection after valid admission settles the deterministic
  actual work performed, bounded by the signed maxima.
- Successful execution settles the deterministic actual charge, never the
  reserved maximum, and releases the remainder.

There is no sender fallback. If a selected sponsor program is missing,
inactive, ineligible, disallows an operation, lacks budget, or lacks vault
capacity, the transaction is rejected with that sponsor error.

## Execution receipts

Native execution debits the authority or exact sponsor vault in its canonical fee
context. There is one execution path; the retired lane-relay-burn configuration and
unused worker configuration are removed.

An actual nonzero Nexus charge is retained in the exact Network
`TransactionResult` as its mandatory nullable `nexus_fee_receipt` field. The
binary result tuple always has three fields, and JSON always includes the key,
including explicit `null` when no charge was applied. The receipt participates
in the result hash and therefore in the executed output commitment. It binds
the original outer entrypoint, physical dataspace and lane, applying height,
actual authority or sponsor program and revision, signed asset/amount cap,
canonical payload length, metering inputs and actual amount. Settlement
records `Burn`, because the native charge reduces the payer or sponsor custody
balance and the corresponding supply of Global XOR or the private root's
currency. Reconciliation requires the actual receipt and its executed result.

The execution owner retains the fee overlay until its receipt-bearing terminal
output is funded. A business rejection whose diagnostic is too large retains
the same actual receipt with a bounded reason. If even that terminal cannot
fit, the carrier refuses before the charge is applied. Healthy successful-output
overflow drops the attempted business effects and fee together. Public receipt
shape checks bind the signed intent and arithmetic, but do not authenticate
execution, the applicable policy, FASTPQ coverage or finality; consumers must
verify the genuine executed carrier and its consensus commitment.

The first-release `NexusFeeReceipt` layout is closed and exact. Its
`program_revision` and `lease_id` slots are always encoded, using explicit
`null` when the corresponding binding is absent; omission and unknown fields
are rejected rather than interpreted as a pre-release receipt shape.

Block status exposes fee receipts and lane settlement commitments for audit and
reconciliation. Receipt amounts are canonical decimal strings, and fixed byte
arrays are exact-width uppercase hexadecimal in Norito JSON.

## Operator checklist

- Author the canonical root currency and custody in genesis and accepted PipelineGas
  assets in their existing committed parameters.
- Use Global assets for Global programs. Use the signed local currency for a
  governed private program and keep its custody separate.
- Create a program, stage an immutable revision, fund every budgeted asset,
  enroll beneficiaries, and schedule activation.
- Configure route defaults by exact program ID on Global. Enroll each private beneficiary.
- Grant allocation submitters `CanManageFeeSponsorProgram` only for their exact sponsor.
- Use `/v1/fees/quote` in clients and automation; do not manufacture maxima or
  encode fee controls in transaction metadata.
- Monitor stable rejection codes, queue reservations, vault capacity, budget
  windows, and settlement receipts.
- For receipt-backed lanes, verify the first post-activation protocol settlement
  before retiring any temporary external reconciler.


### Enrolled multisig contract calls

`EnrolledMultisigContractCall` permits only Native multisig `Propose` and
`Approve` operations. The submitting beneficiary and canonical registered
controller must both have explicit current enrollment in the same sponsor
program. Enrollment is controlled by that program's sponsor or its exact
registrar permission; an application can enroll newly commissioned controllers
without revising an account whitelist. Route-default eligibility alone does not
satisfy this selector.

The selected body must be the complete canonical `RegisterTrigger` then
`ExecuteTrigger` contract-call pair. Its authority, filter, one-shot action,
attempt identity, arguments, alias, current address/code binding and exact
allowed entrypoint are verified from Native types and World state. Extra,
nested, arbitrary native and raw IVM payloads do not match. Existing explicit
multisig selectors retain their account/operation semantics.

New proposal admission requires both pending and terminal keys to be absent.
An approval may use an exact earlier proposal in the same signed envelope, or
an exact live non-relayed pending proposal. Terminal, canceled, expired and
future pending records never authorize a new admission. At post-execution fee
settlement only, a standalone approval may use a `Finalized` terminal record
joined to the current signed entrypoint hash and block through both the Native
terminal-execution record and its successful `Executed` approval outcome.
Terminal state alone is insufficient. All typed decode/encoding resource
refusals remain deferred, and explicit deny rules, program/beneficiary budgets,
fee limits and isolated vault accounting still apply.
