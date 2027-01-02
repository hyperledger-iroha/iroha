# Iroha Client

This is the reusable client library for the first Hyperledger Iroha 3 release.
Use it to build applications that communicate with Iroha peers over HTTP and
WebSocket.

This crate is the reusable Rust SDK surface. The `iroha` command-line binary is
built from the separate [`iroha_cli`](../iroha_cli) crate.

Follow the [Iroha 3 Rust tutorial](https://docs.iroha.tech/guide/tutorials/rust.html)
for setup, configuration, and client examples.

## Features

HTTP uses reqwest 0.13 with the operating system certificate verifier by default.
The `tls-rustls-webpki-roots` feature keeps Mozilla roots explicit; disable default
features to select only that store. Enabling both rustls root profiles merges
Mozilla roots with platform trust. The `tls-native` profiles select native TLS.
WebSocket transports retain the corresponding native or Mozilla root feature.
Custom trust stores use `tls_certs_only`; certificate and hostname checks remain
mandatory. Cleartext loopback pools do not load trust roots or follow redirects.

* Submit one or several Iroha Special Instructions (ISI) as a Transaction to Iroha Peer
* Read Torii collections with one filter, sort and cursor language
* Request data based on Iroha Queries from a Peer

### Replaying a closed Parliament ballot

The [verifier example](examples/parliament_ballot_verify.rs) can retain public
finality proofs while checking a closed board. Use a dedicated private directory
for capture. The second invocation needs only public evidence and independently
trusted chain and network identifiers.

```text
parliament_ballot_verify --save-finality DIR CLIENT.toml CLOSED_BOARD.nrt SEAL_HEIGHT SEAL_POSITION
parliament_ballot_verify --offline CHAIN_LABEL NETWORK_ID DIR CLOSED_BOARD.nrt SEAL_HEIGHT SEAL_POSITION
```

Omit `--save-finality DIR` for a live read without capture. Each file, starting
with `height-00001.nrt`, holds one canonical Norito finality proof and is never
overwritten. A failed run may leave a partial archive. Use a fresh directory
for a new capture. Keep client configuration and wallet files out of the archive.
Both commands check the entire chain through closure and report the block count
for the opening-to-closure interval. Supply independently authenticated board
files for other scopes as trailing arguments where needed. Voter eligibility
and assignments require separate evidence under the
[ballot design](../../specs/parliament_private_ballot_design.md).

### Client examples

For account sharing, pass the complete I105 literal to
`iroha::qr::QrCode::utf8` at `EcLevel::M`. To request a payment, construct
`iroha::qr::payment::PaymentQrV1` with the wallet's network ID, recipient
I105 and `PaymentFields`. Call `render(chain_discriminant)` for a symbol or
`encode(chain_discriminant)` for its digits. Pass the configured network ID
and discriminant to `PaymentQrV1::decode`. The [payment request](../../specs/payment_qr.md)
is unsigned and requires payer review.

`Client::execute_taira_bfv_program(&policy, b"public fixture")` runs a
registered affine or programmed BFV policy using the configured Taira owner
account. Supply the active `RamLfeProgramPolicy` from a trusted view of the
same genesis. The client encrypts the input, signs the exact request and
checks the resolver's ML-DSA-87 receipt, network, expiry and input and output
hashes locally. The result contains the original `receipt` and canonical
Norito `output_ciphertext` bytes. This diagnostic BFV profile provides no
confidentiality. Use disposable keys and synthetic public data only.

`Client::post_taira_ram_lfe_affine([u8; 32])` signs a public test challenge
with the configured Taira account. The client checks the genesis, challenge,
RNS-BGV profile, all 32 affine outputs, ciphertext level and Galois count.
Use synthetic inputs only. The response provides no proof of execution,
security qualification or settlement receipt.

`Client::resolve_account_alias_rekey_authenticated(alias, anchor)` resolves an
alias only when its current controller is the pinned account or a native rekey
descendant. Ordinary alias reassignment breaks continuity. The signed request
and successful response bind the exact canonical `rekey_from_account_id`; a
server that omits or changes that echo is rejected. This is an authenticated
read from the configured ledger reader, not an independently verified finality
proof. The `_with_readers` variant uses explicitly selected readers with one
finite deadline and retries only unavailable transports; refusals, malformed
responses and exact absence stop immediately.

`Client::status().latest_ledger_height()` reads one header from
`/v1/ledger/headers?limit=1` even when telemetry is disabled. The blocking
client exposes the same method. Use the height to bound a scan. Settlement
still requires independently authenticated finality and execution evidence.

`Client::get_explorer_transaction_proof(entrypoint_hash)` reads selective Explorer
evidence with the configured native account signature. Every response status has a
16 MiB body ceiling. The JSON entry count applies separately from embedded binary
instructions. Certificate fields follow the native limits of 64 KiB for the header,
128 KiB for the quorum certificate and 512 KiB for the result preimage.
Typed native decoding checks the network,
selected input/output and header bindings. The returned `ExplorerTransactionProof`
is node-supplied evidence, not independently authenticated finality; verify its
certificate and inclusion against an independently pinned checkpoint before using
it for settlement. Hidden/private denials remain errors without whole-block fallback.

Transaction finality waits require state-resolved `Applied` status. Temporary
HTTP 429 responses repeat only the status read, respecting Torii's delta-seconds
`Retry-After` and the original wait deadline. A transient transport failure of
that read (a refused, reset or prematurely closed connection, or a transport
timeout) repeats it at the poll interval within the same deadline. Neither
resubmits the transaction; an exhausted deadline retains the last read error.
Other read failures end the wait at once, and one-shot status reads never repeat.

`VerifiedPaymentReceipt::verify` independently joins one direct `SettleAtomic`
payment to a successful certified Network output. Supply the network, signed
transaction hash and complete intent retained from the authorized request, plus
a `VerifiedSumeragiBlock` from the existing verifier rooted in independently
authenticated signed genesis. The receipt binds exact payer buckets, asset
scopes, recipients, quantities, reference metadata and the authenticated Nexus
fee record or its explicit absence. It needs no later block and accepts no
status-only or deserialized verification claim. PipelineGas carriers are explicitly
unsupported until their fee outcome has an authenticated receipt. Customer credit
still requires the application's durable `(NetworkId, SettlementId)` uniqueness
transaction. `SettlementId` contains the participating debit owner and a stable
business reference. When another carrier committed that same independently
retained intent, `verify_recovered` authenticates the original successful carrier
and returns its hash through the same verifier. A replay outcome's block locator
only selects evidence; it never grants receipt authority.

`AccountClient::state_rows(height, rows)` signs one canonical-network POST to
`/v1/ledger/state-proof/{height}` with exact ascending `(table, bare Norito key)`
selectors. It returns the bounded native `KeyedStateRowsV1` projection; callers
must run its shared `verify` method against their verified block and selected
schema. `account.kagemusha().fee_payout_rows(height, scheme, credit)` requests
exactly the payout row and runtime-selection cell needed by the native wallet.
See the [bridge evidence contract](../connect_norito_bridge/README.md#fee-payout-state-evidence)
for its exact grants and three-original acknowledgement inputs.

`AccountClient::native_payment` supplies the configured account and transport to
[the shared payment engine](../iroha_payment/README.md), which combines receipt
verification with submission and durable recovery. It accepts one payer-owned Global movement without escrow
legs. A settlement that also funds an escrow requires the composite settlement
path and does not open a payment return allowance. Supply a `NativePaymentRequest` with the complete intent and
fee authorization, durable `WorkflowStorage`, an `Arc<FileNativePaymentFinality>`,
and an independently rooted `SumeragiFinalityVerifier`. Open finality custody in
its own directory with a caller-retained encryption key and explicit byte allowance.
Recreate the operation with the same inputs and custody after
restart: `resume` uses only the original retained signed carrier, while `recover`
only reads and verifies evidence. Explicit `submit` authorizes a new paid attempt
with the reviewed fee intent. A second gateway can `resume` the original successful
payment by its payer-owned identity without signing. If no success or original
carrier is found, `resume` returns `NewAttemptAuthorizationRequired`. A timeout
or unavailable proof leaves the outcome unresolved; it does not authorize a
replacement payment.

`NativePaymentFullReturnRequest` derives one receiver-owned reverse payment
from a verified original. It preserves the original receipt and requires
separate authorization, fees and successful execution evidence for the return.
For a partial return, use `NativePaymentPartialReturnRequest::new` with the
verified original, a stable nonzero part number, the exact amount, expiry and fee
authorization. Reuse that part number across gateways and restarts for one
return. Changing the amount under the same part changes the signed intent and
prevents recovery of the old receipt under the new terms. Consensus enforces
the original principal as the combined ceiling for full and partial returns.
An ISO return report alone never authorizes a reverse movement.

`PaymentInbox` demonstrates the durable bank boundary over the existing
`WorkflowStorage` compare-and-store contract. Use a dedicated
`FileWorkflowStorage` directory or the same atomic unique-key transaction in the
bank's database. `credit` accepts only a `VerifiedPaymentReceipt` and an
independently selected customer/destination mapping. It publishes one immutable
customer-credit ledger entry and its pending notification together, keyed by
network and settlement ID. Retry the same receipt after an uncertain write;
reverify its original evidence after restart. The journal entry itself is the
credit, so do not follow it with a separate balance increment. Notification
delivery uses the same key and may repeat until acknowledged. A decoded bank
entry cannot construct a verified payment receipt.

`AccountClient::private_settlement` opens a durable operation over a
`PrivateSettlementRequest` containing independently prepared proof and encrypted
capsule artifacts. It checkpoints exact availability certificates before
promotion, resumes Prepare/Register/Commit/Finalize, and returns a
`VerifiedPrivateSettlementReceipt` only after successful execution is verified
against independently pinned genesis. `recover` reads and verifies without
uploading, signing or submitting. Reopening requires the original external
artifacts; the journal stores public certificates and carriers, never plaintext
witnesses or restricted proof/capsule blobs. This operation does not generate
proofs. If promotion lacks sufficient bound acknowledgements, `run` may restore
original provisional artifacts once per failed endpoint and verify that endpoint's
signed availability share before retrying promotion; the original certificate stays
unchanged. Upload acknowledgements are transport preflight, and the verified Prepare
certificate remains phase authority. Its transport/restart tests use synthetic execution with genuine
certificates; genuine prover and validator-network qualification remains open.

## Setup

**Requirements:** install
[Rust 1.99.1](https://www.rust-lang.org/learn/get-started), the toolchain pinned
for this workspace in the repository-root `rust-toolchain.toml`.

Add the following to the manifest file of your Rust project:

```toml
iroha = { git = "https://github.com/hyperledger-iroha/iroha.git", rev = "<IROHA_COMMIT>", package = "iroha" }
```

Pin `<IROHA_COMMIT>` to the revision deployed by your network. For a local
checkout, use `iroha = { path = "/path/to/iroha/crates/iroha" }`.

### Diagnostics

The client emits its diagnostics as [`tracing`](https://docs.rs/tracing) events;
install a `tracing` subscriber to see them. The SDK does not enable tracing's
`log` forwarding, so applications that only install a `log` logger receive no
client events by default. To forward them to `log`, enable the feature in your
own manifest:

```toml
tracing = { version = "0.1", features = ["log"] }
```

## Client construction

Construct an asynchronous client with `Client::builder(config).build()?`.
The builder immediately validates the endpoint, signing authority, address discriminant and
HTTP headers. Configure headers with `headers(...)`, HTTP transport with
`http_transport(Arc<dyn iroha::http::HttpTransport>)`, and WebSocket transport with
`stream_transport(Arc<dyn iroha::stream::StreamTransport>)` on the builder.
Configuration is fixed after construction. Native HTTP pools initialize on their
first corresponding HTTP use; asynchronous pool construction failures are returned
there through `iroha::Error`. The explicit blocking HTTP constructor is
`iroha::blocking::Client::with_http_transport(config, transport)?`.

Clones share their HTTP and stream transports and compatibility decision. To
change configuration, copy it with `client.to_builder()`, edit the builder, and
call `build()` to obtain a new context with a fresh compatibility cache and probe
coordinator. The copied builder retains both selected transports. When selecting
a different origin, choose its HTTP and operator credentials explicitly. Use
`builder.api_token(None)` to clear the typed listener credential, or
`builder.api_token(Some(secret))` to replace it for the new listener. Both calls
remove every `X-API-Token` spelling from generic header defaults; clearing
`builder.headers` alone does not clear the typed credential. The listener token
and the fresh operator signature authorize separate gates. Transport replacement
preserves an existing absolute request deadline.

For Parliament, each signerless submission, public board read and public attempt
read uses a fresh HTTP transport. It keeps the client's origin restrictions,
trust roots, routing policy and deadline. Registration and other signed requests
stay on the account transport. An injected backend must implement
`HttpTransport::isolated_ballot_transport` to support these three public routes.
The SDK refuses them before dispatch if isolation is unavailable. Separate
connections still expose network addresses and timing to peers.

`Config::http_transport_policy` defaults to `HttpTransportPolicy::Ordinary`.
Generated owned localnets select `DirectLoopback` explicitly. It requires cleartext
HTTP to exact `localhost`, an IPv4 loopback address, or `::1`, with no URL
credentials or fragments. The built-in local pools disable proxies, redirects and
native certificate-store loading; `localhost` resolves to loopback addresses. The
policy remains fixed through cloning, authority views and `to_builder()`, and
validates every HTTP request before dispatch, including injected transports. Remote
clients retain ordinary HTTP/HTTPS handling. This policy has no environment override.

Both built-in HTTP transports retain repeated response headers and enforce the
per-request body limit as bytes arrive. The asynchronous reader reserves body
storage as chunks arrive. The blocking reader caps its initial buffer
at 16 KiB. Both use fallible growth bounded by the configured limit.
Dispatch errors retain their typed cause and include at most the URL origin.
Credentials, paths, queries and fragments are omitted from the request context.

The built-in blocking transport uses a fixed-length reader for private settlement
availability shares and leg uploads larger than 1 MiB at the exact cleartext
loopback routes without a prefix or query. This limits bursts of socket-buffer
use during parallel proof uploads. The bytes, `Content-Length`, headers, transport
policy and deadline stay unchanged. Torii authenticates the full body before
settlement admission. A connection closed earlier may surface as an upload
error. A lost response never authorizes the transport to replay a POST.

Bind account operations with `client.account_client()?` and privileged operations
with `client.operator_client(operator_key_pair)?`. Synchronous applications use
`iroha::blocking`, which owns a reusable runtime and rejects calls from an async
runtime. `blocking::Client::with_request_deadline` retains that runtime and its HTTP
pools while binding the account context to the shorter deadline. Either view may
outlive the other; an expired deadline refuses HTTP dispatch. Remaining synchronous
capability methods and authority-owned operations are tracked in the repository's
first-release architecture redesign record.

Alias setup planning uses `client.plan_alias_setup(&request).await?`. It signs
the complete request, awaits asynchronous HTTP transport, and verifies the returned
plan against that request, the account, the network, and its expiry. Synchronous
callers use `iroha::blocking::Client::plan_alias_setup(&request)?`, which runs the
same transport and verification through the facade's owned runtime.

`account.kagemusha().load_issuance(...)`, `load_finality(...)` and `load_epoch(...)`
read bounded canonical Load receipts, receipt certificates with event paths, and
individual epoch-boundary certificates with the account's exact network
signature. The blocking account facade exposes the same methods. These reads
return data, not balance authority: the native wallet must verify BLS finality
against signed genesis and authenticated epoch changes, then bind the counted
event commitment to the exact retained receipt before signing its Advance.

Signed Iroha queries use `account.query_single(query).await?` for singular
lookups such as `FindAccountById`. Iterable signed queries
(`account.query(query)` with `iroha::query::AsyncQueryBuilderExt` imported)
stream typed rows through `execute().await?` and `next().await`. Each
continuation consumes its cursor before dispatch; a failed or cancelled
continuation ends that stream and cannot replay the signed request. When the
node reports more rows but returns no continuation cursor, the stream ends with
`QueryError::Truncated` instead of stopping silently. List collections with the
collection queries below.

The native `iroha::query::transaction_details_candidate_response_v1` helper converts
one canonical `PipelineTransactionDetailsResponse` into a single-row canonical
`QueryResponse` for selective finality verification. It bounds both frames and
checks local source/output bindings while preserving the exact committed row,
including rejection results. The caller retains the original details bytes. This
is only an untrusted candidate conversion: it does not authenticate execution,
choose a checkpoint, or replace the required consecutive native finality proofs.

## Collection queries

Domains, accounts, asset definitions, NFTs, RWA lots, account assets, asset
holders, transactions, account transactions and repo agreements share one query
language and one page envelope; the wire contract is
`specs/torii/collection_queries.md`.
Build a `ListQuery` with `iroha::collections` and read a `Collection`:

```rust
use iroha::{
    Error,
    client::Client,
    collections::{Collection, FilterExpr, ListQuery, SortKey, TryStreamExt as _, field},
    config::Config,
};

async fn list_definitions() -> eyre::Result<()> {
    let client = Client::builder(Config::load_file("client.toml")?).build()?;

    // Filter, sort and page size. `field(..)` builders and text filters
    // produce the same tree; `&`, `|` and `!` combine conditions.
    let query = ListQuery::new()
        .filter(field("owned_by").eq("sorau…") & field("metadata.tier").is_not_null())
        .sort_by(SortKey::desc("id"))
        .limit(50);
    let same: FilterExpr = r#"owned_by = "sorau…" and metadata.tier is not null"#.parse()?;
    assert_eq!(query.filter.as_ref(), Some(&same));

    // One page and its continuation.
    let page = client.list_page(&Collection::AssetDefinitions, &query).await?;
    if let Some(next) = query.next_page(&page) {
        let _second = client.list_page(&Collection::AssetDefinitions, &next).await?;
    }

    // Every row: `next_cursor` is followed lazily until the last page.
    let mut rows = client.list(Collection::AssetDefinitions, query);
    while let Some(row) = rows.try_next().await? {
        println!("{:?}", row.get("id"));
    }

    // Torii rejections carry the `{code, message, details}` envelope.
    let bad = ListQuery::new().filter(field("colour").eq("red"));
    match client.list_page(&Collection::AssetDefinitions, &bad).await {
        Err(Error::Api { error, .. }) if error.code() == "invalid_filter" => {
            let details = error.details();
            eprintln!(
                "{}; accepted fields: {:?}",
                error.message(),
                details.and_then(|details| details.expected())
            );
        }
        other => {
            other?;
        }
    }
    Ok(())
}
```

`Client` reads are public and unsigned. `client.account_client()?.list_page(..)`
and `.list(..)` add the account's canonical request signature, which only widens
visibility into restricted dataspaces; multisignature member contexts read
publicly. Parameterised collections carry their subject:
`Collection::AccountAssets(account_id)`, `Collection::AccountPermissions(account_id)`,
`Collection::AssetHolders(definition_id)`, `Collection::AccountTransactions(account_id)`
and `Collection::UaidManifests(uaid)`. Subscription plans and states use
`Collection::SubscriptionPlans` and `Collection::Subscriptions` with the same query
and page types. Pages require an explicit `next_cursor`; retired offset/count-mode
envelopes are rejected.

An authenticated collection read can return a capacity refusal while its State
view is busy. This remains a capacity error, with no anonymous fallback; it is
distinct from invalid credentials or a replayed request. A refused read is not
an empty collection and does not establish a payment outcome.

`Collection::Transactions`, `Collection::AccountTransactions`,
`Collection::ContractActivity`, and `Collection::ContractEvents` are history
collections (`Collection::is_history`): rows arrive newest first by
`block_height`, then `block_index`, and `sort`, `include_total` and `aggregate`
are rejected. A page may hold fewer rows than `limit`, or none, and still carry
a `next_cursor`; `list` keeps following it until it is absent. Bounds on
`block_height` in the filter's top-level `and` also bound Torii's scan, as in
`field("block_height").gte(1_200) & field("result_ok").eq(true)`.

Torii executes each collection query once over the caller-visible global state.
For collections that support totals and `POST` aggregates, visible rows contribute
exactly once even when they span several dataspace routes. Object and array literals
(only valid against `metadata.<key>`) exist only in the JSON form that the SDK
sends.

Queries are validated before dispatch: a query Torii would reject returns
`Error::InvalidListQuery` with the same code. `Error::code()` returns the code of
either error; `ApiError` also exposes the HTTP status, `details.field` (the
offending control), `expected`, `actual`, `hint`, the `x-iroha-reject-code`
header and `Retry-After`. Responses without an envelope remain `Error::Http`.

The blocking facade signs with its bound account and returns a lazy iterator:

```rust
use iroha::collections::{Collection, ListQuery};

fn print_domains(client: &iroha::blocking::Client) -> iroha::Result<()> {
    for domain in client.list(Collection::Domains, ListQuery::new().limit(200)) {
        println!("{:?}", domain?.get("id"));
    }
    Ok(())
}
```

## Node diagnostics

Use `client.status().get().await?` for the typed status document and
`client.status().version().await?` for the API version. Synchronous applications
use the same capability through `iroha::blocking::Client`, without `.await`.
The operation selects one response representation, enforces the context deadline
and rejects oversized or ambiguously labelled responses. Transport errors retain
their I/O category in `TransportErrorKind`; HTTP errors retain their bounded body.
Canonical committee responses retain `DecodeAttemptError` and native finality
errors as owned sources, distinguishing malformed bytes from an enclosing resource
refusal. Inspect error variants and fields; the top-level error is move-only.

Bind an operator with `client.operator_client(operator_key_pair)?`, then use
`operator.consensus().diagnostics().await?` for queue pressure, NPoS election state
and lane governance readiness. Synchronous callers use the same capability on
`iroha::blocking::OperatorClient`. These observations do not authenticate finality.

Public Nexus reads use `client.nexus().validator_committee(target_epoch).await?`
and `client.nexus().prepare_public_lane_plan(&request).await?`. The corresponding
capability on `iroha::blocking::Client` drives the same implementation. Committee
attachments still require independent native chain and genesis authentication.

Submission discovers the node's data-model version and signed-transaction schema
through public `/v1/node/capabilities` metadata before dispatching transaction
bytes. This probe omits canonical account authentication so a fresh account can
submit its registration. Configured transport headers, deadlines, response bounds
and exact version/schema checks still apply.

## Operator configuration

Bind the operator with `client.operator_client(operator_key_pair)?`, then read
`operator.configuration().get().await?`. The returned shared DTO includes the
confidential gas schedule. Configuration uses one operator-signed JSON request,
the context deadline and an 8-MiB response ceiling.

For synchronous operator-only work, construct
`iroha::blocking::OperatorClient::from_client(operator)?` and call
`operator.configuration().get()?`. This facade owns a reusable runtime without
requiring an account context. Public and account contexts have no configuration
capability.

## Event and block streams

Bind `let account = client.account_client()?`, then use
`account.events().subscribe(filters).await?` or
`account.blocks().subscribe(height).await?`. Filters must be nonempty; block
height is `NonZeroU64`, and the account must hold `CanReadAllLedgerData` to read
full signed blocks. These capabilities belong only to the account context.
Both sign the exact upgrade and use the `iroha-norito-v1` WebSocket subprotocol.

The owned streams implement `Stream<Item = iroha::Result<EventBox>>` or
`Stream<Item = iroha::Result<SignedBlock>>`. Initial subscription messages are
limited to 256 KiB and received messages to 64 MiB, including fragmentation.
Upgrade response bodies are limited to 64 KiB. Connection establishment and the
initial send share `torii_request_timeout`; zero disables that deadline.
Receiving has no implicit lifetime deadline. Use an async timeout when a read
needs one.

Call `stream.close().await?` to flush a close frame and release the connection.
Close uses the context request timeout, or five seconds when that timeout is
zero. A normal peer close (1000) ends the stream; abnormal close codes and reasons
remain in `Error::StreamClosed`. Decode, transport and protocol failures terminate
the stream. Dropping it releases I/O; it does not spawn cleanup or reconnect work.
Subscriptions never redirect, retry, resume or replay automatically.

`last_message_bytes()` reports the complete binary message size for the last
item delivered, including malformed binary messages. It is `None` before the
first item or after a transport failure without a delivered binary message.
Pending reads, local receive timeouts and normal completion preserve the last
observation. This metadata also exists on blocking streams. HTTP errors retain
an unambiguous `Retry-After` delta as `retry_after`; it is a hint for caller-owned
policy and never causes the SDK to retry.

For synchronous code, use
`iroha::blocking::AccountClient::from_client(account)?`, then the same capability
without `.await`. Its stream uses the reusable owned runtime:
`recv(Some(duration))` bounds one wait, `recv(None)` waits without an idle timeout,
and `close()` returns a typed result. `Ok(None)` means normal completion; a wait
expiry returns `Error::Timeout { operation: "stream.receive" }` and permits another
receive on the same subscription. Blocking calls reject execution inside an async
runtime. Custom stream connectors implement `StreamTransport` and `StreamSocket`;
the SDK retains request signing, protocol checks, deadlines and typed decoding.

## Kaigi calls

`iroha::kaigi` runs the client side of a call: who is in it, encrypted media,
admission to a relay, and payment for service. Media secrets stay off the ledger.

**Take a seat.** Make a `KaigiMediaIdentity` for each call and send its
`install(call)` instruction in the same transaction as `JoinKaigi` or
`CreateKaigi`. It puts the hash of a fresh media key on the ledger. No account key
is needed while the call runs, so multisig and hardware-backed accounts can take
part. Members are named by the account that first took the seat, also after a rekey.

**Follow the membership.** Keep one
[`CertifiedKaigiMediaRoster`](src/kaigi/certified.rs) per endpoint and call. Pass a
fresh independently verified Global block and the trusted selected schema to
`refresh` until it shows this member's seat. Members may read the call while they are
in it and need no other grant. An application with its own proof of committed rows can
use `KaigiMediaRoster::from_call`.

**Talk.** [`KaigiLive`](src/kaigi/live.rs) runs the call: it reads the membership again
with every block, makes and replaces keys, and sends and receives through a
`KaigiChannel`.

```rust,ignore
let mut live = KaigiLive::new(roster, identity, channel);
live.start_speaking()?;
loop {
    tokio::select! {
        event = live.next() => match event {
            Some(KaigiLiveEvent::Heard(heard)) => play(heard.speaker, heard.media),
            Some(KaigiLiveEvent::Ended(why)) => break show(why),
            Some(other) => show_state(other),
            None => break,
        },
        Some((block, schema)) = verified_blocks.recv() => live.follow(block, schema),
        Some(audio) = microphone.recv() => live.speak(&audio)?,
    }
}
```

A join, a departure or a changed media key replaces every group key. Members who
stay need no new handshake. While a membership read is under way, media goes on under the
previous roster for at most ten seconds. After a proof that fails or a node that refuses,
`Unverified` reports that media stands still, and it resumes by itself with the next
successful read. The lower layers are public as well: [`KaigiRoom`](src/kaigi/room.rs)
does the same without input or output, `KaigiMediaOffer` and `KaigiMediaSession` serve
a pair, and [`group`](src/kaigi/group.rs) one speaker's stream.

**Reach a hub.** With the feature `kaigi-soranet`,
[`KaigiRelayChannel`](src/kaigi/soranet.rs) carries the call over a SoraNet relay and a
Kaigi hub, and changes relays when one fails. The call host runs a `KaigiRouteDesk`: it
answers a member's signed request with a one-use ticket for one relay, and ends the
sessions of members who left. Members reach the desk through a `KaigiHostLine` that the
application provides. After `Ended(Over)` the host calls
`live.into_channel().end_call()`, which ends every session at once. The `iroha_kaigi_route` crate has the hub.

**Pay for service.** A member funds a deposit, and
[`KaigiUsagePayer`](src/kaigi/usage.rs) signs cumulative vouchers for the time in
which authenticated frames arrived. `KaigiUsagePayee` checks them for the host and
builds the claim. The ledger pays the least of the acknowledged, the metered and
the funded amount. A voucher says how long service lasted and nothing about its
quality.

Keys carry at most 64 MiB for at most five minutes, by committed time and by a local
clock. Media uses ChaCha20-Poly1305 with a key per frame, after an X25519 exchange
that the media keys sign. This is not post-quantum encryption, whichever media key
is used. The transport sees addresses, times, sizes and media public keys. The
ledger shows its readers which accounts are in a call, in either privacy mode. This
module has no media codec.

## Subscription drafts

Subscription preparation returns a typed `SubscriptionDraft`; its payload variant
owns `Box<TransactionPayload>`, and its instruction variant owns the instruction
list. Its JSON representation retains the `kind` and `value` fields. Preparation
futures are `Send`, and signing remains an explicit account operation.

The gateway-compliance control methods on `Client` share the canonical HTTP projections and
request-idempotency binding in `iroha_torii_shared::sorafs_gateway_compliance_api`. Status, stage,
acknowledge and promote each use one bounded account-signed request under the existing deadline,
without retries. Signed catalogs and acknowledgements use the sole `sorafs_manifest` protocol
owner. Caller-selected trust is not network authentication, and returned status/action fields are
runtime observations, not current native eligibility or package-read authority. Original signing,
genuine reload observation and crash recovery belong to the managed publisher.

## Durable workflows

`AccountClient::bootstrap_workflow`, `dkg_workflow` and `threshold_opening_workflow` return a
durable handle for a sequence of transactions and off-chain rounds. A workflow is not atomic across
its steps: each transaction is atomic by itself, a finalized step is never rolled back, and every
result carries a progress report that lists confirmed, unresolved and not-started steps.

The handle offers `run`, `recover` (ledger reads only), `cancel` and `progress`. The journal is kept
in caller-supplied storage: `FileWorkflowStorage` is durable and owner-private,
`MemoryWorkflowStorage` is for tests. After an interruption, `run` first reads the committed outcome
of the persisted transaction identity and only then continues. A submission timeout is reported as
`SubmissionOutcomeUnknown` until that read resolves it, and the transaction is not rebuilt or
resubmitted while it may still commit. Capability logic (payloads, rounds, custody) comes from a
`WorkflowDriver`; the module contains no key-generation or threshold cryptography.

The contract is `specs/zk_durable_workflow.md`; its fixtures are in `fixtures/zk/workflow_v1/`.

## One-call and prepared operation contract

`client::operation_contract` renders the machine-readable form of the shared one-call and prepared
operation contract, `specs/zk_operation_contract.md`, into `fixtures/zk/operation_v1/contract.json`:
calls and stages, durable states, typed errors, artifact fields, batch bounds, custody, local
verification, finality modes and dispatch classification. The contract is provisional, pending the
plan author's review. `execute_operation` and its advanced calls are not implemented yet.

## Examples

The [disposable KAGEMUSHA eligibility operator](examples/kagemusha_eligibility_operator.md)
connects the canonical enrollment middleware adapter to an atomically published
current-state image and a local authenticated HTTPS supervisor. It supports
explicit SchemeOperator test campaigns; platform enrollment and network
authority remain owned by the native issuer.

The [one-shot KAGEMUSHA enrollment client](examples/kagemusha_enrollment_once.rs)
sends one exact, SHA-256-selected Native service envelope through the canonical
account-authenticated SDK transport. Its private `client.toml` selects the
chain/network, actual Torii URL, transport policy, bounded request timeout and
account; the only private-key reference is `account.key` in that same directory.
HTTPS uses the ordinary transport; explicit HTTP is restricted to direct loopback.
The example retains the request and a dispatch record before its one POST, then
the canonical response and closed outcome. Missing completion after dispatch
remains unknown. It neither retries automatically nor replaces enrollment/key
identity. Build and test it with `scripts/cargo_fast.sh -- build -p iroha --example
kagemusha_enrollment_once` and `scripts/cargo_fast.sh -- test -p iroha --example
kagemusha_enrollment_once`; `--help` lists the six explicit arguments.

We highly recommend looking at the sample [`iroha_cli`](../iroha_cli) binary
crate, which builds the `iroha` executable, as well as our
[tutorial](https://docs.iroha.tech/guide/tutorials/rust.html) for more examples
and explanations.

### Address formatting

`account_address::encode_account_id_to_i105(&account, network_prefix)` requires
an explicit address prefix. Obtain it from an immutable client with
`client.account_chain_discriminant()` when rendering an address for that
context. Concurrent clients can render different networks without changing
process-global settings. The SDK helper module exposes no global prefix setter
or getter; the data model's remaining default-formatting API is separate work.

Explorer feeds use `Collection::ExplorerAccounts`, `ExplorerDomains`,
`ExplorerAssetDefinitions`, `ExplorerAssets`, `ExplorerNfts`, `ExplorerRwas`,
`ExplorerBlocks`, `ExplorerTransactions`, `ExplorerTransactionsLatest`,
`ExplorerInstructions` and `ExplorerInstructionsLatest`. They retain bounded
fixed-order reads with shared filter/select/limit/cursor controls. Iterate
until the cursor ends, including after empty pages. Account movements use
`Collection::AccountHistory(account_id)` with the same history controls.

`AccountClient::native_payment` binds a `NativePaymentRequest`, durable
`WorkflowStorage`, caller-key `FileNativePaymentFinality` custody and an
independently selected `SumeragiFinalityVerifier` into a
resumable direct Global payment. `submit` explicitly authorizes a paid attempt;
`resume` cannot build or sign another carrier, even when rejected-retry options
are set. Both return only an opaque verified original receipt. A fresh gateway
without verified success or a retained carrier receives
`NewAttemptAuthorizationRequired` from `resume`; `recover` performs no signing or
dispatch. The existing workflow journal
retains exact carrier identities and a bounded completion locator, whose evidence
is reverified from authenticated custody or the network after restart. Separate bounded finality custody retains
the original payment's authenticated prefix and pinned outcome evidence, so a
cold restart can continue beyond one proof-read allowance. It remains bound to
the original genesis, payment and exact carrier. Encrypted bytes alone grant
no outcome authority. Within a single read, identical
complete checkpoints may share one verified block. Each carrier and business
pin still has its identity and outcome checked independently. For the next
height, the SDK retains the original HTTP proof with its decoded proposal until
the selected verifier authenticates the parent, committee, schedule and
availability. Only a successful checkpoint write advances shared progress.
Same-height proofs still require independent certificate verification. An
enclosing decoder budget retains every original verification charge. A rejected
duplicate carrier remains rejected even when original business success is
recovered. Status-only expiry,
local read limits and failed reads never authorize a new payment identity.
Before signing or dispatching restored bytes, the operation checks their exact
payment and fee authorization against the retained request; journal digests alone
grant no monetary authority. See
[`specs/zk_durable_workflow.md`](../../specs/zk_durable_workflow.md) for the exact
first-release layout, scope and online recovery contract.

`NativePaymentFullReturnRequest` and `NativePaymentPartialReturnRequest`
derive receiver-owned identities from a verified original. A partial return
also binds the receiver's part number.
Call `open_finality` on either request to open a record for its exact terms
and fees. Use `AccountClient::native_payment_return` with an independent verifier
or `AccountClient::native_payment_return_with_session` to reuse a verified
prefix. Each return keeps its own workflow identity and finality record.
Both operations support `submit`, `resume` and read-only `recover`.
`VerifiedPaymentReturn` retains both successful receipts. A return needs its
own explicit authorization and cannot serve as another return's original.

`AccountClient::private_settlement` accepts already prepared confidential
settlement materials, durable workflow storage, caller-key
`FilePrivateSettlementFinality` custody and an independently rooted verifier.
It owns their durable submission/recovery workflow.
Independent requests to the four members of one private-settlement committee run
concurrently. Every started request joins before roster-ordered response checks,
quorum selection or phase handoff. Availability, promotion, Prepare, Commit,
recovery and auditor calls retain the same exact certificate and quorum rules.
Legs are independent committees: within one phase at most four legs, so sixteen
requests, are in flight together, and every started leg joins before any result
is used. Results are read in leg order, so the first leg that failed or has no
certificate yet decides the phase exactly as a leg-by-leg loop would; later legs
of that window have already been asked, later phases never start. Every
availability certificate is durable before any promotion, every promotion joins
before any Prepare vote, and Register finality precedes every Commit vote.
Request and leg workers run in the calling thread's Tokio runtime context, if it
has one, so a call made inside an async runtime is refused as it would be without
the fan-out.
Availability validates and encodes one immutable payload per committee, while
transport retains a separate owned body and fresh signature for every endpoint.
Genuine native wallet/prover/sealer orchestration belongs to the separate internal
[`iroha_private_settlement`](../iroha_private_settlement) crate. Construct its
`OneCallPrivateSettlementOperation::new(account, request, storage, artifacts,
wallet, verifier)` with an owned `AccountClient`; the native prover is outside
the base SDK dependency boundary. That operation acquires authenticated context,
checks caller-held restricted openings and prepares materials for the SDK
workflow. Callers retain genesis/schema pins, exact private business terms,
original wallet reservations and the encrypted artifact key. Recovery reopens
and independently verifies the original context/proofs without reserving inputs,
proving, signing or sending transactions; `run` explicitly continues preparation.
`FilePrivateSettlementWallet` provides bounded encrypted custody for explicitly
staged native input authorizations and openings. `VerifiedPrivateSettlementOutcome`
distinguishes successful settlement from successful Abort execution. Native
verification binds either result to the complete original request before one
atomic wallet update consumes or releases all pending legs. An Abort at the
final tip can be recovered even before Prepare completes. If local cleanup
fails, the typed reconciliation result preserves the verified outcome and
original failure for safe retry.
Whole-network one-call qualification remains open.
The current context transport requires `CanReadAllLedgerData` because its complete
World hashes disclose unrelated row identities and low-entropy values. A bank's
selected-dataspace grants do not authorize that response; scoped authenticated
context proofs remain unfinished.

`Client::get_asset_fi_context_snapshot` requests one owner-authorized FI context
using explicit ephemeral/bounded query execution. It bounds the encoded response
and rejects incomplete, cursor-bearing or changed-selector results. The returned
snapshot is an untrusted observation; only exact native assertion execution and
independent finality verification can authenticate its use in a wallet review.
