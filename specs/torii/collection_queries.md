# Torii collection queries

Every Torii collection (domains, accounts, asset definitions, NFTs, RWA lots,
account assets, asset holders, transactions, account transactions, repo
agreements, stored roles, account role assignments, effective account permissions, subscription plans, subscriptions,
UAID manifests and trigger completions) is read with one query language and returns one page envelope. The same language is
used by the SDKs, the `iroha` CLI and the event-stream `filter` parameter.
The Rust reference implementation is
[`iroha_torii_shared::list_query`](../../crates/iroha_torii_shared/src/list_query/mod.rs);
shared golden vectors live in [`fixtures/torii/list_query`](../../fixtures/torii/list_query).

Design rules:

- **One grammar.** Filters, sort keys, projections, page size and cursors are
  spelled the same way on `GET` and `POST`, in every SDK and in the CLI.
- **Nothing is silently ignored.** Unknown parameters, unknown JSON members,
  fields a collection does not expose, malformed values and duplicate controls
  are rejected with `400` and an error naming the offending control.
- **Cheap by default.** Pages carry an opaque `next_cursor`; there is no offset.
  The exact match count is computed only when asked for.
- **Stable paging.** Cursors are keyset positions (or, for transaction
  history, block coordinates): rows inserted or removed between pages never
  cause a later page to repeat or skip unrelated rows.

## Endpoints

| Collection | List | Query |
| --- | --- | --- |
| domains | `GET /v1/domains` | `POST /v1/domains/query` |
| accounts | `GET /v1/accounts` | `POST /v1/accounts/query` |
| asset definitions | `GET /v1/assets/definitions` | `POST /v1/assets/definitions/query` |
| NFTs | `GET /v1/nfts` | `POST /v1/nfts/query` |
| RWA lots | `GET /v1/rwas` | `POST /v1/rwas/query` |
| account assets | `GET /v1/accounts/{account_id}/assets` | `POST /v1/accounts/{account_id}/assets/query` |
| asset holders | `GET /v1/assets/{definition_id}/holders` | `POST /v1/assets/{definition_id}/holders/query` |
| asset movements | `GET /v1/assets/{definition_id}/movements` | `POST /v1/assets/{definition_id}/movements/query` |
| transactions | — | `POST /v1/transactions/query` |
| account transactions | `GET /v1/accounts/{account_id}/transactions` | `POST /v1/accounts/{account_id}/transactions/query` |
| repo agreements | `GET /v1/repo/agreements` | `POST /v1/repo/agreements/query` |
| roles | `GET /v1/roles` | `POST /v1/roles/query` |
| account roles | `GET /v1/accounts/{account_id}/roles` | `POST /v1/accounts/{account_id}/roles/query` |
| account permissions | `GET /v1/accounts/{account_id}/permissions` | `POST /v1/accounts/{account_id}/permissions/query` |
| subscription plans | `GET /v1/subscriptions/plans` | `POST /v1/subscriptions/plans/query` |
| subscriptions | `GET /v1/subscriptions` | `POST /v1/subscriptions/query` |
| UAID manifests | `GET /v1/space-directory/uaids/{uaid}/manifests` | `POST /v1/space-directory/uaids/{uaid}/manifests/query` |
| account movements | `GET /v1/accounts/{account_id}/history` | `POST /v1/accounts/{account_id}/history/query` |
| contract activity | `GET /v1/contracts/activity` | `POST /v1/contracts/activity/query` |
| contract events | `GET /v1/contracts/events` | `POST /v1/contracts/events/query` |
| bonds | `GET /v1/bonds` | — |
| bond entitlements | `GET /v1/bonds/{bond_id}/entitlements` | — |
| trigger completions | `GET /v1/triggers/completed` (operator signature) | — |

`GET` and `POST …/query` are equivalent; `POST` additionally supports
`aggregate` and avoids URL length limits. Responses are JSON. Transactions, account movements, asset movements, contract activity, events
and trigger completions are [history collections](#history-collections) with a few
restrictions.

Collection planning, source scans, filtering, projection and final JSON encoding
run on a blocking worker under the request's original query-memory owner.
Cancelling the HTTP task does not release that owner while the worker or its
response bytes still retain backing. One-shot reads resolve their current
visibility once, from one State view, without first constructing a long-lived
stream admission scope.
Domain, account and NFT sources evaluate available scalar fields before
serializing metadata. Unknown metadata predicates remain undecided through
`and`, `or` and `not`; every surviving complete row still passes the ordinary
filter. Rejected source entries continue to count toward the scan limit.
Effective account permissions hold each payload as its canonical text through
the filter, `include_total`, the order and the cursor seek. A list of object
payloads of any length therefore spends the read's decode budget only on the
rows of the returned page. Scalar payloads are decoded for their order and array
payloads for a `payload` predicate, because those comparisons need their values,
and an aggregate decodes every row. A refused decode follows the owner ladder
below.

## Request controls

| Control | `GET` parameter | `POST` member | Notes |
| --- | --- | --- | --- |
| filter | `filter=<text>` | `"filter": "<text>"` or the JSON form | see [Filters](#filters) |
| sort | `sort=-quantity,id` | `"sort": ["-quantity", "id"]` | `-` = descending; at most 8 keys |
| projection | `select=id,quantity` | `"select": ["id", "quantity"]` | at most 64 fields |
| aggregation | — | `"aggregate": {...}` | see [Aggregates](#aggregates) |
| page size | `limit=50` | `"limit": 50` | 1..`torii.app_api_max_list_limit` (default 500); default `torii.app_api_default_list_limit` (100) |
| continuation | `cursor=<token>` | `"cursor": "<token>"` | the previous page's `next_cursor` |
| total | `include_total=true` | `"include_total": true` | adds `total`; costs a full scan |

Each control appears at most once. A `GET` with any other parameter, or a
body with any other member, is rejected with `invalid_query`, listing the
accepted names. `select` and `aggregate` are mutually exclusive.
In a `GET` projection, every comma separates fields after URL decoding.
Use the `POST` array to select a single path containing a comma, such as
`"select": ["metadata.city,label"]`. SDKs report `invalid_select` if asked
to encode that path as a `GET` parameter.

**Order and scan cost.** Domains, accounts, asset definitions, NFTs, RWA lots,
repo agreements, subscription plans, subscriptions and the holders of one asset
definition are stored by `id`. Their default order, and `sort=id` or
`sort=-id`, is canonical identifier order: the order Torii stores the
identifiers in, which is not always the alphabetical order of their text.
These reads seek to the cursor instead of sorting, and an exact `id = …` or
`id in […]` filter reads only those identifiers, so a page costs the rows it
examines, not the collection size. Each such page examines at most 65,536
storage entries, including entries excluded by visibility checks. A selective
filter can return a short (even empty) page with a `next_cursor`; keep following
it until it is `null`. A cursor contains only a visible identifier. If a scan
budget is exhausted without a visible continuation, the request fails with
`query_scan_limit_exceeded`. Every other order sorts the whole match set.
Aggregates and `include_total` scan the complete candidate set, including
entries before the cursor, with a limit of 1,048,576 storage entries per request
(`query_scan_limit_exceeded` beyond that).
Rows with equal sort values are ordered by their identity.
For permissions with the same name, numerically equal payloads such as
`9`, `"9"` and `"9.0"` identify distinct rows. The canonical JSON spelling
breaks these ties in both the page order and the cursor.

**Memory admission.** `torii.query_fanout_max_retained_bytes` bounds aggregate
query memory (default 512,000,000 bytes); one quarter funds independent
signed-query ingress and a retained routed-body pool, and the rest backs query
owners. The retained-body pool is one maximum owner source phase; each exact
POST body leases its actual reserved capacity there until its last byte clone
is dropped, including while an execution owner is released for growth.
`torii.query_fanout_max_working_set_bytes` (default 48,000,000 bytes) is the
largest owner one read can hold. A collection read starts with the smallest
owner whose limits admit its request target and declared body: complete
envelopes of 256 KiB, 2 MiB and 16 MiB phase units below that ceiling, then the
ceiling itself. An owner below the ceiling serves its read on this node and
does not book the proxy-candidate allowance; a read that must go to another
validator moves to the ceiling owner first. Every decode, source, retained-row
and response limit derives from the owner the read holds. When one of them
refuses the read, the read is served again with the next owner after the
smaller one is released, and only the ceiling owner's refusal reaches the
client. Increasing aggregate capacity raises concurrency without increasing
one query's ceilings.

The same owner follows collection request decoding, local execution and the
returned HTTP body. Compiled plans, decoded cursors and the next cursor share
the scratch phase with runtime ordering and projection; cursor JSON, its frame
and base64 output are charged for their actual overlap. Every read, with or
without a body, waits within the finite query admission queue
(`torii.query_queue_timeout_ms`) when every complete owner is occupied. The
complete body is collected first and holds retention credit only for the bytes
that have arrived, so a stalled upload never occupies a working set. For routed
reads this is one
absolute deadline across body admission, authentication, publication waits,
execution and every owner tier. Zero selects fail-fast capacity admission.
Each retry verifies canonical credentials again, retaining only a fixed-size
capability bound to this exact request so its nonce is admitted once; a separate
HTTP replay remains forbidden. A read is refused with
`query_capacity_exceeded` only after that deadline or when the queue's waiter
count (`torii.query_max_inflight`) is full. A signed read that arrives while a
block is being published waits for that publication instead of being refused.
These memory-capacity failures are independent of request-rate limits.

Query strings use ordinary RFC 3986 percent-encoding: any valid escape
(upper- or lower-case hexadecimal) and literal sub-delimiters such as `:` `,`
`!` `(` `)` are accepted, and `+` and `%20` both decode to a space. Decoded
values may contain tabs and line breaks, so multi-line filters work; other
control characters are rejected with `invalid_query`.

## Filters

The text form reads like a SQL `WHERE` clause:

```text
owned_by = "sorau…" and quantity >= 10.5
status in ["active", "paused"] or not exists(metadata.archived)
metadata.`display-name` is not null
```

| Construct | Meaning |
| --- | --- |
| `a = v`, `a != v`, `a < v`, `a <= v`, `a > v`, `a >= v` | comparisons (`==` and `<>` are accepted spellings) |
| `a in [v, …]`, `a not in [v, …]` | membership (`(…)` lists are also accepted) |
| `exists(a)` | the field is present |
| `a is null`, `a is not null` | absent-or-null / present-and-not-null |
| `x and y`, `x or y`, `not x`, `( … )` | boolean logic; `not` > `and` > `or` |

- Keywords are case-insensitive.
- Field paths are dot-separated identifiers. Quote a segment that is not an
  identifier, or that is a keyword, with backticks: ``metadata.`ui-order` ``.
  Paths cannot contain backticks themselves.
- Literals are JSON-style double-quoted strings, single-quoted strings,
  numbers, `true`, `false` and `null`; as in JSON, U+0000–U+001F must be
  escaped inside strings. Object and array literals (allowed only against
  `metadata.<key>` values) exist only in the JSON form.
- A scalar literal matches a list value (a list field such as `asset_ids`,
  or a metadata array) when any element matches; object and array literals
  compare whole values. Lists cannot be range-compared. Fractional JSON
  numbers stored in metadata compare by their decimal value.
- Account fields accept account literals (canonicalised before matching) or
  `null`.
- Integers that fit `u64`/`i64` are numbers. Decimals and wider integers are
  exact decimal strings (`10.5` and `"10.5"` are the same literal).
- `a != v` and `a not in […]` also match rows where `a` is absent.
- Limits: 32 KiB of text, depth 10, 1,024 nodes, 1,024 values per list,
  4,096 list values in total. List values must be unique and of one type.

The JSON form is the canonical machine spelling, convenient for builders:

```json
{"op": "and", "args": [
  {"op": "eq",  "args": ["owned_by", "sorau…"]},
  {"op": "gte", "args": ["quantity", "10.5"]},
  {"op": "not", "args": [{"op": "is_null", "args": ["metadata.tier"]}]}
]}
```

Operators: `and`, `or`, `not`, `eq`, `ne`, `lt`, `lte`, `gt`, `gte`, `in`,
`nin`, `exists`, `is_null`. A node has exactly the members `op` and `args`.
A one-operand `and` or `or` is its operand.
As everywhere in Torii JSON, member order is not significant. JSON-form
literals follow the text rules: integers are JSON numbers, and decimals are
exact strings such as `"10.5"`; fractional JSON numbers are rejected because
they are not exact.

**Canonical text rendering** (what SDK builders emit, and what Torii's
`Display` produces): operators `=`, `!=`, `<`, `<=`, `>`, `>=`, `in [..]`,
`not in [..]`, `exists(..)`, `is null`, `is not null`; keywords in lower case;
strings always double-quoted with JSON escapes; lists as `[a, b]`; every
nested `or` (inside `and`, `not` or another `or`) and an `and` inside `and` or
`not` are parenthesized; `not` of `is null` renders as `is not null`. Parsing
the rendering yields the same tree for every filter without object or array
literals; filters with them are sent in the JSON form.

Field paths are spelled the same way wherever text is parsed: in filter text
and in sort keys, both in the `GET` parameter and in the JSON `sort` array
(``"-metadata.`ui-order`"``), so a non-identifier segment is backtick-quoted.
Where a path is a JSON value of its own — filter JSON arguments, `select`
entries, `group_by` and metric fields — it is the raw dotted path
(`"metadata.ui-order"`).

## Response

```json
{"items": [ {...}, ... ], "next_cursor": "q1…", "total": 1234}
```

- `items` are in the requested order. Without `select`, items are the
  collection's full rows; with `select`, each item has exactly the selected
  fields at the same JSON paths as in a full row (`select=id,alias_binding.status`
  yields `{"id": …, "alias_binding": {"status": …}}`), with `null` for fields
  a row lacks. With `aggregate`, items are aggregate rows.
- `next_cursor` is `null` on the last page. Pass it unchanged as `cursor`
  to continue; it is bound to the collection, its path (the account or asset
  definition), the filter, sort and aggregate, and reusing it with different
  ones returns `invalid_cursor`. `limit`, `select` and `include_total` may
  change between pages. A cursor holds the last row's sort values (at most
  4,096 bytes); a page whose last row has longer sort values fails with
  `invalid_sort` instead of returning a cursor the next request would refuse.
- `total` is present only when `include_total` is true; it is the exact count
  for the complete query, including matches before the cursor.

A read executes once, on one dataspace route: every route of the global root
reads the same world state under the caller's visibility (dataspaces are
routing labels over one global block), so one execution answers the whole
read and totals and aggregates are exact.

To read everything, repeat the request with `cursor = next_cursor` until it is
`null`. Every SDK exposes this as an iterator.

## Errors

Request problems return `400` with the standard error envelope:

```json
{"code": "invalid_filter",
 "message": "invalid `filter`: use the keyword `and` instead of `&` or `&&` (column 17)",
 "details": {"field": "filter", "hint": "…"}}
```

| Code | Raised for |
| --- | --- |
| `invalid_query` | unknown parameters or members, non-object bodies |
| `invalid_filter` | syntax errors (with column), unknown fields, type mismatches, limits |
| `invalid_sort` | malformed, duplicate or unsortable keys |
| `invalid_select` | empty, duplicate or unknown fields |
| `invalid_aggregate` | malformed specs, non-numeric metrics, invalid `having` |
| `invalid_limit` | `limit` outside the accepted range |
| `invalid_cursor` | malformed cursors or cursors from a different query |
| `invalid_include_total` | non-boolean values |
| `query_scan_limit_exceeded` | reads that exceed the row, group, distinct-value or byte budget, and history pages that exhaust their budget without a safe continuation |
| `asset_movements_not_retained` | asset movement reads that need movements below the node's retained floor (`details.expected`) |
| `transaction_before_history_start` | an exact `entrypoint_hash` or `tx_hash` of a transaction that was committed before the first height this node can read (`details.actual` is its height) |

`details.field` names the control; when a data field is at fault,
`details.actual` names it and `details.expected` lists the accepted fields as a
comma-separated string; `details.hint` suggests a fix (for example the closest
field name). Text syntax errors carry their position in the message
(`(column 17)`, or `(line 2, column 7)` for multi-line filters).

## Collection rows

Items are JSON objects. Every field below can be filtered on; fields marked
*sort* can be sorted on; `metadata.<key>` addresses one metadata entry (any
JSON value). Account ids are canonical I105 literals, asset definition ids are
Base58 literals, and quantities are exact decimal strings. Rows may gain
fields; clients must ignore fields they do not know. The fields that identify
a row (`id`; `account_id`, `asset`, `scope` and `quantity` for balances;
`entrypoint_hash`, `block_height` and `block_index` for transactions) are
always present; clients should treat every other field as possibly `null` or
absent.

| Collection | Fields (type) | Default order |
| --- | --- | --- |
| domains | `id` (string, *sort*), `owned_by` (string, *sort*), `logo` (string or null), `metadata.*` | `id` |
| accounts | `id` (string, *sort*), `label` (string or null, *sort*), `uaid` (string or null, *sort*), `controller` (JSON: `{"status":"recorded","record":…}`, `{"status":"absent"}` or `{"status":"too_large"}`, decided per row against the row bound; `specs/account_id_commitment.md` section 7.1), `metadata.*`; on request [`alias_scopes`](#account-aliases) (list of strings), [`aliases`](#account-aliases) (JSON) | `id` |
| asset definitions | `id`, `name`, `alias`, `owned_by`, `owning_domain` (strings, *sort*), `mintable` (string), `alias_binding.alias`, `alias_binding.status` (strings), `alias_binding.lease_expiry_ms`, `alias_binding.grace_until_ms`, `alias_binding.bound_at_ms` (numbers, *sort*), `metadata.*` | `id` |
| NFTs | `id`, `owned_by` (strings, *sort*), `metadata.*` (the NFT content) | `id` |
| RWA lots | `id`, `owned_by`, `primary_reference`, `status` (strings, *sort*), `quantity` (decimal, *sort*), `is_frozen` (bool), `metadata.*` | `id` |
| account assets | `asset`, `asset_name`, `asset_alias`, `scope`, `account_id` (strings, *sort*), `quantity` (decimal, *sort*) | `asset`, `scope` |
| asset holders | `id` (the partition's canonical asset literal `<definition>#<account>[#dataspace:<id>]`), `account_id`, `asset`, `asset_alias`, `scope` (strings, *sort*), `quantity` (decimal, *sort*) | `id` (holder account, then scope) |
| transactions, account transactions | `entrypoint_hash`, `block_hash`, `authority` (string or null), `entrypoint_kind` (strings), `block_height`, `block_index`, `timestamp_ms` (number or null) (numbers), `result_ok` (bool), `asset_ids`, `asset_definition_ids` (lists of strings), `metadata.*` | newest first |
| repo agreements | `id`, `initiator`, `counterparty`, `custodian`, `status`, `cash_source`, `cash_leg.asset_definition_id`, `collateral_leg.asset_definition_id`, `collateral_custody_asset` (strings, *sort*), `cash_leg.quantity`, `collateral_leg.quantity` (decimals, *sort*), `rate_bps`, `maturity_timestamp_ms`, `initiated_timestamp_ms`, `last_margin_check_timestamp_ms`, `settlement_timestamp_ms`, `governance.haircut_bps`, `governance.margin_frequency_secs` (numbers, *sort*), `governance.allow_early_repayment` (bool) | `id` |
| roles | `id` (string, *sort*), `permissions` (JSON); exact stored permission set | `id` |
| account roles | `id` (string, *sort*); exact assigned role identity | `id` |
| account permissions | `name` (string, *sort*), `payload` (JSON); effective grants include direct and role permissions, deduplicated by name and payload | `name`, `payload` |
| subscription plans | `id`, `provider` (strings, *sort*), `billing`, `pricing` (JSON) | `id` |
| subscriptions | `id`, `owned_by`, `plan_id`, `provider`, `subscriber`, `status`, `billing_trigger_id` (strings, *sort*), `current_period_start_ms`, `current_period_end_ms`, `next_charge_ms`, `cancel_at_ms`, `failure_count` (numbers, *sort*), `cancel_at_period_end` (bool), `usage_accumulated`, `invoice`, `plan` (JSON) | `id` |
| UAID manifests | `dataspace_id` (number, *sort*), `dataspace_alias`, `manifest_hash`, `status` (strings, *sort*), `manifest`, `lifecycle` (JSON), `accounts` (list of strings) | `dataspace_id` |
| account movements | `id`, `source`, `type`, `status`, `direction`, `account_id`, `counterparty_account_id`, `asset_id`, `asset_definition_id`, `tx_hash` (strings), `timestamp_ms`, `block_height`, `block_index`, `movement_index`, `expires_at_ms`, `finalized_at_ms` (numbers), `operation_id`, `requesting_fi_id` (strings), `amount` (decimal), `result_ok` (bool), `nexus_fee_receipt` (optional JSON) | newest chain position first, then descending movement index |
| contract activity | `authority`, `entrypoint_hash`, `contract_address`, `contract_alias`, `contract_entrypoint` (strings), `timestamp_ms`, `block_height`, `block_index` (numbers), `result_ok` (bool), `contract_payload`, `fee_payment` (JSON) | newest first |
| bonds | `id`, `vault`, `terms.issuer`, `terms.paying_agent`, `terms.payment_asset`, `terms.identifiers.isin`, `state.lifecycle` (strings, *sort*), `terms.coupon_rate_bps`, `terms.coupon_frequency`, `terms.issue_date_ms`, `terms.maturity_date_ms` (numbers, *sort*), `state.outstanding_units`, `state.redeemed_units`, `state.retired_units` (decimals, *sort*), `state.transfers_frozen` (bool), `terms`, `state` (JSON); each item is the complete `BondRecord` | `id` |
| bond entitlements | `id` (`<index>:<holder>`), `bond`, `holder` (strings, *sort*), `index`, `claimed_at_ms` (number or null) (numbers, *sort*), `units`, `amount` (decimals, *sort*), `claimed` (bool) | `id` (cash flow, then holder) |
| asset movements | `id` (`<tx_hash>:<movement_index>`), `kind` (`TRANSFER`, `MINT`, `BURN`, `OFFLINE_LOAD`, `OFFLINE_UNLOAD`, `OFFLINE_FEE`, `OFFLINE_CHARGE`), `asset_definition_id`, `tx_hash`, `authority`, `from_account_id` (string or null for `MINT`), `to_account_id` (string or null for `BURN`) (strings), `timestamp_ms`, `block_height`, `block_index`, `movement_index` (numbers), `amount` (decimal), `result_ok` (bool) | newest chain position first, then descending movement index |
| trigger completions | `trigger_id`, `trigger_execution_hash`, `outcome` (`Success`, `Failure`), `message` (string or null) (strings), `block_height`, `output_index`, `completion_index`, `entrypoint_index` (number or null), `step_index` (numbers) | descending `block_height`, `output_index`, `completion_index` |
| contract events | `event_id`, `provenance` (always `emitted`), `authority`, `execution_hash_hex`, `block_hash_hex`, `contract_address`, `event_kind` (strings), `schema_version`, `timestamp_ms`, `block_height`, `output_index`, `emission_index` (numbers), `result_ok` (always true), `participants`, `asset_ids` (lists of strings), `numeric_fields`, `payload`, `emission`, `fee_payment` (JSON) | descending `block_height`, `output_index`, `emission_index` |

The account feed places the actual version 2 `nexus_fee_receipt` on the first
outgoing or self transfer of the charged asset for the debited account in
transaction order. Filtering and pagination preserve that placement. The server checks the
execution receipt against the committed input and block height. The
`source_id` is 64 uppercase hexadecimal digits. The `fee_amount` is an exact
decimal string in the asset identified by `fee_asset_id`. An absent
receipt means the row reports no fee information. A signed charge limit cannot
establish an actual debit.

Stored role reads require canonical account authentication and `CanReadAllLedgerData`.
Account-role reads require the target account itself, an exact `CanReadAccountData`
grant, or `CanReadAllLedgerData`; public data space visibility alone does not disclose
assignments. The authoritative peer rechecks the current grant and exact target.
Both sources seek their ordered State indexes and share collection scan, row-byte,
response and cursor limits. Account-role cursors bind the canonical account as well
as the filter and ordering. Role rows preserve stored permissions; the separate
account-permissions collection returns their effective union with direct grants.

Subscriptions are visible with the data space of their NFT's domain, and plans with the home of
their asset definition, as for NFTs and asset definitions. A visible subscription whose plan
definition is not visible has a null `plan`.

Bonds are visible with the home of their asset definition, and bond entitlements also need the
account of the holder to be visible, as for asset holders. A repo agreement is visible with the
asset definitions and the balance scopes of both of its legs; a signed party also sees its own
agreements in the data spaces where it sees its own balances (`specs/finance/repo_ops.md`).

Subscription status is a lower-case string (`active`, `paused`, `past_due`,
`canceled`, `suspended`). Manifest status is `Pending`, `Active`, `Expired` or
`Revoked`; use an ordinary filter such as `status != "Active"` for inactive
manifests. The UAID scopes the path and cursor; manifest rows are in `items`.

Asset definition items carry the complete definition record (including
`description`, `spec`, `logo` and `balance_scope_policy`) and an
`alias_binding` object when an alias is bound.

List-valued fields match element-wise: `asset_definition_ids = "…"` and
`asset_ids in […]` select rows where any element matches, and `!=`/`not in`
select rows where none does. Lists cannot be sorted or range-compared.

### Account aliases

An account's alias bindings are not stored on its row. `alias_scopes` and `aliases` join them
onto it, and only for a query that mentions one of them (in `filter`, `select`, `sort` or
`aggregate`); every other accounts read returns exactly the fields above. Both come from the
bindings that are active now and still resolve to the account, as the caller may read them: an
alias of a public dataspace needs nothing, any other needs the signed caller's
`CanResolveAccountAlias` for the alias, its domain or (for a domainless alias) its dataspace. For
an account whose row the caller can see (the ordinary accounts visibility rules), an alias is
disclosed exactly when `POST /v1/aliases/by-account` for that account, naming the alias's own
dataspace and domain, would return it.

| Field | Value |
| --- | --- |
| `alias_scopes` | List of strings, one per distinct scope: the text after `@` in the alias (`domain.dataspace`, or `dataspace` for a domainless alias). Filterable, not sortable. |
| `aliases` | List of `{alias, dataspace, domain, is_primary}` (`domain` is absent for a domainless alias), ordered by `alias` as in the by-account response; at most 64 per account, else `query_capacity_exceeded`. Selectable, not filterable. |

`alias_scopes` is a list so that a condition applies to one binding: `alias_scopes = "banka.paynet"`
keeps the accounts holding an alias in that scope, and never one with a `banka` alias in another
dataspace and a `paynet` alias in another domain. It is computed from the disclosed bindings only, so
a filter cannot reveal an alias the caller may not read; an account without disclosed aliases has
`alias_scopes = []`, so `alias_scopes != "x"` keeps it. Rows keep the visibility and the
page/scan limits of every accounts read (see Order and scan cost): a selective filter can return a
short page with a `next_cursor`. The join visits a bounded number of index entries under
one query-wide allowance, including hidden and inactive entries; it refuses with
`query_capacity_exceeded` if that allowance is spent. Scope filtering precedes alias-output
projection: a nonmatching account with more than 64 aliases does not fail a scoped inventory.
Alias containers and strings are bounded by the admitted scratch bytes before retention.

```text
GET /v1/accounts?filter=alias_scopes = "banka.paynet"&select=id,uaid,aliases&limit=500
→ {"items": [{"id": "sorau…", "uaid": null,
              "aliases": [{"alias": "alice@banka.paynet", "dataspace": "paynet",
                           "domain": "banka", "is_primary": true}]}, …],
   "next_cursor": null}
```

One page of such a read replaces one `POST /v1/aliases/by-account` per account. With `id = "…" and`
in the filter it is a point lookup of one account.

## History collections

Transactions are read in history order, newest first: by `block_height`
descending, then `block_index` (the transaction's position in its block)
descending. Account transactions are the committed transactions the account
signed or that reference it. Contract activity projects committed top-level
contract calls. Native event pages walk committed execution outputs and their
emissions in descending `(block_height, output_index, emission_index)` order.
Trigger completion pages walk the same outputs and their completion records in
descending `(block_height, output_index, completion_index)` order.
Account movement pages add a descending
`movement_index` within each transaction, so page boundaries never skip other
movements from that transaction. A cursor within a carrier contains only a
caller-visible candidate. Account movement scans that finish a complete carrier
may instead continue strictly below its public block height, without exposing
hidden transaction or movement coordinates. Thus sparse stretches can return
empty pages with advancing continuations. A budget that cannot reach or complete
even one carrier, or cannot produce a safe partial-carrier continuation, still
returns `query_scan_limit_exceeded`. Account movement expansion also consumes
the raw-row budget. These pages do not build a full-history process cache.

Multisig proposals are administrative activity for the controller account;
their proposed transfers are not payments. Account movement history reads the
immutable native terminal and approval-outcome originals for each successful
executing transaction. Only matching `Finalized` and `Executed` records, bound
to the network, account, proposal occurrence, instruction commitment, block
height and entrypoint hash, produce multisig movements. Nested approvals use
their own executed records, so proposed or repeated instructions cannot create
duplicate credits. Movement identities include the executing transaction and
occurrence. Batch transfers use the transaction result's ordered applied-leg
receipts once, including nested execution; rejected legs produce no successful
movement. Receipt identities include their committed result position.
Original reads, decoded instructions and projected rows share a bounded work
allowance across the page, with a separate bounded byte allowance for native
originals. Malformed or inconsistent originals fail the page. These display
rows do not replace consumers' verification of authenticated finality.

- The cursor holds the block coordinates of the last visible row or the public
  height of a fully examined block. Transaction and contract activity pages
  use index zero at that height to resume strictly below the block. Movement
  pages use a block boundary without a movement index. Both forms bind the
  original collection, account and filter. Each request checks current data
  space visibility again. New commits never shift later pages.
- `sort`, `include_total` and `aggregate` are rejected: each would need a
  scan of the whole history.
- Each page has a bounded history-scan budget of
  `torii.app_api_max_fetch_size` work units (about one per block read or
  transaction examined) and a matching byte allowance. A selective filter can therefore return a page with
  fewer than `limit` items, even none, together with a `next_cursor`; keep
  following `next_cursor` until it is `null`.
- Every block a page reads is authenticated by walking parent links down
  from a verified identity. Nodes retain checkpoints at intervals of 64 blocks
  and recent verified heights. The last authenticated child also binds the
  expected parent hashes for the next read. This short-lived checkpoint
  avoids rereading the child on a new page. The reader still checks the
  journal and validates the parent body and execution receipt. Eviction
  can lengthen the walk.
  If a page spends its work or decoder allowance after a complete block,
  it can return the checked rows with a continuation before that block,
  including when no rows matched. The next request must read the refused
  block. An unreadable first block fails the request. Malformed history,
  broken ancestry and permanent source refusals always fail the page.
- Transactions, contract activity and account movements borrow inputs and
  results from the same authenticated block used for visibility checks.
  These collection rows need no additional per-transaction proof objects.
  The reader rechecks the original chain anchor before returning the page.
  Proof-bearing queries keep their own proof construction and accounting.
- Top-level `and` bounds on `block_height` limit the scan.
  For example, `block_height >= 1200 and block_height <= 1500` includes
  both endpoints. The reader may authenticate newer blocks to reach 1500.
  It stops after 1200 without reading block 1199.
- On a network that changed its block encoding through a governed cut, history
  starts at the first block after the cut. A page that reaches it ends normally,
  and every history page carries that height in the header
  `x-iroha-history-starts-at`. Other networks do not send the header. A filter
  that asks for the hash of an older transaction, alone or inside any other
  condition, gets no page: it fails with `transaction_before_history_start`. A
  filter that only excludes the hash gets an ordinary page. The node does not
  know the execution hash of an older event or trigger run, so a filter for one
  gets a page without it.
- The contract rollups (`GET /v1/contracts/rollups/...`) count the same blocks
  and carry the same header. `GET /v1/ledger/headers` is no collection, but it
  follows the rule: a page ends at the first block after the cut and carries the
  header. A `from` below that block fails with `400`, code
  `query_validation_failed`, and a message that names the height.
- The exact reads `GET /v1/pipeline/transactions/status` and
  `POST /v1/pipeline/transactions/details` follow the same rule on such a
  network, without the header and without an error code of their own. The hash of
  an older transaction fails with `400`, code `query_validation_failed`, and a
  message that names its height. The transaction was committed, so a client must
  not report it as absent and must not send it again; the node cannot tell
  whether it succeeded. A hash that no block holds yet gets the same `404` as on
  every network, and the client keeps waiting. Signed `POST /v1/query` reads no
  transactions on any network; see
  [Admission](../query_json.md#admission-on-signed-v1query).

### Contract activity and native events

Contract activity projects committed top-level `ContractCall` inputs. The signed
`ContractInvocation` supplies `contract_address` and `contract_entrypoint`.
`contract_alias` and `contract_payload` appear only for a successful call whose
consensus-bound metadata matches its address, code hash and entrypoint. Admission
binds the payload to canonical arguments and the alias to the invoked address.
Rejected calls expose neither optional field.

Contract event rows instead project native `ContractEmissionV1` records retained
in successful committed Network, Pipeline or Time execution outputs. A call or
transaction metadata alone creates no event. Rolled-back emissions are absent;
a rejected output retaining emissions is invalid.

- `provenance` is `emitted`, `schema_version` is `1`, and `result_ok` is true.
  `event_id` is `<block_hash_hex>:<output_index>:<emission_index>`;
  `execution_hash_hex` identifies the output's root execution call.
- `emission` contains the authenticated contract address, code hash, entrypoint
  and event ordinals, caller, complete source event definition and canonical
  payload record. Historical decoding needs no current artifact or alias lookup.
- `event_kind` is the declared event name. `payload` renders the canonical record
  with its retained schema; participant, asset and numeric convenience fields
  come from that payload and the caller. Fee payment is projected for Network
  outputs when present. There is no inferred module or contract alias.
- Visibility requires access to the emitting contract's dataspace. Network
  outputs and Pipeline callbacks sourced from a Network input also require
  visibility of that committed input's route legs. Block-approved and Time
  callbacks use their public source event and the emitting contract's scope.

Contract rollups build a node-local index of authenticated emissions. A cold
read works down from a captured tip under the request's existing history
limits. On temporary exhaustion it can return HTTP 429. The node retains
progress through complete blocks only. One background worker can continue
the walk in separately admitted pages. If the worker stalls, later requests
can resume it. No reader receives a partial index. A later tip extends the
completed prefix. A changed chain anchor, readable boundary or State
invalidates the corresponding cached data.

The shared index has a separate ceiling of 65,536 emissions and a 256 MiB
retention budget. It charges for projected values, authenticated routes,
lookup keys and positions. A refusal reports HTTP 413 with
`history_read_exceeds_request_budget` and field `retained contract events`
or `retained contract event bytes`. It discloses only the first unit above
the limit. Ordinary event pages can still use their bounded carrier walk.
`torii.app_api_max_fetch_size` continues to bound the work of each source
read and the public fetch size. It does not cap the full chain's history.

A page of native events can reuse an exact, complete index without initiating
a build. The cursor and height bounds still apply. Cached records retain
authenticated source scopes, never the decision to allow a particular reader.
Each read checks current permissions and revalidates the committed prefix.

### Trigger completions

`GET /v1/triggers/completed` lists the trigger completions persisted in committed execution
outputs, one row per completion record of a Network, Pipeline or Time output, newest first by
`(block_height, output_index, completion_index)`. It is an operator route: the request carries
the operator signature, and the read is this node's own, without fan-out.

- `output_index` is the output's position in its block and `completion_index` the completion's
  position in that output. `entrypoint_index` is the Network input's position in the block and
  `null` for Pipeline and Time outputs. `trigger_execution_hash` is the output's execution call
  hash: the entrypoint hash of a Network input, otherwise the invocation hash. `step_index` is
  the callback's invocation ordinal within that root call. `message` is the failure reason and
  `null` for `Success`.
- Completions belong to no data space of their own, so they are served only to a reader of all
  ledger data, which the operator signature is. Any narrower visibility reads an empty page.
- A page that fills up inside a block continues after its last examined completion. A page
  whose history budget ends between blocks continues strictly below the last block it examined
  completely, so a sparse stretch returns short or empty pages with advancing cursors. A budget
  that cannot read even the page's first block returns `query_scan_limit_exceeded`.
- A query owner's capacity refusal after at least one complete block also ends the page at that
  block boundary; the refusal of a page's first block is the request's own error.
- A trigger, an outcome or a height range is selected with the filter, for example
  `filter=trigger_id = "…" and outcome = "Failure" and block_height >= 1200`. Like every
  collection, the route rejects any other parameter with `invalid_query` and answers with the
  page envelope alone.

### Asset movements

`/v1/assets/{definition_id}/movements` lists every committed movement of one asset
definition, one row per movement, newest first by `(block_height, block_index,
movement_index)`. Instead of walking committed blocks for each page, the node folds every
committed block once into a local index, so a page costs the same at any chain length and a
`block_height > N` filter examines only the rows above `N`.

- `TRANSFER`, `MINT` and `BURN` rows are exactly what account history projects for the
  transaction: instruction legs in instruction order, then applied batch receipts and executed
  multisig movements. A transfer is one row from its source to its destination (account history's
  outgoing and incoming legs), a mint has a null `from_account_id`, a burn a null
  `to_account_id`, and a transfer to oneself names the same account twice.
- KAGEMUSHA Loads, Unloads and fee claims move value inside the executor, without a transfer
  instruction. Top-level `iroha.kagemusha.wallet.ledger.v1` instructions of successful
  transactions add an `OFFLINE_LOAD` row (payer to reserve) when the immutable issuance record
  names the transaction, and an `OFFLINE_UNLOAD` row (reserve to the unloading account) or an
  `OFFLINE_FEE` row (reserve to the fee beneficiary) when the immutable payout record names it.
  A top-level Spartan Unload (`iroha.kagemusha.spartan.unload.v1`) settles through the same
  payout record and adds the same rows as an original-family Unload; Spartan program installation
  and Activate move no value. A quoted online charge is its own `OFFLINE_CHARGE` row after the
  leg it belongs to: payer to the charge beneficiary for a Load, reserve to the charge beneficiary
  for an Unload. An Unload whose
  whole value is its charge has only its `OFFLINE_CHARGE` row, and a retry that finds an earlier
  payout moved nothing and has no row. Amounts are the registered atomic units at the registered
  scale.
- `movement_index` counts the transaction's movements in that order, across asset definitions;
  `id` is `<tx_hash>:<movement_index>`. `authority` is the transaction's signer and
  `timestamp_ms` its creation time, as account history reports them.
- A failed transaction keeps its attempted instruction legs with `result_ok: false`, so activity
  counts include failures; batch receipts, multisig executions and KAGEMUSHA records exist only
  for successful transactions. Sum the `result_ok = true` rows for the value moved.
- Visibility is account history's: a row is visible when the caller reads every data space of its
  transaction's committed route legs, or reads all ledger data. Hidden rows count toward a page's
  budget of 20,000 examined rows; a page that spends it continues strictly below a public block
  boundary.
- A read brings the index up to the committed tip itself when at most 64 blocks are missing. A
  longer gap, as after a restart, is folded by one background pass; until it reaches the tip,
  reads answer `503 asset_movements_indexing` with `Retry-After`, the indexed height in
  `details.actual` and the committed tip in `details.expected`, never a silently incomplete page.
  A node started in emergency Fast mode answers `503 emergency_fast_history_unavailable`.
- The index keeps at most 500,000 rows. Past that it drops its oldest blocks, and a read that
  needs movements below the retained floor answers `400 asset_movements_not_retained` with the
  floor height in `details.expected`; `block_height >= <floor>` reads what is retained. A block
  the node cannot project raises the floor above it.
- The index changes nothing the chain executes, so it ships with an in-place node update and
  covers the existing history.
- After a governed cut the index starts at the first block after it.
  `asset_movements_not_retained` is not used for the older heights.

## Aggregates

`POST` only. Grouping happens after filtering. When present, `group_by`
must be an array of field paths. Omit it or pass `[]` to group all matching
rows together.
`having` filters grouped rows and may reference group fields and metric
aliases. `sort` may reference the same names.

```json
{"filter": "quantity > 0",
 "aggregate": {"group_by": ["asset"],
               "metrics": [{"alias": "holders", "fn": "count"},
                           {"alias": "supply", "fn": "sum", "field": "quantity"}],
               "having": "holders >= 10"},
 "sort": ["-supply"], "limit": 20}
```

Functions: `count` (no field), `sum`, `min`, `max`, `avg` (numeric fields),
`distinct_count` (scalar fields). An aggregate has at most 8 `group_by`
fields and 16 metrics, and unknown members are rejected. A metric alias
must not name the first segment of a group field (such as `metadata` beside
`metadata.tier`). A grouping field cannot also be the parent of another
grouping field. For example, `["metadata.tier", "metadata.tier.rank"]` returns
`invalid_aggregate` because writing `rank` would replace a scalar `tier`.
Values that compare equal group together, so `5` and `"5"`
in a metadata field are one group.

## Event streams

`GET /v1/events/sse?filter=<text>` takes a filter in the same text grammar,
restricted to what event subscriptions can match:

- fields `tx_status`, `tx_hash`, `tx_block_height`, `tx_lane_id`,
  `tx_dataspace_id`, `block_status`, `block_height`, `proof_backend`,
  `proof_call_hash` and `proof_envelope_hash`;
- `=` and `in [...]`, combined with `and` and `or`; `not` only over
  `tx_status = …` or `block_status = …`; and `tx_block_height is null`;
- transaction statuses `Queued`, `Expired`, `Approved`, `Rejected`; block
  statuses `Created`, `Approved`, `Rejected`, `Committed`, `Applied`.

For example `filter=tx_hash = "…" and tx_status in ["Approved", "Rejected"]`.
Anything else is rejected with `invalid_filter`.

Each SSE `data` line is one JSON object with `category` (`Pipeline`, `Data`
or `Other`) and `event` (for example `Transaction`, `Block`, `ProofVerified`,
or the data-event kind such as `Asset`). Statuses are variant names:
transactions report `Queued`, `Expired`, `Approved` or `Rejected`; blocks
carry `height` and `hash` and report `Created`, `Approved`, `Rejected`,
`Committed` or `Applied`. A rejected
transaction adds `rejection_code` (`account_does_not_exist`, `limit_check`,
`validation`, `instruction_execution`, `ivm_execution`,
`trigger_execution`) and the fixed public `rejection_reason`; a rejected
block adds `rejection_code` with the block rejection variant. A `summary`
member, where present, is diagnostic text without a stable format.

### Account-history stream

`GET /v1/accounts/{account_id}/history/sse[?filter=<text>]` streams the
account-history rows of every newly published height as `event: movement`
frames, oldest first. Rows have the same fields, values and visibility as
`/v1/accounts/{account_id}/history` items, so a client merges them into a
history list by `id`; `filter` takes the same grammar and fields as the history
collection (for example `direction = "incoming"`). Page, order and projection
controls are rejected. The stream is live-only: open it, then read the first
history page, and repeat both after a reconnect (see
[streaming.md](streaming.md)).

## Explorer feeds

`GET /v1/explorer/{collection}` and `POST /v1/explorer/{collection}/query`
accept shared `filter`, `select`, `limit` and `cursor`. Collections are
`accounts`, `domains`, `asset-definitions`, `assets`, `nfts`, `rwas`, `blocks`,
`transactions`, `transactions/latest`, `instructions` and `instructions/latest`.
All return `Page` with `items` and `next_cursor`; there is no nested pagination
object or sampling timestamp. The default limit is 25 and the maximum is 100,
except `blocks`: its rows are fixed-size block summaries, so one blocks page may
hold up to 1,000 rows. A full 1,000-row blocks page outgrows the smallest
routed-read owner; adaptive admission serves it with the next owner in the
configured ladder, which the default query working set includes.
`sort`, `aggregate` and `include_total` are rejected because these feeds retain
bounded scans in their existing canonical index or newest-history order.

Asset holder producers seek `(asset_definition_id, asset_id)` membership rows
in the derived index, including reverse and exclusive-cursor ranges. Explorer
account, definition, NFT and RWA selectors likewise stream prefix ranges;
account-owned assets use the canonical asset store's account range. These
indexes store one membership per row, so a transaction changing one member
does not copy every holder or neighbouring group. Visibility-aware counts
still filter the selected members before counting.

Existing DTO row fields and visibility-aware counters are retained. A filter
runs over each bounded candidate page before projection; a page may be empty
with a continuation. Follow every continuation until `next_cursor` is null.
Cursors bind the collection, complete filter and current visibility scope.
History continuations also retain the committed snapshot hash and height.
Changing `select` or `limit` between pages is allowed.

The blocks feed seeks bounds on `height` in the filter's top-level `and`
instead of walking from the snapshot tip: `height <= 1000` starts the walk at
height 1000 and `height >= 901` ends it below height 901, so
`filter=height >= 901 and height <= 1000&limit=100` can read that range in one
page with a null `next_cursor` when it fits the request budget. Disjunctions and negations never narrow the
walk, the complete filter still decides every row, and a continuation binds
the bounds that issued it. Disjoint height ranges can therefore be read
concurrently. A source-budget refusal after at least one row ends the native
page at the unread height; its continuation resumes there. Adaptive admission
retains that original owner-capacity refusal even when the page is successful,
releases the smaller owner, and retries within the configured owner ladder. A
partial page at the largest admitted owner remains a valid continuation. Canonical
block reads capture and recheck the committed hash journal without constructing a
World/runtime projection inside the source decoder budget. Cursor metadata,
native page JSON, the public retained graph, projection scratch and final JSON
capacity remain reserved under the original request owner. A required block
that exceeds its entire source budget still returns the permanent history-budget
error instead of an empty advancing page.

The blocks feed retains at most 16,384 fixed-size summaries across all readers.
Entries bind the exact allowed data space set and read-all permission, committed
height/hash, and the original inline journal metadata image. An append or source
change invalidates reuse; unavailable or evicted sidecars always use the canonical
reader. Warm summaries skip body decoding without bypassing journal identity,
poison or recovery checks. This cache changes neither the wire DTO nor visibility.

| Feed | Filterable/projectable DTO fields |
| --- | --- |
| accounts | `id`, `network_prefix`, `owned_domains`, `owned_assets`, `owned_nfts`, `controller` (JSON, the three-state object of the accounts collection), `metadata.*` |
| domains | `id`, `logo`, `owned_by`, `accounts`, `assets`, `nfts`, `metadata.*` |
| asset-definitions | `id`, `owning_domain`, `mintable`, `logo`, `owned_by`, `assets`, `total_quantity`, `locked_quantity`, `circulating_quantity`, `metadata.*` |
| assets | `id`, `definition_id`, `account_id`, `value` |
| nfts | `id`, `owned_by`, `metadata.*` |
| rwas | `id`, `owned_by`, `quantity`, `held_quantity`, `primary_reference`, `status`, `is_frozen`, `parents`, `metadata.*` |
| blocks | `hash`, `height`, `created_at`, `prev_block_hash`, `transactions_hash`, `transactions_rejected`, `transactions_total` |
| transactions and latest | `authority`, `hash`, `block`, `created_at`, `executable`, `status` |
| instructions and latest | `authority`, `created_at`, `kind`, `box`, `box.wire_id`, `box.framed_sha256`, `box.instruction`, `transaction_hash`, `transaction_status`, `block`, `index` |

A block row whose body is unavailable, or too large for the feed to read, has an empty string as
its `created_at`, and `/v1/explorer/blocks/{identifier}` can return such a row. Its time and
transaction counts are then unknown: the zero counts do not mean that the block was empty.

Instruction boxes contain only `wire_id`, `framed_sha256` (lowercase SHA-256 without a prefix), and `instruction` (canonical padded base64 of the native Norito `InstructionBox` frame). Decode the frame with the SDK native decoder to inspect its complete instruction payload. Transaction detail rejections contain `reason` (the canonical native `TransactionRejectionReason` frame in base64) and its public `message`.

DTO fields accept the complete shared filter AST. The following synthetic
membership selectors are filter-only and accept one string equality in the
outer conjunction: accounts `domain` and `with_asset`; NFTs/RWAs `domain`;
transactions `asset_id`; instructions `account` and `asset_id`. For example,
`domain = "wonderland.universal" and owned_assets > 0` queries accounts.
Negation, disjunction, range tests and duplicate conjuncts on a synthetic
selector are rejected explicitly. Resource selectors are never accepted as
top-level request parameters or JSON members.

The CLI exposes these feeds as `iroha explorer accounts`, `iroha explorer
asset-definitions`, `iroha explorer transactions-latest`, etc., using the same
list flags and `--all` traversal as other collections.
