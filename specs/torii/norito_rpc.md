## Norito-RPC Transport (NRPC-1)

Status: Accepted 2026-03-21  
Owners: Torii Platform, SDK Program Lead  
Roadmap reference: NRPC-1 -- Norito-RPC transport RFC publication  
Canonical specification: `specs/torii/nrpc_spec.md`

### 1. Goals & Scope

Torii uses Norito for typed HTTP requests and responses on routes that
support it. The request extractor determines the wire format. An ordinary
Norito frame starts with a header, while versioned messages also carry the
version prefix required by their route. JSON-only responses have their own
media-type constraints.

The scope covers synchronous HTTP request/response exchanges. Streaming and
relay tunnelling reuse the same Norito frame format; the SNNet-11 SoraNet
bridge now ships with blinded channel ids, padding, and GAR category rules
documented alongside the streaming codec (`norito_streaming.md`) and
SoraNet handshake guide (`specs/soranet_handshake.md`).

### 2. Transport Summary

- **Endpoint**: identical host/port as `/v1/pipeline`; TLS requirements and
  reverse-proxy guidance remain unchanged.
- **HTTP version**: Torii accepts HTTP/1.1 and HTTP/2. The `Content-Type`
  determines whether a request is treated as Norito-RPC.
- **Authentication** follows the selected route. The canary gate additionally
  requires exactly one `X-API-Token` from the configured allowlist.
- **Connection gating** tracks Norito requests under `ConnScheme::NoritoRpc`.
  See [the stage gates](nrpc_spec.md#11-transport-configuration--stage-gates).

### 3. Media Types & Negotiation

Supply one parameter-free `Content-Type: application/x-norito` for binary
requests. A route using `NoritoJson<T>` can also accept a JSON body with a
JSON content type. Choose the response representation independently.

For dual-format responses, [`select_response_format`](../../crates/iroha_torii/src/utils.rs)
uses the most specific matching `Accept` range for each representation.
The first range wins at equal specificity. A zero quality excludes that
representation even if a wildcard would allow it. Torii compares the remaining
representations by quality, then specificity. Explicit ties between
`application/json` and `application/x-norito` select Norito. Omitted `Accept`
and lone `*/*` or `application/*` select JSON.

The parser recognizes JSON suffixes, `charset=utf-8` for JSON and `version=1`
for Norito in `Accept`. Unmatched parameters can exclude a range. An invalid
`Accept` header or no acceptable representation yields `406`. A JSON-only
handler rejects a binary-only `Accept`.

### 4. Norito Envelope

Within an ordinary or versioned message, the Norito frame begins with the header defined in
`crates/norito/src/core.rs`. The header is 40 bytes long and encodes integrity
and layout metadata as shown below:

| Offset | Field        | Type     | Notes                                     |
| ------ | ----------- | -------- | ----------------------------------------- |
| 0      | Magic       | `[u8;4]` | ASCII `NRT0`; rejects malformed payloads. |
| 4      | Major       | `u8`     | Current value `0`; mismatches return 400. |
| 5      | Minor       | `u8`     | Fixed `0`; any other value is rejected.   |
| 6      | Schema hash | `[u8;16]`| Deterministic hash of the message type.   |
| 22     | Compression | `u8`     | `0 = none`, `1 = zstd`.                   |
| 23     | Length      | `u64`    | Uncompressed payload length in bytes.     |
| 31     | CRC64       | `u64`    | CRC64-XZ (ECMA polynomial, reflected, init/xor all ones) over the payload. |
| 39     | Flags       | `u8`     | Layout bits: `0x00` (fixed-width per-value prefixes) or `0x02` (`COMPACT_LEN`); every other bit is rejected. |

The decoder validates the version, schema, compression and layout flags.
The length and CRC64 cover the uncompressed payload. See the [wire format](../../norito.md#header)
and [extractor error mapping](nrpc_spec.md#4-error-semantics).

### 5. Request Semantics

1. Check the route's request type. For ordinary `Norito<T>` use
   `norito::to_bytes(&payload)` or an equivalent SDK encoder. For
   `NoritoVersioned<T>` use the type's versioned encoding, including its
   version prefix. A plain frame is insufficient for a signed query.
2. Use the route's HTTP method, request media type and required
   authorization. Set `Accept` when requesting a particular representation.
3. URL-encode query parameters separately from the body.

For the submission below, prepare `signed_transaction.norito` with the SDK's
transaction signer. The file must contain the complete versioned V1 signed
transaction. A standalone encoded instruction cannot be submitted directly.
Use the deployment’s Torii base URL. If the route requires a bearer token,
add `-H "Authorization: Bearer $TOKEN"` to the request.

```bash
curl --include \
  -H 'Content-Type: application/x-norito' \
  -H 'Accept: application/x-norito' \
  --data-binary @signed_transaction.norito \
  "${TORII_URL%/}/v1/pipeline/transactions"
```

An HTTP `202` acknowledges admission. Check the transaction hash and wait for
authoritative status before treating a transaction as applied.

### 6. Response Semantics

Use the returned `Content-Type` and the specific route's response schema.
Typed handlers can negotiate a Norito or JSON response. Dynamic JSON routes
that use `negotiate_json_only_response` return JSON. Decode an error using
its own status, headers and body, even when the success type is known.

### 7. Message Catalogue

| Group | Representative routes | Request types | Response shape | Notes |
| --- | --- | --- | --- | --- |
| Signed queries | `POST /v1/query` | `SignedQuery` via `NoritoVersioned`; its signed payload contains mandatory `NetworkId`, authority, creation time, nonzero TTL, 32-byte nonce, and exact query request | Norito or JSON query result depending on `Accept` | Torii validates exact genesis lineage and freshness, verifies the signature, then atomically consumes the nonce before authorization/execution. Bodies are one-shot: clients must not retry or follow redirects with the same signed bytes after dispatch. |
| Contracts & verifying keys | `POST /v1/contracts/{aliases,call,call/simulate,view,call/multisig/propose,call/multisig/approve}`; `POST /v1/zk/vk/{register,update}` | `SetContractAliasDto`, `ContractCallDto`, `ContractCallSimulateDto`, `ContractViewDto`, `MultisigContractCallProposeDto`, `MultisigContractCallApproveDto`, `ZkVkRegisterDto`, `ZkVkUpdateDto` | Structured Norito/JSON contract responses; strict `AppApiTransactionDraftDto` payloads for unsigned writes | Each DTO is decoded through `NoritoJson<T>` so callers may send Norito or Norito-backed JSON. Mutation schemas reject signing secrets. Torii either prepares a canonical unsigned payload for local signing or verifies an explicit detached signature; it never accepts a private key. Deployment likewise uses locally signed native transactions rather than a Torii deployment DTO. Public runtime calls build compact `Executable::ContractCall` transactions by reference, so Norito-RPC callers do not resend full contract bytecode/manifests on every invocation. |
| Collection queries | The [17 collections and 11 Explorer feeds](collection_queries.md#endpoints), including permissions, subscriptions, UAID manifests, account history and contract activity/events; `GET` and `POST …/query`, except transactions use only `POST /v1/transactions/query` | `ListQuery`: `filter`, `sort`, `select`, `limit`, `cursor` and `include_total` as query parameters or a JSON body; `aggregate` only in the `POST` body | JSON page `{items, next_cursor, total?}` | Each query executes once over the caller-visible global state for exact supported totals and aggregates. Controls are validated against the collection's field table; cursors bind collection, scope, filter, sort and aggregate. History and Explorer feeds use fixed order and reject `sort`, `include_total=true` and `aggregate`. Asset-holder aggregates run on the published query projection archive and return `projection_archive_unavailable` while it is incomplete. |
| ZK proof orchestration | `POST /v1/zk/{roots,verify,submit-proof,vote/tally}`; `GET /v1/zk/proofs{,/count}` | `ZkRootsGetRequestDto`, `ZkVoteGetTallyRequestDto`, batch envelopes for proof submission | Norito structs (`ProofRootsResponse`, `ProofVoteTallyDto`, etc.) selected by `Accept` | NORITO requests reject malformed payloads before reaching business logic (`crates/iroha_torii/src/zk_prover.rs:985`), preserving deterministic proof verification. |
| SoraFS storage APIs | `/v1/sorafs/{pin,capacity,replication,por,pdp,pop}/*` | caller-signed `SignedTransaction`, capacity declaration/telemetry records, and typed PoR/PDP/PoP payloads | Norito acknowledgements with policy enforcement metadata | All admissions run through shared helpers that emit deterministic telemetry and queue transactions when on-chain mutations are required. |
| Connect pairing | `POST /v1/connect/session` (plus `DELETE/GET` companions) | `ConnectSessionRequest` | Norito `ConnectSessionResponse` / status DTOs | Sessions inherit the same Norito negotiation so wallets and dApps can reuse binary codecs while bridging to WebSocket upgrades. |

The catalogue lists representative handlers. Check the [routing code](../../crates/iroha_torii/src/routing.rs) for each request
extractor and response type before selecting the media types for an SDK call.

### 8. Error Semantics

- The [ordinary extractor](nrpc_spec.md#4-error-semantics) returns typed
  errors for invalid bodies and resource limits. A gate rejection can
  precede extraction.
- [`Error::query_status_code`](../../crates/iroha_torii/src/lib.rs) maps
  permission denial to `403`, missing query results to `404` and expired
  queries to `410`.
- `Error::PushIntoQueue` uses the [queue error mapping](../../crates/iroha_torii/src/queue_rejection_metadata.rs).
  Read the response for queue depth, capacity and retry hints where supplied.
  Check the original transaction's status before considering a new submission.

### 9. Control Channels & Observability

`/rpc/capabilities` and `/rpc/ping` report the Norito-RPC settings. Ping
also reports `ok` and `unix_time_ms`. See the [stage gates](nrpc_spec.md#11-transport-configuration--stage-gates)
and [telemetry reference](norito_rpc_telemetry.md).

### 10. Coexistence With `/v1/pipeline`

On routes supporting both encodings, clients use the same path and select the
request format with `Content-Type` and the response format with `Accept`.
The two choices are independent. For example, a client can send a versioned
Norito signed query to `POST /v1/query` and request a JSON response.

### 11. Client Support Matrix

The low-level `NoritoRpcClient.call` helpers take an already encoded payload
and return response bytes. They default to `POST` and
`Content-Type: application/x-norito`. Use a route-specific SDK method when the
operation also requires signing, replay protection or receipt validation.

| Client implementation | API and response handling |
| --- | --- |
| [Rust](../../crates/iroha/src/client.rs) | `iroha::client::Client` uses `ClientBuilder.wire_format_preference` for negotiated reads such as [node status](../../crates/iroha/src/client/status.rs). The default `WireFormatPreference::NoritoPreferred` also accepts JSON. `NoritoOnly` and `JsonOnly` restrict the response format. |
| [Kotlin and Java](../../kotlin/core-jvm/src/main/java/org/hyperledger/iroha/sdk/client/NoritoRpcClient.kt) | The canonical JVM and Android API is `org.hyperledger.iroha.sdk.client.NoritoRpcClient`. Create it with `ClientConfig.toNoritoRpcClient()` or `HttpClientTransport.newNoritoRpcClient()`. `call` returns a `ByteArray`. The default `NORITO_PREFERRED` also accepts JSON. Use `NoritoRpcRequestOptions` for per-call overrides. |
| [JavaScript and TypeScript](../../javascript/iroha_js/src/noritoRpcClient.js) | `@iroha/iroha-js` exports `NoritoRpcClient` and [instruction codecs](../../javascript/iroha_js/src/norito.js). `await rpc.call(path, payload, options)` requests Norito by default and returns a `Uint8Array`. Fetch uses `redirect: "error"`. |
| [Python](../../python/iroha_python/src/iroha_python/norito_rpc.py) | `iroha_python.NoritoRpcClient` takes a `NoritoRpcConfig`. `call(path, payload)` takes immutable `bytes`, disables redirects and retries, and returns bounded `bytes`. The successful response media type must match `accept`, which defaults to Norito. |
| [Swift](../../IrohaSwift/Sources/IrohaSwift/NoritoRpcClient.swift) | `try await rpc.call(path: path, payload: data)` sends and returns `Data`. The default `Accept` is Norito. Set `accept: nil` to omit the header. |
| [C#](../../csharp/src/Hyperledger.Iroha.Sdk/Torii/ToriiClient.cs) | `ToriiClient.SubmitSignedQueryAsync` sends a versioned Norito signed query once using the SDK-managed transport. It requests JSON and returns a `JsonDocument` when awaited. |

The [JavaScript](../../javascript/iroha_js/test/noritoRpcClient.test.js),
[Python](../../python/iroha_python/tests/norito_rpc_test.py) and
[Swift](../../IrohaSwift/Tests/IrohaSwiftTests/NoritoRpcClientTests.swift)
transport tests show how the helpers set headers and handle responses.
The [shared fixtures](../../fixtures/norito_rpc/) separately exercise wire
encoding across SDKs.

### 12. Fixture verification

- Norito streaming and relay encapsulation are documented in
  `specs/norito_streaming.md`,
  `specs/norito_streaming_transport_design.md`, and
  `specs/soranet/spec.md`.
- OpenAPI and Norito fixture automation is available through
  `cargo run -p xtask --features dev-tools --bin xtask -- openapi`,
  `cargo run --locked -p xtask --features dev-tools --bin xtask --
  norito-rpc-fixtures --output-root <absent-absolute-external-root>`, and `cargo run
  --locked -p xtask --features dev-tools --bin xtask -- norito-rpc-verify`.
  Render at two independent absent roots and, before any tracked update, require
  identical exact path sets, entry types, modes, completion manifests, and
  every file byte. Apply the reviewed identity-relative patch from either sealed
  root, then run the verifier. Record cadence evidence directly with
  `norito-rpc-verify --json-out <report-path>` under `artifacts/norito_rpc/`.

### 13. References

Use the [protocol specification](nrpc_spec.md) for stage configuration and
the [Norito header reference](../../norito.md#header) for version and layout
checks. Public guidance lives in [Iroha Docs](https://docs.iroha.tech/).
