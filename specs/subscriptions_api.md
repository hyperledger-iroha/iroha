# Trigger-Based Subscription API (Design)

This document defines a simple, real-world subscription model built on existing
Iroha primitives: AssetDefinitions, NFTs, metadata, and time triggers. It covers
both usage billing in arrears (e.g., cloud usage billed on the 1st) and fixed
advance billing (e.g., a flat monthly plan).

The model is application-layer: no new core data-model primitives are required.
All logic must remain deterministic across peers and hardware.

## Billing release blocker

The interface profile can assign a funded retry to the wrong period. The
[host](../crates/iroha_core/src/smartcontracts/ivm/host.rs) stores the retry
time in `next_charge_ms` and then uses that time to compute the invoice window,
the next due date and the grace deadline. For example, a 1,000 ms fixed plan
billed in arrears at 10,000 ms fails at 10,001 ms. After a 500 ms backoff a
funded retry bills 9,501–10,501 ms and schedules 11,501 ms. The original
period was 9,000–10,000 ms and the next due date was 11,000 ms.

The [fixed-price profile](#fixed-price-billing-under-the-selected-subscription-profile)
keeps the original due date and the retry wake separate. Its definition
requires explicit selection. Existing callbacks and usage billing still need
qualification under the [governed change and obligation rules](live_runtime_upgrades.md).
Closed-period usage and its agreed price must survive new usage, retries and
restart before automatic billing can be released.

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

### Billing trigger (Trigger action metadata key: `subscription_ref`)
Schema type: `iroha_data_model::subscription::SubscriptionTriggerRef`.
```json
{
  "subscription_ref": {
    "subscription_nft_id": "sub-6f3a9c$subscriptions"
  }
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

## Fixed-price billing under the selected subscription profile

A governed change set can activate `iroha.ivm.subscription_billing.v1` on the
global root. These generic callbacks have no contract address. Create, resume
and charge-now drafts require the committed global scope. Independent
data space roots require address-bound execution and cannot use these callbacks.
The release catalog publishes its ABI V1 definition separately. Publishing it
leaves the initial selection and registered callbacks unchanged. A new fixed
subscription or a clean, owner-signed resume on a selecting root uses the
[exact billing program](ivm_header.md). Usage billing keeps its own callback.

The subscriber signs a future one-shot with the derived `sub_fixed_<hash>` ID.
Create and resume drafts carry `subscription_plan` alongside `subscription_ref`
in the signed trigger metadata. The Rust SDK checks the exact callback bytes,
the complete plan and the initial billing window, recomputes the ID and exposes
the terms through `SubscriptionDraft::fixed_plan()` for review before signing.
An explicit ID must match. A fixed draft cannot include a usage trigger or grant.
The ID binds the NFT, subscriber, plan identifier and terms, current period,
nominal due date, wake and failure count. Plan ownership must still match the
provider at execution. Fixed prices, retry backoff and maximum failures must
be positive. Monthly boundaries use the plan's calendar anchor.

On insufficient funds the row retains its original `next_charge_ms`. Only the
replacement trigger wakes at the attempt time plus the backoff. The original
due date determines the grace deadline. The retry checks the failed invoice's
NFT, amount, asset, period and attempt time. A successful charge queues
`SettleAtomic`, the paid invoice, updated row and trigger changes in one callback.
The subscriber's settlement reference derives from the NFT and nominal due
date. A second carrier cannot charge that occurrence again. A retry clock
overflow, exhausted failure limit or already overdue successor suspends the
subscription without installing a stale one-shot.

Pause, resume and charge-now drafts refuse an unresolved failure, even during
grace. Charge-now cannot replace the governed fixed callback. A resume cannot
downgrade its profile or change providers. Clear a scheduled period-end
cancellation before pausing a fixed subscription. A fixed resume requires
a paused row with no live trigger or pending cancellation.

When the subscriber requests period-end cancellation before an advance charge,
the first payment keeps the subscription active through the paid period.
A failed attempt can still retry within that period. At or after the cutoff,
an advance callback closes the subscription without a debit, even if the first
attempt or a retry was scheduled earlier. Any previous invoice and settlement
receipt remain unchanged. Billing in arrears still charges the completed period
at its end.

Period-end cancellation and Keep retain the live fixed trigger. Their final
instruction reasserts its `subscription_ref` with the same NFT ID. Submit all
instructions in one transaction. If a payment or retry changed the trigger ID
after drafting, the missing trigger rejects the transaction and the new row
and invoice survive. This write emits the usual trigger metadata event and
does not replace the trigger. Immediate cancellation removes the live trigger
when present. Activation does not migrate pending invoices or repair existing
callbacks.

## Billing trigger under the interface profile

The interface profile runs the following steps for its existing subscriptions and usage plans.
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
  `CanExecuteTrigger` to record usage.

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
- For the selected fixed profile omit `billing_trigger_id` or provide its exact derived
  value. Choose a future `first_charge_ms` when the default would be immediate.
  The same rule applies to `charge_at_ms` on resume.
- For the interface profile, `billing_trigger_id` and `usage_trigger_id` are derived when omitted using
  `sub_bill_<hash>` and `sub_usage_<hash>` (BLAKE2b of the subscription id).
- `first_charge_ms` defaults to the next cadence boundary:
  - Monthly cadence: next anchor at or after the current network time.
  - Fixed period: `now` for `bill_for=next_period`, `now + period_ms` for `previous_period`.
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
Returns the subscription state, latest invoice (if any), and plan metadata (if present).

### POST /v1/subscriptions/{subscription_id}/pause
```json
{ "authority": "<i105-account-id>" }
```
The draft writes `status=paused`, advances the NFT revision to a paused key
and unregisters the billing trigger when present. A fixed mandate requires
its live trigger.

### POST /v1/subscriptions/{subscription_id}/resume
```json
{ "authority": "<i105-account-id>", "charge_at_ms": 1704067200000 }
```
The draft writes the active row, consumes the paused revision and installs
the next live revision before scheduling billing. It resets `failure_count`
and recomputes the current period.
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

### Owner action revisions

Create registers the NFT with `subscription_live_0` set to JSON `true`.
The NFT carries one owner revision, named `subscription_live_<n>` or
`subscription_pause_<n>` using canonical unsigned decimal notation. A missing,
ambiguous or inconsistent revision prevents a new action draft. The live key
tracks the owner's last action. Automatic callbacks leave it unchanged, even
if a failed payment suspends billing.

Submit the complete draft in one transaction. Pause, resume, cancel, Keep
and charge-now write the row and remove the exact revision key. The third
instruction writes the next revision with value `true`, followed by any
trigger operations. Only pause writes a paused revision. Immediate cancellation
consumes the current revision without a successor, including at the maximum
counter value. The counter never wraps.

Whichever draft commits first consumes the key. A competing draft then fails
at removal and rolls back its row update. This also prevents a second signed
pause from recreating a spent revision after a resume at the same due date.

Period-end cancellation and Keep require a live billing trigger in both
profiles. Torii checks its owner, NFT reference and callback program. For an
interface callback it compares the full program using the cycle limit recorded
at registration. Both drafts report `billing_trigger_operation=none` and end
with a metadata write that reasserts `subscription_ref` for the same NFT.
The Rust SDK checks that exact last instruction before signing.

Automatic closure removes the trigger while retaining the owner revision.
A previously signed Keep then fails at the trigger write, rolling back both
the row and revision changes. The canceled status and invoice survive.
Ordinary interface payments can reuse the same trigger ID, so this check
alone cannot detect every intervening payment.

### POST /v1/subscriptions/{subscription_id}/keep
```json
{ "authority": "<i105-account-id>" }
```
Returns a draft that clears `cancel_at_period_end` and keeps the subscription active for future
billing cycles. Returns an error if the subscription is not scheduled to cancel at period end.

All five action-draft routes return this exact envelope:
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
For an eligible interface-profile subscription this updates `next_charge_ms` and re-registers the billing trigger to execute at
`charge_at_ms` (defaults to current network time when omitted).

## Rust SDK and CLI

The canonical HTTP records live in `iroha_torii_shared::subscriptions` and are
consumed directly by Torii. List reads use `client.list_page(...)` or `client.list(...)`
with `Collection::SubscriptionPlans` or `Collection::Subscriptions` and a `ListQuery`.
A single subscription uses `client.subscriptions().get(...)`.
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
establish submission or finality. Executable programs in instruction drafts
remain available for explicit review before signing.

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
