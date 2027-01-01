<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Governance & ISO Bridge Examples

This field guide expands on the quickstart by showing how to drive advanced
governance and ISO&nbsp;20022 bridge flows with `@iroha/iroha-js`. The examples
reuse the production methods that ship with `ToriiClient`, so you can copy the
snippets directly into CLI tools, CI harnesses, or long-running services.

See also:

- `javascript/iroha_js/recipes/governance.mjs` — runnable script for building a
  deployment proposal and standalone plain ballot.
- `javascript/iroha_js/recipes/iso_bridge.mjs` — CLI helper for submitting
  pacs.008/pacs.009 payloads and polling their deterministic status.
- `specs/finance/settlement_iso_mapping.md` — canonical field mapping for
  ISO flows.

## Running the bundled recipes

The examples below rely on the scripts in `javascript/iroha_js/recipes/`.
Always run `npm install && npm run build:native` first so the TypeScript
definitions and the optional native helpers are available.

### Governance helper walkthrough

The governance script prints deterministic transaction hashes by default and can
optionally push them to Torii or fetch the resulting state. Set the following
environment variables before invoking it:

- `TORII_URL` — Torii endpoint.
- `AUTHORITY` and `PRIVATE_KEY_HEX` — signer account and key (hex). Store keys in
  a secure secret manager; never commit them to git.
- `NETWORK_ID` — genesis-derived network id accepted by `NetworkId.parse`.
- `GOV_SUBMIT=1` — submit the signed bytes to Torii.
- `GOV_FETCH=1` — fetch proposal/lock snapshots after submission.
- `GOV_PROPOSAL_ID`, `GOV_REFERENDUM_ID`, `GOV_LOCKS_ID` — optional lookups for
  `GOV_FETCH`.

```bash
# Build once so the recipes can import the compiled bindings.
npm run build:native

# Print hashes only (safe for CI rehearsals).
TORII_URL=https://torii.testnet.sora node javascript/iroha_js/recipes/governance.mjs

# Submit to a node and fetch the resulting state.
TORII_URL=https://torii.testnet.sora \
AUTHORITY=<i105-account-id> \
PRIVATE_KEY_HEX="$(cat ~/.iroha/keys/alice.key)" \
NETWORK_ID=hash:32C9...1149#A2F0 \
GOV_SUBMIT=1 GOV_FETCH=1 \
GOV_PROPOSAL_ID=abababababababababababababababababababababababababababababababab \
node javascript/iroha_js/recipes/governance.mjs
```

Every step logs the deterministic hash for auditing. When `GOV_SUBMIT=1` the
script also reports Torii submission responses (or explicit errors) so CI jobs
can gate on success.

### ISO bridge helper

The sample recipe submits one `pacs.008` or `pacs.009` payment. Set
`ISO_NETWORK_ID` and `ISO_OPERATOR_SIGNER_MODULE` for every request. For a new
payment supply the retained UETR and all five native terms as described in
the [recipe reference](../../../javascript/iroha_js/recipes/README.md#iso_bridgemjs).
The sample BICs and IBANs must match the target bridge bindings.

- `TORII_URL` — Torii endpoint that exposes the ISO bridge routes.
- `ISO_MESSAGE_KIND` — `pacs.008` (default) or `pacs.009`.
- `ISO_MESSAGE_ID` — skip submission and only poll the supplied message id.
- `ISO_MESSAGE_SUFFIX` — optional suffix appended to the sample payload IDs to keep repeated demo runs unique (defaults to the current epoch seconds in hex).
- `ISO_POLL_ATTEMPTS` / `ISO_POLL_INTERVAL_MS` — override the wait strategy.
- `ISO_CONTENT_TYPE` — optional MIME override for submissions (for example `application/pacs009+xml`); ignored when `ISO_MESSAGE_ID` is set because no submission happens.
- `ISO_RESOLVE_ON_ACCEPTED=1` — exit as soon as the bridge marks a submission as
  `Accepted` even if the transaction hash is still pending.

Use the `contentType` option whenever your payload uses a more specific MIME
type. The SDK enforces that overrides are non-empty strings, so mistakes are
caught locally before Torii sees a malformed header. Call the `AndWait`
convenience wrapper when you want the helper to poll `/v1/iso20022/messages`
before returning:

```js
await torii.submitIsoPacs009AndWait(xmlPayload, {
  contentType: "application/pacs009+xml",
  wait: { maxAttempts: 20, pollIntervalMs: 1_000 },
});
```

```bash
# Submit a sample pacs.009 payload and wait for a final status.
TORII_URL=https://torii.testnet.sora \
ISO_MESSAGE_KIND=pacs.009 \
ISO_POLL_ATTEMPTS=20 \
ISO_POLL_INTERVAL_MS=1500 \
node javascript/iroha_js/recipes/iso_bridge.mjs

# Reuse an existing message id and only poll for status changes.
TORII_URL=https://torii.testnet.sora \
ISO_MESSAGE_ID=iso-demo-1 \
node javascript/iroha_js/recipes/iso_bridge.mjs
```

Both helpers exit with a non-zero status if Torii never reports a terminal
state, making them safe to embed in CI pipelines.

Bridge responses are normalised and validated: `status` is constrained to
`Pending`, `Accepted`, or `Rejected`, and `pacs002_code` must be one of `ACTC`,
`ACSP`, `ACSC`, `ACWC`, `PDNG`, or `RJCT`. Unexpected values raise a
`TypeError` so scripts catch unsupported bridge states before acting on them.

When you already have structured ISO fields handy, call
`torii.submitIsoMessage()` and let the SDK build the XML for you. The helper
accepts `kind: "pacs.009"` (defaults to pacs.008), applies a pacs-specific
`Content-Type`, and reuses the same `AbortSignal` for both submission and
polling:

```js
await torii.submitIsoMessage(
  retainedBankPayment, // Complete pacs.009 terms, linked IBANs and settlement date.
  { kind: "pacs.009", wait: { maxAttempts: 5, pollIntervalMs: 1500 } },
);
```

### ISO alias helper

`recipes/iso_alias.mjs` exercises ISO alias lookups without requiring custom tooling.
It calls `resolveAlias` and `resolveAliasByIndex`, then prints the account binding,
source, and deterministic index returned by Torii.

Environment variables:

- `TORII_URL` — Torii endpoint exposing the alias helpers.
- `ISO_ALIAS_LABEL` — literal alias to resolve (e.g., IBAN-style strings).
- `ISO_ALIAS_INDEX` — decimal or `0x`-prefixed index passed to `resolveAliasByIndex`.
- `TORII_AUTH_TOKEN` / `TORII_API_TOKEN` — optional headers for secured Torii deployments.

```bash
# Resolve an alias literal + deterministic index.
TORII_URL=https://torii.testnet.sora \
ISO_ALIAS_LABEL="GB82 WEST 1234 5698 7654 32" \
ISO_ALIAS_INDEX=0 \
node javascript/iroha_js/recipes/iso_alias.mjs

# Only perform literal resolution.
TORII_URL=https://torii.testnet.sora \
ISO_ALIAS_LABEL="iso:demo:alpha" \
node javascript/iroha_js/recipes/iso_alias.mjs
```

The helper mirrors Torii’s behaviour: it surfaces 404s when aliases are missing
and treats runtime-disabled errors as soft skips so CI flows can tolerate bridge
maintenance windows.

The ISO message builders apply the same identifier validation rules captured in
[`specs/finance/settlement_iso_mapping.md`](../../finance/settlement_iso_mapping.md);
for example, IBAN inputs must satisfy the canonical mod-97 checksum in addition
to matching the `15–34` character format. This keeps SDK-generated payloads in
lockstep with Torii’s runtime policy.

## Governance workflows

### Inspect contract instances and proposals

```javascript
import { NetworkId, ToriiClient } from "@iroha/iroha-js";

const torii = new ToriiClient(process.env.TORII_URL ?? "https://torii.nexus.example");
const authority = "<i105-account-id>";
const privateKey = Buffer.alloc(32, 0xaa);
const canonicalAuth = { accountId: authority, privateKey };

const instances = await torii.listGovernanceInstances("apps", {
  contains: "ledger",
  hashPrefix: "deadbeef",
  order: "hash_desc",
  limit: 5,
});
for (const entry of instances.instances) {
  console.log(`${entry.contract_address} :: ${entry.code_hash_hex}`);
}

// Abort long-running reads with AbortController.
const controller = new AbortController();
const proposal = await torii.getGovernanceProposal("ab".repeat(32), {
  signal: controller.signal,
  canonicalAuth,
});
console.log(proposal?.proposal?.kind, proposal?.proposal?.status);
```

### Draft proposals and ballots

Governance draft and ballot helpers require canonical request authentication;
their options also accept an optional `signal` so UI layers can cancel
long-running requests or tie them to component lifecycles.

```javascript
const authority = "<i105-account-id>";
const privateKey = Buffer.alloc(32, 0xaa);

const writeController = new AbortController();
const canonicalAuth = { accountId: authority, privateKey };
const deployDraft = await torii.governanceProposeDeployContract({
  contractAddress: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw",
  codeHash: Buffer.alloc(32, 0xaa),
  abiHash: Buffer.alloc(32, 0xbb),
  abiVersion: 1,
  manifestProvenance: null,
}, { signal: writeController.signal, canonicalAuth });
console.log("draft instructions", deployDraft.tx_instructions.length);

const ballot = await torii.draftGovernancePlainBallot({
  authority,
  networkId: NetworkId.parse(process.env.NETWORK_ID),
  referendumId: "ref-plain",
  owner: authority,
  amount: "5000",
  durationBlocks: 7_200,
  direction: "Aye",
}, { signal: writeController.signal, canonicalAuth });
console.log("ballot draft instructions", ballot.tx_instructions.length);

const zkOwner = "<i105-account-id>"; // canonical I105 account id for ZK public inputs
await torii.draftGovernanceZkBallotV1({
  authority,
  networkId: NetworkId.parse(process.env.NETWORK_ID),
  electionId: "ref-zk",
  backend: "halo2/ipa",
  envelope: Buffer.alloc(96, 0xcd),
  owner: zkOwner,
  amount: "5000",
  durationBlocks: 7_200,
  direction: "Aye",
}, { signal: writeController.signal, canonicalAuth });
```

`draftGovernancePlainBallot` and `draftGovernanceZkBallotV1` target the
standalone referendum subsystem. Parliament proposals use the attempt lifecycle
instead; the two paths are not interchangeable.

### Parliament lifecycle and automatic execution

```javascript
const attempt = await torii.getParliamentAttemptV1(
  process.env.GOVERNANCE_ATTEMPT_ID,
  { signal: writeController.signal, canonicalAuth },
);
console.log(attempt.attempt.id, attempt.certificate);
```

There is no client-submitted finalize, certificate-construction, or enact
instruction in V1. Once every required body has produced its final result,
Core creates the certificate and executes the certified effect at the exact
derived enactment height. A stale proposal head is superseded and a failed
effect is recorded as an execution failure; clients only submit public
lifecycle transitions and observe the resulting attempt state.

## ISO&nbsp;20022 bridge recipes

### Build pacs.008 / pacs.009 payloads

```javascript
import { buildPacs008Message } from "@iroha/iroha-js";

// retainedCustomerPayment contains the approved terms, including a typed
// networkId, uetr, settlementDate, linked IBANs and both customer agents.
const settlement = buildPacs008Message(retainedCustomerPayment);
```

The builders emit `DataPDU` with a business application header and a payment
document. Use `fromBic` and `toBic` when the authenticated participants differ
from the transfer agents. See the [SDK payment fields](../../../javascript/iroha_js/README.md#iso-20022-message-builders)
for the exact required terms.

### Submit and poll ISO messages

```javascript
import { ToriiClient } from "@iroha/iroha-js";

const torii = new ToriiClient(process.env.TORII_URL, { operatorSigningContext });

const status = await torii.submitIsoPacs008AndWait(settlement, {
  wait: {
    maxAttempts: Number(process.env.ISO_POLL_ATTEMPTS ?? 20),
    pollIntervalMs: Number(process.env.ISO_POLL_INTERVAL_MS ?? 3_000),
    resolveOnAccepted: process.env.ISO_RESOLVE_ON_ACCEPTED === "1",
    onPoll: ({ attempt, status: snapshot }) => {
      console.log(`[attempt ${attempt}] status=${snapshot?.status ?? "pending"}`);
    },
  },
});
console.log(status.message_id, status.status, status.transaction_hash);

// Already have a message id? Just wait for status changes.
await torii.waitForIsoMessageStatus(process.env.ISO_MESSAGE_ID, {
  maxAttempts: 10,
  pollIntervalMs: 2_000,
});
```

`resolveOnAccepted` requests early return on any `Accepted` observation.
The default waits for rejection or `Accepted` with `ACSC`. Once Torii provides
a `payload_hash`, later status records must carry the same hash. The helper
checks this before forwarding a copy to `onPoll`.

Both helpers throw `IsoMessageTimeoutError` if the bridge never reports a
terminal state. The lower-level `submitIsoPacs008` / `submitIsoPacs009` methods
return immediately when you need to orchestrate custom polling logic, and
`getIsoMessageStatus` exposes a single-shot lookup. Message ids are unique per
sender. If several participants sent you the same id, pass `{ sender }` with the
participant id of the one you mean.

### Related surfaces

- `torii.getSorafsPorWeeklyReport("2026-W05")` fetches the ISO-week PoR bundle
  referenced in the roadmap and can reuse the wait helpers above to build
  alerts/dashboards.
- `resolveAlias` / `resolveAliasByIndex` expose ISO bridge alias bindings so
  billing and reconciliation tools can prove account ownership before issuing a
  payment instruction.

### Troubleshooting ISO waits & capturing evidence

| Torii observation | How the default wait handles it |
|---|---|
| `Pending` or `Accepted` without `ACSC` | Continue polling even if a transaction hash is present. |
| `Accepted` with `ACSC` | Return the reported settlement. Independently verify the native effect before customer credit. |
| `Rejected` | Return the rejection. Inspect the reason and retained intent before retrying. |
| HTTP 403 for an unknown or inaccessible ID | Surface the error. Check the message ID and operator identity. |

When the helper exhausts `maxAttempts` it raises `IsoMessageTimeoutError`.
Keep the last status for diagnostics.

```javascript
import { ToriiClient, IsoMessageTimeoutError } from "@iroha/iroha-js";

try {
  await torii.waitForIsoMessageStatus(messageId, {
    pollIntervalMs: 3_000,
    maxAttempts: 12,
    onPoll: ({ attempt, status }) => {
      console.info(`[iso] attempt=${attempt} status=${status?.status ?? "pending"}`);
    },
  });
} catch (error) {
  if (error instanceof IsoMessageTimeoutError) {
    console.warn(
      `ISO message ${error.messageId} stalled after ${error.attempts} attempts`,
      error.lastStatus,
    );
    const latest = await torii.getIsoMessageStatus(error.messageId, {
      retryProfile: "iso-status",
    });
    console.warn("latest bridge snapshot", latest);
  } else {
    throw error;
  }
}
```

Store the status payload (or timeout snapshot) with the rest of the settlement
evidence:

1. Archive the PoR bundle surfaced by `getSorafsPorWeeklyReport` for the target
   ISO week; auditors expect the `.prom` metrics and JSON summary to match the
   settlement window noted in the ticket.
2. Capture the alias proof/lookup evidence (via `resolveAlias` or the ISO alias
   helper) that maps the IBAN/BIC/alias back to the on-ledger account.
3. Keep `waitForIsoMessageStatus` logs, the returned JSON, and any timeout
   exceptions in the release artefacts so the roadmap’s JS-06 gate can audit
   retries and error handling without scraping CI logs.

Automation tip: wire `onPoll` to your telemetry sink (OpenTelemetry, CloudWatch,
etc.) so failed attempts include the `message_id`, elapsed time, and current
status. This makes it easy to diff `ISO_RESOLVE_ON_ACCEPTED=1` runs against the
default wait for a bridge outcome and provides the audit trail referenced
in `specs/finance/settlement_iso_mapping.md`.
