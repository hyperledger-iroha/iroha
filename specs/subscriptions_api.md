# Trigger-Based Subscription API (Design)

This document defines a simple, real-world subscription model built on existing
Iroha primitives: AssetDefinitions, NFTs, metadata, and time triggers. It covers
both usage billing in arrears (e.g., cloud usage billed on the 1st) and fixed
advance billing (e.g., a flat monthly plan).

The model is application-layer: no new core data-model primitives are required.
All logic must remain deterministic across peers and hardware.

## Goals
- Support usage billing in arrears (bill the previous period on the first).
- Support fixed-price subscriptions billed in advance.
- Keep the on-chain model simple: one plan, one subscription record, one trigger.
- Keep computation deterministic (UTC time, integer math, no floats).

## Data Model Mapping
- Plan: AssetDefinition with metadata describing billing cadence and pricing.
- Subscription: NFT owned by the subscriber, storing live billing state.
- Billing trigger: time trigger that executes a shared IVM billing contract.
- Usage accumulator: subscription metadata updated by a by-call contract.
- Optional invoice: `subscription_invoice` metadata stored on the subscription NFT for the latest attempt (apps can mint separate invoice NFTs if they need a full history).

Scheduled billing triggers may also opt into the core time-trigger retry policy.
In v1 this is a fixed-delay retry keyed off committed block timestamps, limited
to one outstanding retry stream per trigger, with no backoff. While a retry is
pending, missed periodic billing ticks are dropped rather than replayed, and an
exhausted retry budget unregisters the trigger.

## Canonical Metadata Schemas (Norito JSON)
The schema types are defined in `crates/iroha_data_model/src/subscription.rs` and
match the JSON layouts below (Norito JSON).

### Plan (AssetDefinition metadata key: `subscription_plan`)
```json
{
  "subscription_plan": {
    "provider": "<i105-account-id>",
    "billing": {
      "cadence": {
        "kind": "monthly_calendar",
        "detail": {
          "anchor_day": 1,
          "anchor_time_ms": 0
        }
      },
      "bill_for": { "period": "previous_period", "value": null },
      "retry_backoff_ms": 86400000,
      "max_failures": 3,
      "grace_ms": 604800000
    },
    "pricing": {
      "kind": "usage",
      "detail": {
        "unit_price": "0.024",
        "unit_key": "compute_ms",
        "asset_definition": "usd#pay"
      }
    }
  }
}
```

Fixed-price plans use:
```json
{
  "subscription_plan": {
    "provider": "<i105-account-id>",
    "billing": {
      "cadence": {
        "kind": "monthly_calendar",
        "detail": {
          "anchor_day": 1,
          "anchor_time_ms": 0
        }
      },
      "bill_for": { "period": "next_period", "value": null },
      "retry_backoff_ms": 86400000,
      "max_failures": 3,
      "grace_ms": 604800000
    },
    "pricing": {
      "kind": "fixed",
      "detail": {
        "amount": "120",
        "asset_definition": "usd#pay"
      }
    }
  }
}
```

### Subscription (NFT content key: `subscription`)
```json
{
  "subscription": {
    "plan_id": "aws_compute#commerce",
    "provider": "<i105-account-id>",
    "subscriber": "<i105-account-id>",
    "status": { "status": "active", "value": null },
    "current_period_start_ms": 1730419200000,
    "current_period_end_ms": 1733011200000,
    "next_charge_ms": 1733011200000,
    "failure_count": 0,
    "usage_accumulated": {
      "compute_ms": "129600000"
    },
    "billing_trigger_id": "sub-6f3a9c"
  }
}
```

### Billing trigger metadata

The `subscription_ref` value has type
`iroha_data_model::subscription::SubscriptionTriggerRef`. A second key,
`subscription_binding_<digest>`, has the JSON value `true`. Compute the
suffix by formatting `iroha_crypto::Hash::new` over the UTF-8 bytes of the
canonical subscription NFT ID, including its domain. The billing callback
preserves both keys when rescheduling.
```json
{
  "subscription_ref": {
    "subscription_nft_id": "sub-6f3a9c$subscriptions.universal"
  },
  "subscription_binding_<digest>": true
}
```

### Optional invoice (subscription NFT content key: `subscription_invoice`)
The billing syscall updates the subscription NFT with the latest invoice attempt.
```json
{
  "subscription_invoice": {
    "subscription_nft_id": "sub-6f3a9c$subscriptions",
    "period_start_ms": 1730419200000,
    "period_end_ms": 1733011200000,
    "attempted_at_ms": 1733011200000,
    "amount": "31.104",
    "asset_definition": "usd#pay",
    "status": { "status": "paid", "value": null },
    "tx_hash": "..."
  }
}
```
`tx_hash` is optional; `subscription_bill()` leaves it null so off-chain indexers can populate it later.

## Cadence and Period Rules (Deterministic UTC)
Norito tagged enums encode unit variants as `{ <tag>: <variant>, value: null }` and data variants as
`{ kind: <variant>, detail: { ... } }`.

`cadence.kind` options:
- `monthly_calendar`: true calendar months (UTC).
- `fixed_period`: fixed millis period (e.g., 30 days) for simplified plans.

Monthly calendar rules:
- Use UTC only; no locale time zones.
- If `anchor_day` is greater than the number of days in the month, clamp to
  the last day of the month.
- `anchor_time_ms` is the time-of-day in milliseconds from 00:00 UTC.
- Period boundaries are derived from calendar month starts with the anchor.
- Use `iroha_primitives::calendar` helpers to keep month math deterministic.

Period semantics:
- `bill_for.period = previous_period`:
  - Charge for `[current_period_start_ms, current_period_end_ms)`.
  - Charge time is `next_charge_ms` which equals the start of the next period.
- `bill_for.period = next_period`:
  - Charge for the upcoming period `[next_start, next_end)`.
  - On success, set `current_period_*` to that next period.

## Billing Trigger Execution (IVM contract)

For the canonical one-shot billing program without a trigger retry policy,
Core matches the later of the signed charge time and the ledger registration
time. A draft signed late or a renewal calculated during a delayed payment
can therefore match the first eligible interval after registration. The
original scheduled time still determines accounting and cadence. Registration
cannot cause a same-block invocation, reopen a previously eligible interval,
or multiply the charge count by the number of elapsed periods. Per-block
invocation limits still apply. An owner-declared native progress allowance
expires with that registration. Renewals preserve the NFT binding and require
ordinary transaction-driven blocks. The callback cannot renew the allowance.

If the block limit excludes a due canonical one-shot, Core records the
block timestamp in the registration's reserved `__billing_deferred_at_ms`
metadata. That timestamp starts the next right-open interval. Each further
capacity deferral advances this boundary without spending an attempt or
changing the invoice, signed schedule or usage accumulator. Due retries
retain priority. Deferred bills follow in order of first eligible time,
then trigger ID. New matches follow in trigger ID order. A sustained stream
of due retries can still delay payment.

Only the frozen Time phase can move the boundary. An actual invocation,
including a rejection or an output-limit failure, leaves no future match
for the old date. Cancellation, replacement and renewal never transfer the
boundary to another registration. Ordinary one-shots, periodic ticks,
`PreCommit` actions and explicit trigger retry policies keep their own
matching rules. Usage billing consumes the quantity accumulated at execution,
including usage recorded while the bill waited. Check committed execution
results and invoice history before preparing any manual replacement.

The billing trigger runs a shared IVM bytecode contract with these steps:
1. Load subscription NFT and plan metadata.
2. Reject `paused/canceled/suspended` subscriptions; allow `active` and `past_due` billing retries.
3. Compute the billable period based on `bill_for` and cadence.
4. Compute amount:
   - `pricing.kind = fixed`: amount from `pricing.detail.amount`.
   - `pricing.kind = usage`: `usage_accumulated[pricing.detail.unit_key] * pricing.detail.unit_price`.
5. Transfer `amount` of `asset_definition` from subscriber to provider.
6. On success:
   - Reset usage accumulator (if usage-based).
   - Advance period boundaries and `next_charge_ms`.
   - Set `failure_count = 0`.
   - Update `subscription_invoice` on the subscription NFT with `status = paid`.
7. On failure:
   - Increment `failure_count`.
   - Set `status = past_due` if beyond `grace_ms`.
   - Reschedule `next_charge_ms = now + retry_backoff_ms`.
   - Update `subscription_invoice` on the subscription NFT with `status = failed`.
8. If `failure_count >= max_failures`, set `status = suspended` and stop.

Implementation note: the shared contract is a thin wrapper around IVM helpers
(`subscription_bill()`), which uses trigger metadata `subscription_ref` and
Norito-encoded subscription metadata to perform deterministic billing, retries,
and trigger rescheduling without leaking non-determinism into bytecode.
Sample Kotodama wrappers live in
`crates/kotodama_lang/src/samples/subscription_billing_trigger.ko` and
`crates/kotodama_lang/src/samples/subscription_usage_recorder.ko`.

## Usage Recording (Simple and Permissioned)
Usage is recorded by a by-call trigger or a small IVM contract:
- Input: subscription NFT id, `unit_key`, `delta`.
- Action: increment `usage_accumulated[unit_key]` deterministically.
- Authorization: provider account must hold `CanExecuteTrigger` for the usage
  recorder trigger owned by the subscriber.

### Usage recording payload (trigger args)
Schema type: `iroha_data_model::subscription::SubscriptionUsageDelta`.
```json
{
  "subscription_nft_id": "sub-6f3a9c$subscriptions",
  "unit_key": "compute_ms",
  "delta": "3600000"
}
```

The usage recorder contract calls `subscription_record_usage()` which parses
the args payload and updates the subscription metadata.

## Authority Model (Simple Default)
Default:
- Billing trigger authority = subscriber.
- Usage recorder trigger authority = subscriber; provider granted
  `CanExecuteTrigger` to record usage. The recorder compares the complete
  subscription NFT ID in the event with the ID in its program before it
  records a delta. A different NFT with the same owner or unit cannot be
  substituted. This also applies when a caller selected the trigger ID.

Alternative:
- Billing agent account owns the billing trigger and receives explicit
  `CanTransferAsset` grants from the subscriber. Use only if needed.

## Torii API Surface
- `POST /v1/subscriptions/plans` - build an unsigned plan-registration transaction.
- `GET /v1/subscriptions/plans` - list plans by provider.
- `POST /v1/subscriptions` - build an unsigned subscription-creation draft.
- `GET /v1/subscriptions` - list subscriptions with optional filters.
- `GET /v1/subscriptions/{subscription_id}` - fetch one subscription.
- `POST /v1/subscriptions/{subscription_id}/pause` - build an unsigned pause draft.
- `POST /v1/subscriptions/{subscription_id}/resume` - build an unsigned resume draft.
- `POST /v1/subscriptions/{subscription_id}/cancel` - build an unsigned cancellation draft.
- `POST /v1/subscriptions/{subscription_id}/keep` - build an unsigned keep-active draft.
- `POST /v1/subscriptions/{subscription_id}/usage` - build an unsigned usage transaction.
- `POST /v1/subscriptions/{subscription_id}/charge-now` - build an unsigned charge-now draft.

### Visibility of reads

The five reads (both lists, both queries and the single subscription) accept an optional
canonical account signature and use the data space visibility of the other collections. A
subscription is visible when the caller may read the data space of its NFT's domain; a plan is
visible when the caller may read the home of its asset definition. Without a signature, only
public data spaces are visible. The signature of an account that holds
`CanReadRestrictedDataspace` for a data space, or `CanReadAllLedgerData`, adds the rows it may
read.

Rows that are not visible are left out of pages, totals, aggregates and cursors. A single
subscription that is not visible gets the same `404` as an ID that was never registered or an NFT
that is no subscription. If a visible subscription uses a plan that is not visible, `plan` is null.

The routes that prepare a transaction are signed and do not filter by data space, because the
ledger does not ask for a read grant when the transaction executes. Creation checks the caller's
permissions for the NFT before it reads the plan or a trigger ID. The owner actions give one
refusal for a subscription that does not exist and for one that belongs to another account.

### POST /v1/subscriptions/plans
Validates and prepares a plan-registration transaction. `authority` must match
`plan.provider`; Torii never receives a private key and does not submit the draft.
```json
{
  "authority": "<i105-account-id>",
  "plan_id": "aws_compute#subscriptions",
  "plan": { "provider": "<i105-account-id>", "billing": { "...": "..." }, "pricing": { "...": "..." } }
}
```
Response:
```json
{
  "submitted": false,
  "plan_id": "aws_compute#subscriptions",
  "transaction_payload_b64": "<canonical padded-base64 TransactionPayload>",
  "signing_message_b64": "<padded-base64 HashOf<TransactionPayload>>"
}
```

### GET /v1/subscriptions/plans and POST /v1/subscriptions/plans/query

Plans use the shared [collection query contract](torii/collection_queries.md):
`filter`, `sort`, `select`, `limit`, `cursor`, and `include_total`. The POST body
also accepts `aggregate`. Filter `provider` with an exact canonical I105 account
id; resolve aliases separately through their authenticated route.

Rows expose `id`, `provider`, `billing`, and `pricing` directly, ordered by `id`
unless `sort` is supplied. The response is one canonical page:

```json
{"items":[{"id":"<plan asset definition id>","provider":"<I105>","billing":{},"pricing":{}}],"next_cursor":null,"total":1}
```

`total` is present only for `include_total=true`. Continue with `next_cursor`;
there are no offset or count-mode controls.

### POST /v1/subscriptions
Validates a subscription mutation and returns canonical framed instructions for the named
`authority` to sign locally. Torii does not accept a private key, sign a transaction, enqueue the
draft, or mutate subscription state. `authority` is the subscriber encoded in the projected NFT
state.
```json
{
  "authority": "<i105-account-id>",
  "subscription_id": "sub-6f3a9c$subscriptions",
  "plan_id": "aws_compute#subscriptions",
  "billing_trigger_id": "optional",
  "usage_trigger_id": "optional",
  "first_charge_ms": 1704067200000,
  "grant_usage_to_provider": true
}
```
Defaults:
- `billing_trigger_id` and `usage_trigger_id` are derived when omitted using
  `sub_bill_<hash>` and `sub_usage_<hash>` (BLAKE2b of the subscription id).
- `first_charge_ms` defaults to the next cadence boundary:
  - Monthly cadence: next anchor at or after the current network time.
  - Fixed period: `now` for `bill_for=next_period`, `now + period_ms` for `previous_period`.
- Billing and usage trigger IDs must be distinct and available at registration.
- `grant_usage_to_provider` defaults to `true` (usage plans only).
Response:
```json
{
  "version": 1,
  "authority": "<i105-account-id>",
  "action": "create",
  "subscription_id": "sub-6f3a9c$subscriptions",
  "plan_id": "aws_compute#subscriptions",
  "billing_trigger_id": "sub_bill_<hash>",
  "usage_trigger_id": "sub_usage_<hash>",
  "first_charge_ms": 1704067200000,
  "provider_usage_grant_included": true,
  "resulting_subscription": {
    "plan_id": "aws_compute#subscriptions",
    "provider": "<provider-i105-account-id>",
    "subscriber": "<i105-account-id>",
    "status": { "status": "active", "value": null },
    "current_period_start_ms": 1704067200000,
    "current_period_end_ms": 1706745600000,
    "next_charge_ms": 1704067200000,
    "cancel_at_period_end": false,
    "cancel_at_ms": null,
    "failure_count": 0,
    "usage_accumulated": {},
    "billing_trigger_id": "sub_bill_<hash>"
  },
  "tx_instructions": [
    { "wire_id": "<registered-instruction-id>", "payload_hex": "<lowercase-framed-hex>" }
  ]
}
```
The caller must verify `version`, `authority`, `action`, the returned identifiers and projected
state, reconstruct a transaction with exactly `tx_instructions`, sign it locally under
`authority`, and submit it through the normal transaction pipeline.

### GET /v1/subscriptions and POST /v1/subscriptions/query

Subscriptions use the same `ListQuery` and `Page` contract as plans. Filter fields
include `owned_by`, `provider`, `status`, `plan_id`, and the subscription state
fields. `status` is one of `active`, `paused`, `past_due`, `canceled`, `suspended`.
Rows flatten the subscription state alongside `id`, `owned_by`, `invoice`, and
`plan`; the default order is `id`. The response always includes `items` and
`next_cursor`, and includes `total` only when requested.

```json
{"filter":{"op":"eq","args":["status","active"]},"limit":50,"include_total":true}
```

The CLI uses shared collection flags, for example
`iroha app subscriptions subscription list --filter 'status = "active"' --all`.

### GET /v1/subscriptions/{subscription_id}
Returns the subscription state, latest invoice (if any), and plan metadata (if present and
[visible](#visibility-of-reads)), or `404` if the caller sees no such subscription.

### Owner action revisions

Creation adds the NFT metadata key `subscription_live_0` with JSON value
`true`. An open subscription has one owner revision. Its key is
`subscription_live_<n>` or `subscription_pause_<n>`, where `n` is a canonical
decimal `u64`. A paused row requires the pause key. Missing, duplicate or
inconsistent keys prevent Torii from preparing an action.

Sign and submit the complete ordered instruction list in a single transaction.
Torii registers a one-shot by-call guard, removes the exact owner revision,
then executes the guard under the subscriber's authority. The guard reads
the subscriber's NFTs with an exact ID filter. It compares the canonical
response to the entire expected NFT after revision removal, including the
owner, subscription, usage, invoice and any other metadata. In that same
invocation it writes only the proposed subscription row. Successful execution
consumes the guard. Failure rolls back registration, revision removal and
all other transaction effects.

The transaction then installs the next owner revision before any billing
trigger changes. Only pause creates a pause key. Only a paused subscription
can resume. Immediate cancellation consumes the revision without a successor,
even at the maximum counter value. A second draft based on that revision
fails at removal. Pausing again cannot make an earlier resume valid.

The authority must own the NFT and be the recorded subscriber. Creation,
resume and charge-now require the provider to own the plan. Resume and
charge-now must keep the enrolled provider. Pause, resume and charge-now
reject an outstanding retry, including a failed invoice, nonzero failure
count or past-due status. This also protects the retry during the grace
period. Immediate cancellation remains available. Torii checks
the authority, reference, binding and executable on an existing billing
trigger before including it in an action.

A draft removes the NFT-specific trigger key before unregistering or replacing
the trigger. Keep and period-end cancellation remove and immediately restore
that key, preserving the schedule. Both metadata operations emit events. If
the trigger has closed or a different subscription has reused its ID, removal
fails and the transaction rolls back. A paused subscription can be canceled
immediately without disturbing another subscription that reused its ID.
Resume requires the ID to be free or still bound to the same subscription.

Billing and usage callbacks retain the owner revision. A callback that
changes the NFT invalidates an outstanding owner draft even when the trigger
binding survives. After rejection fetch the current state and review a newly
prepared draft. The Rust and JavaScript clients check the one-shot action,
its program and write, and its invocation before returning a draft.

The guard binds the complete NFT. An unrelated metadata change also requires
a fresh draft. The NFT and proposed write must fit the IVM program and
transaction limits. The account query consumes execution resources according
to the subscriber's holdings. Earlier signed instruction lists that omit
these checks do not acquire them retroactively.

### Subscriber permissions

A subscriber registering a subscription outside a domain they own needs
`CanRegisterNft` for the domain and `CanModifyNftMetadata` for the exact
subscription NFT. Direct and role grants both qualify. Existing subscriptions
need metadata rights for owner actions, even if the subscriber owns the NFT.
Torii checks these permissions when preparing a draft. Core checks them
again when the signed instructions execute.

### POST /v1/subscriptions/{subscription_id}/pause
```json
{ "authority": "<i105-account-id>" }
```
Returns a draft that projects `status=paused` and unregisters the billing trigger when it exists.

### POST /v1/subscriptions/{subscription_id}/resume
```json
{ "authority": "<i105-account-id>", "charge_at_ms": 1704067200000 }
```
Returns a draft that projects `status=active`, resets `failure_count`, recomputes the current
period, and re-schedules billing.
`charge_at_ms` follows the same defaults as `first_charge_ms` when omitted.

### POST /v1/subscriptions/{subscription_id}/cancel
```json
{
  "authority": "<i105-account-id>",
  "cancel_mode": { "mode": "immediate", "value": null }
}
```
or
```json
{
  "authority": "<i105-account-id>",
  "cancel_mode": { "mode": "period_end", "value": null }
}
```
`cancel_mode` is required; string aliases and omitted-mode defaults are not accepted. `immediate`
projects `status=canceled` and unregisters the billing trigger. `period_end` keeps the subscription
active until the current period ends, then stops future billing without charging the next period.

### POST /v1/subscriptions/{subscription_id}/keep
```json
{ "authority": "<i105-account-id>" }
```
Returns a draft that clears `cancel_at_period_end` and keeps the subscription active for future
billing cycles. Returns an error if the subscription is not scheduled to cancel at period end.

All five action-draft routes use this envelope. The instruction list is abbreviated.
```json
{
  "version": 1,
  "authority": "<i105-account-id>",
  "action": "pause",
  "subscription_id": "sub-6f3a9c$subscriptions",
  "details": {
    "billing_trigger_id": "sub_bill_<hash>",
    "billing_trigger_operation": "unregister",
    "effective_charge_ms": null,
    "cancel_mode": null,
    "resulting_subscription": { "...exact SubscriptionState fields...": "..." }
  },
  "tx_instructions": [
    { "wire_id": "<registered-instruction-id>", "payload_hex": "<lowercase-framed-hex>" }
  ]
}
```
`action` is exactly one of `pause`, `resume`, `cancel`, `keep`, or `charge_now`.
`billing_trigger_operation` is exactly one of `none`, `register`, `unregister`, or `replace`.
`effective_charge_ms` is non-null only for `resume` and `charge_now`; `cancel_mode` is non-null
only for `cancel`. Draft generation never signs, queues, or commits these instructions.

### POST /v1/subscriptions/{subscription_id}/usage
```json
{
  "authority": "<i105-account-id>",
  "unit_key": "compute_ms",
  "delta": "3600000",
  "usage_trigger_id": "optional"
}
```
Prepares an `ExecuteTrigger` transaction carrying `SubscriptionUsageDelta`.
`delta` must be non-negative. The response is an unsigned draft with
`submitted: false`, `subscription_id`, `transaction_payload_b64`, and
`signing_message_b64`; the caller validates, signs, and submits it locally.

### POST /v1/subscriptions/{subscription_id}/charge-now
```json
{ "authority": "<i105-account-id>", "charge_at_ms": 1704067200000 }
```
An explicit `charge_at_ms` sets both the accounting time and the one-shot
schedule. Delayed registration follows the billing rule above. With no
timestamp the draft uses the current network time for accounting and a
`PreCommit` trigger with `Exactly(1)` for execution. This allows the first
eligible block after registration to invoke billing even if signing took
longer than one block. The trigger cannot produce a block on an idle chain.
A failed execution can be attempted again until one invocation succeeds.
Ordinary billing then schedules the next payment or retry.

## Rust SDK and CLI

The canonical HTTP records live in `iroha_torii_shared::subscriptions` and are
consumed directly by Torii. List reads use `client.list_page(...)` or `client.list(...)`
with `Collection::SubscriptionPlans` or `Collection::Subscriptions` and a `ListQuery`.
A single subscription uses `client.subscriptions().get(...)`. These client reads are unsigned and
see public data spaces only; `account.list_page(...)`, `account.list(...)` and
`account.subscriptions().get(...)` sign the same reads.
Account-bound preparation uses `account.subscriptions().prepare_plan(...)`,
`.prepare(...)`, `.prepare_pause(...)`, `.prepare_resume(...)`,
`.prepare_cancel(...)`, `.prepare_keep(...)`, `.prepare_charge(...)`, and
`.prepare_usage(...)`. Every network method is asynchronous.

All preparation operations return one typed `iroha::subscriptions::SubscriptionDraft`.
It contains the bound network/account, the exact operation and resources, and
existing data-model transaction material: either a decoded `TransactionPayload`
or a list of decoded `InstructionBox` values. Plan and usage drafts preserve the
server's exact payload and verify its signing-message hash. Instruction drafts
require explicit local fee selection and transaction preparation. Drafts never
establish submission or finality. The Rust SDK checks each registered
trigger's complete program, including the subscription NFT bound into the
usage recorder or the snapshot and permitted transition of an owner update. Review the proposed
state and the complete ordered list before signing.

The explicit blocking capability uses the same implementation and one owned
runtime: `iroha::blocking::Client::list_page()` for pages, `.subscriptions().get()` for one state, and
`iroha::blocking::AccountClient::subscriptions()` for preparation. A blocking
call from a Tokio runtime returns a typed error.

CLI preparation uses the configured signing account. Preparation commands emit
typed unsigned drafts, and do not accept account or private-key overrides:

```bash
iroha --config client.toml app subscriptions plan prepare \
  --plan-id '<canonical-asset-definition-id>' --plan-json plan.json
iroha --config client.toml app subscriptions plan list \
  --filter 'provider = "<canonical-account-id>"' --limit 10 --include-total
iroha --config client.toml app subscriptions subscription prepare \
  --subscription-id 'sub-001$subscriptions.universal' \
  --plan-id '<canonical-asset-definition-id>'
iroha --config client.toml app subscriptions subscription pause \
  --subscription-id 'sub-001$subscriptions.universal'
iroha --config client.toml app subscriptions subscription resume \
  --subscription-id 'sub-001$subscriptions.universal' --charge-at-ms 1700000000000
iroha --config client.toml app subscriptions subscription cancel \
  --subscription-id 'sub-001$subscriptions.universal' --mode period-end
iroha --config client.toml app subscriptions subscription keep \
  --subscription-id 'sub-001$subscriptions.universal'
iroha --config client.toml app subscriptions subscription charge-now \
  --subscription-id 'sub-001$subscriptions.universal'
iroha --config client.toml app subscriptions subscription usage \
  --subscription-id 'sub-001$subscriptions.universal' \
  --unit-key compute_ms --delta 3600000
```

Cancellation requires an explicit `--mode immediate` or `--mode period-end`.
Only resume and charge-now accept `--charge-at-ms`. Public lists use shared
collection controls and return `Page` envelopes.

## Query Patterns
Listings use the [Torii collection endpoints](torii/collection_queries.md);
signed `/v1/query` refuses filtered iterable queries.
- List subscriptions for an account:
  - `GET /v1/nfts?filter=owned_by = "<account>" and exists(metadata.subscription)`
    (NFT rows expose their content as `metadata.*`).
- List plans for a provider:
  - `GET /v1/assets/definitions?filter=metadata.subscription_plan.provider = "<account>"`.

## Events and Telemetry
- Billing trigger completion events: subscribe to `TriggerCompletedEvent` and filter by the billing trigger id for a subscription.
  - Rust helper: `TriggerCompletedEventFilter::new().for_trigger(trigger_id)`
- Usage recorder events: `ExecuteTriggerEvent` for usage trigger invocations.
- Prometheus metrics:
  - `iroha_subscription_billing_attempts_total{pricing="fixed|usage"}`
  - `iroha_subscription_billing_outcomes_total{pricing="fixed|usage",result="paid|failed|suspended|skipped"}`

## Examples

### Usage billing in arrears (AWS-style)
- Plan: `monthly_calendar`, `bill_for = previous_period`.
- Usage accumulates during November.
- Billing trigger fires Dec 1 00:00 UTC and charges for November usage.

### Fixed monthly in advance (ChatGPT-style)
- Plan: `monthly_calendar`, `bill_for = next_period`, `amount = 120`.
- Trigger fires on the first and charges for the upcoming month.

## Determinism Checklist
- All times are UTC; month math is pure integer logic.
- Amounts are `Quantity` strings; no floating point arithmetic.
- No environment toggles; all behavior is configured via metadata and config.
