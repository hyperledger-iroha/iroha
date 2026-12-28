# Hyperledger Iroha SDK for .NET

The C# SDK is the typed .NET 10 client for Hyperledger Iroha 3's V1 protocol.
Coordinate changes to shared parser vocabulary across SDKs.

For operator and protocol documentation, see [docs.iroha.tech](https://docs.iroha.tech/).
This file focuses on getting a .NET application connected safely.

Contract-artifact reads and verified-source jobs use `ContractArtifactId(dataspaceId,
codeHash)` and canonical request credentials. The data space ID is an explicit `ulong` and
the hash is the lowercase marked hash of the complete `.to` artifact. Responses bind
both the configured network and requested artifact identity, and bytecode reads verify
the domain-separated complete-artifact hash. Singular manifest queries use
`FindContractManifestByArtifactId` with the same identity.
Singular queries use the current native query discriminants and Norito newtype
framing. Domain endorsement queries and domain transfer/metadata instructions require the fully qualified `domain.dataspace`
identity, for example `banka.universal`.
These operations require the ABI-34 Rust domain validator and exact canonical ASCII
labels, including admitted IDNA A-labels; raw Unicode and alternate spellings are
rejected. The native pinned UTS-46 owner also decides underscore and hyphen admission.
Name encoding uses the ABI-34 Rust NFC validator and requires its dedicated export.
Names retain exact canonical Unicode spelling within 255 UTF-8 bytes; reserved
separators, noncanonical NFC and invalid UTF-16 input are rejected before encoding.
NFT instructions use the same fully qualified domain inside `name$domain.dataspace`.
Typed transfer, metadata and trigger instructions preserve the native enum struct
field and the `TriggerId`/`Json` newtype fields; transaction metadata uses that same
`Json` encoder.

## Requirements

- .NET SDK 10.0.403, as pinned by `global.json`; consumers require .NET 10 or newer
- A Torii endpoint
- The exact genesis-derived `NetworkId` for authenticated requests
- A canonical, domainless I105 account ID and its 32-byte Ed25519 seed for signing

An account ID is the 50-byte commitment `header · curve_id · BLAKE2b-384(controller)` of
`specs/account_id_commitment.md`; it carries no key or policy. Parsing an ID (I105 text,
canonical hex or Norito bytes) is managed and complete. Building an ID from a public key
(`AccountAddress.FromPublicKey`, `Ed25519KeyPair.ToAccountAddress`) admits the key through
the packaged ABI-34 Rust bridge for the current runtime identifier. Privacy and native
SoraFS validation use the same bridge.

Identifier policies expose an immutable `ToriiRamFheProfile` through the existing
`GetIdentifierPoliciesAsync()` response. Its unsigned dimensions, encrypted-input
mode and exact initializer descriptor hash are validated during decoding; absent
profiles remain `null`. The profile describes public parameters and does not grant
execution-proof availability.

Binding-only IVM verifier labels are retired and rejected. Production proof-backed IVM invocation remains closed until the complete native execution relation and finalized State authority are implemented and qualified.

Privacy archive queries and validation run on the caller's ordinary stack. They
do not create enlarged-stack threads. Native result bounds, owned input snapshots
and native-buffer cleanup apply on that same call path.

Exact12 capability admission requires authenticated HTTPS Torii reads, the configured
`NetworkId`, and native validation of the canonical runtime manifest. Its top-level
network must match the authenticated client. Availability derives from the executable
compiled tuple and current per-protocol governance; release/deployment diagnostics
are not runtime prerequisites. The admission token revalidates the exact archive,
network and local tuple at construction. Offline decoded archives are inspection data and cannot grant admission.

## Add the SDK

From a consuming project after the package is published:

```bash
dotnet add package Hyperledger.Iroha.Sdk --version 0.1.0
```

Inside this repository, use a project reference:

```xml
<ProjectReference Include="path/to/iroha/csharp/src/Hyperledger.Iroha.Sdk/Hyperledger.Iroha.Sdk.csproj" />
```

## Five-minute start

Anonymous, replay-safe reads need only the endpoint:

```csharp
using Hyperledger.Iroha;

using var client = new IrohaClient(new Uri("https://torii.example"));
var health = await client.Torii.GetHealthAsync(cancellationToken);
Console.WriteLine(health);
```

Authenticated routes use canonical request credentials and an exact `NetworkId`:

```csharp
using System.Security.Cryptography;
using Hyperledger.Iroha;
using Hyperledger.Iroha.Http;
using Hyperledger.Iroha.Torii;

var seed = Convert.FromHexString(seedHex);
try
{
    using var credentials = new CanonicalRequestCredentials(accountId, seed);
    using var client = new IrohaClient(
        new Uri("https://torii.example"),
        new ToriiClientOptions
        {
            NetworkId = NetworkId.Parse(networkIdFromGenesis),
            CanonicalRequestCredentials = credentials,
        });

    var capabilities = await client.Torii.GetNodeCapabilitiesAsync(cancellationToken);
}
finally
{
    CryptographicOperations.ZeroMemory(seed);
}
```

`CanonicalRequestCredentials` snapshots the seed, never exposes it through the public
API, and zeros its owned copy when disposed. `Ed25519KeyPair` follows the same ownership
model; its deliberately named `ExportPrivateKeySeed()` returns a caller-owned secret
that must also be zeroed.

## Query collections

Every Torii collection uses one query language and one page envelope
(`{"items": [...], "next_cursor": ..., "total": ...}`; see
`specs/torii/collection_queries.md`). `ToriiClient` exposes collections as
`ToriiCollection<T>` values with typed rows: `Domains`, `Accounts`, `AssetDefinitions`,
`Nfts`, `Rwas`, `RepoAgreements`, `AccountAssets(accountId)`,
`AssetHolders(assetDefinitionId)`, `Transactions`, `AccountTransactions(accountId)`,
`AccountPermissions(accountId)`, `SubscriptionPlans`, `Subscriptions` and
`UaidManifests(uaid)`. `ContractActivity`, `ContractEvents` and
`AccountHistory(accountId)` expose history rows as JSON objects with the same
filter/select/limit/cursor controls. Page envelopes require an explicit
`next_cursor` (null or a nonempty token) and reject retired or unknown fields.
Explorer collections use the same API: `ExplorerAccounts`, `ExplorerDomains`,
`ExplorerAssetDefinitions`, `ExplorerAssets`, `ExplorerNfts`, `ExplorerRwas`,
`ExplorerBlocks`, `ExplorerTransactions`, `ExplorerLatestTransactions`,
`ExplorerInstructions` and `ExplorerLatestInstructions`. Their rows retain the
strict Explorer DTO validation. These bounded feeds have fixed server order,
accept `Filter`, `Select` (through `.Rows`), `Limit` and `Cursor`, and reject
`Sort`, `IncludeTotal` and `Aggregate`. Torii defaults to 25 rows and caps
Explorer pages at 100. An empty page with a cursor still has more work; iterators
follow it. Detail and event stream methods remain separate.

Reads are public. Configuring credentials signs each request and can widen visibility
into restricted data spaces. Full rows always include their identity fields, such as
`AccountId`, `Asset`, `Scope` and `Quantity` for balances and `EntrypointHash`,
`BlockHeight` and `BlockIndex` for transactions.

`AccountRow` and `ToriiExplorerAccount` expose the canonical I105 address in `Id`.
Their required `Controller` reports `recorded` with the record, `absent` if no
record exists, or `too_large` when the record exceeds the route's response limit.
`AssetDefinitionRow` and `ToriiExplorerAssetDefinition` expose a direct data space
ID as `OwningDataspace` (`ulong?`). Torii encodes this ID as exact decimal text
and sends `null` for domain-owned and global definitions.

```csharp
using Hyperledger.Iroha.Query;
using Hyperledger.Iroha.Torii;

// One page, filtered and sorted. Quantities are exact decimals (never doubles).
var query = new ListQuery
{
    Filter = Filter.Field("scope").Eq("global") & Filter.Field("quantity").Gte(10.5m),
    Sort = ["-quantity", "account_id"],
    Limit = 50,
};
Page<AssetHolderRow> page = await client.Torii.AssetHolders(assetDefinitionId)
    .GetPageAsync(query, cancellationToken);

// Every item: the iterator follows next_cursor until the last page.
await foreach (var holder in client.Torii.AssetHolders(assetDefinitionId)
    .EnumerateAsync(query, cancellationToken))
{
    Console.WriteLine($"{holder.AccountId}: {holder.Quantity}");
}
```

- Filters build with `Filter.Field(...)` and combine with `&`, `|` and `!`; parse the text
  form with `Filter.Parse("owned_by = \"alice\" and quantity >= 10.5")`, or pass text
  through unchanged with `ListQuery.FilterText`. `ToString()` renders the canonical text
  and `ToJson()` the canonical JSON form.
- Decimals are exact: pass `decimal`, `NumericV1` values or decimal strings. Torii rejects
  fractional JSON numbers, including inside structured literals, and so does the SDK.
- Object and array literals (`FilterLiteral.Json(...)`, for `metadata.<key>` values) exist
  only in the JSON form. Collection reads always send JSON, so they work there;
  `ListQuery.ToQueryString()` and event streams reject them with `invalid_filter`.
- Sort keys use the text spelling (``"-metadata.`ui-order`"``) in both forms; `Select`,
  `GroupBy` and filter JSON arguments use raw dotted paths (`"metadata.ui-order"`).
- Projections (`Select`) and aggregates (`Aggregate`) return partial or computed rows;
  read them as `JsonObject` through `.Rows`, for example
  `client.Torii.AssetHolders(id).Rows.GetPageAsync(aggregateQuery)`. Torii executes
  each collection query once over the caller-visible global state. For collections
  that support totals and `POST` aggregates, visible rows contribute exactly once
  even when they span several data space routes.
- `Cursor` resumes after a page (`query with { Cursor = page.NextCursor }`);
  `IncludeTotal = true` adds `Page<T>.Total`.

`Transactions` (`POST /v1/transactions/query`) and `AccountTransactions(accountId)` are
history collections. Rows come newest first by `block_height`, then `block_index`, and the
cursor holds block coordinates, so transactions committed while paging never shift later
pages. `Sort`, `IncludeTotal` and `Aggregate` would scan the whole history and are rejected
before dispatch (`invalid_sort`, `invalid_include_total`, `invalid_aggregate`). Each page has
a bounded scan budget, so a selective filter can return a short or even empty page that
still has a `NextCursor`; the iterators keep following it until it is `null`. Bounds on
`block_height` in the filter's top-level `and` also bound the scan, and the list fields
`asset_ids` and `asset_definition_ids` match element-wise (`=` and `in` keep rows where any
element matches; `!=` and `not in` rows where none does):

```csharp
var failed = new ListQuery
{
    Filter = Filter.Field("block_height").Gte(1200)
        & Filter.Field("asset_definition_ids").Eq(assetDefinitionId)
        & Filter.Field("result_ok").Eq(false),
};
await foreach (var transaction in client.Torii.Transactions.EnumerateAsync(failed, cancellationToken))
{
    Console.WriteLine($"{transaction.BlockHeight}/{transaction.BlockIndex}: {transaction.EntrypointHash}");
}
```

Invalid controls are rejected before any request with `ListQueryException`, and Torii
rejections arrive as `ToriiApiException`; both derive from `IrohaException` and carry the
Torii error code:

```csharp
try
{
    await client.Torii.Domains.GetPageAsync(new ListQuery { FilterText = userInput }, cancellationToken);
}
catch (IrohaException error) when (error.Code == "invalid_filter")
{
    Console.WriteLine($"{error.Message} (hint: {error.Details?.Hint})");
}
```

Event streams (`GET /v1/events/sse`) take the same text grammar, restricted to what event
subscriptions match: the fields `tx_status`, `tx_hash`, `tx_block_height`, `tx_lane_id`,
`tx_dataspace_id`, `block_status`, `block_height`, `proof_backend`, `proof_call_hash` and
`proof_envelope_hash`; `=` and `in` combined with `and` and `or`; `not` only over a status
equality; and `tx_block_height is null`. Torii rejects anything else with `invalid_filter`.
`StreamEventsAsync` decodes each payload into a `ToriiEvent` record:
`ToriiTransactionEvent` (`Status` is `Queued`, `Expired`, `Approved` or `Rejected`, with
`RejectionCode` and `RejectionReason` when rejected), `ToriiBlockEvent`,
`ToriiPipelineWarningEvent`, `ToriiWitnessEvent`, `ToriiProofVerificationEvent`,
`ToriiProofPrunedEvent`, `ToriiDataEvent` and `ToriiOtherEvent`. Events the SDK does not
model arrive as `ToriiUnknownEvent` with the raw payload instead of failing the stream, and a
terminal `stream_error` frame ends it with `ToriiStreamException`.
`StreamPipelineEventsAsync` and `StreamProofEventsAsync` keep one event family, and
`StreamServerSentEventsAsync` returns the raw frames.

```csharp
var filter = Filter.Field("tx_hash").Eq(transactionHashHex)
    & Filter.Field("tx_status").In("Approved", "Rejected");
await foreach (var pipelineEvent in client.Torii.StreamPipelineEventsAsync(filter, cancellationToken))
{
    if (pipelineEvent is ToriiTransactionEvent transaction)
    {
        Console.WriteLine($"{transaction.Hash}: {transaction.Status} {transaction.RejectionCode}");
    }
}
```

## Prepared onboarding and faucet operations

Prepared operations use the closed `ToriiPreparedOperationBindingV1` contract:
`schema`, `semantic_hash_hex`, `kind`, `request_id`, and
`execution_expires_at_unix_ms`. The SDK authenticates the exact wire, signatures,
metadata and requested fee intent against the caller's network and onboarding
authority or faucet policy.

`ToriiClient.VerifyAccountOnboardingPreparedTransactionV1` and
`ToriiClient.VerifyAccountFaucetPreparedTransactionV1` verify retained envelopes
without HTTP or a current-time check. Supply the independently trusted request or
claim, binding, network, fee intent and authority/policy; onboarding also requires
the trusted receipt and its canonical body encoder. `SubmitPreparedAccountOnboardingAsync`
and `SubmitPreparedAccountFaucetAsync` repeat authentication and reject expired
operations immediately before HTTP dispatch. Signed transaction TTL must be positive
and fit within the authenticated deadline. Uncertain submissions are never replayed
automatically.

## Quote, sign, submit, and wait

For a direct quote, call `ToriiClient.QuoteFeesAsync(payload, authorityPublicKey, cancellationToken)`.
Pass the transaction signer's 32-byte Ed25519 public key. The SDK checks it against
the draft authority and sends it as `authority_witness` so the fee covers the signed
transaction's witness bytes. HTTP credentials can use a separate signing key.

The guided ledger flow freezes the transaction draft and signing key before awaiting the fee quote,
verifies that the quote preserves payer and gas invariants, signs that exact snapshot,
submits it once, and waits for authoritative global finality:

```csharp
using Hyperledger.Iroha.Transactions;

var transaction = client.Ledger
    .BuildTransaction(
        networkId,
        accountId,
        FeePaymentIntent.Authority(Array.Empty<FeeChargeLimit>()))
    .TransferAsset(assetDefinitionId, "1", destinationAccountId)
    .SetTimeToLiveMilliseconds(30_000)
    .SetNonce(1);

var submission = await client.Ledger.QuoteSignAndSubmitAsync(
    transaction,
    seed,
    new PipelineSubmitOptions
    {
        PollInterval = TimeSpan.FromMilliseconds(250),
        Timeout = TimeSpan.FromSeconds(30),
    },
    cancellationToken);

Console.WriteLine(submission.Transaction.TransactionHashHex);
```

Do not mutate and reuse a builder as shared concurrent state. The guided flow protects
an in-flight operation by taking its own snapshot, but a builder remains a simple
single-operation construction object.

The ledger checks `Timeout` and `PollInterval` before requesting a quote or
submitting a transaction. Both must fit the timer range of 1 to 4,294,967,294
whole milliseconds. The polling deadline starts when the wait begins. A response
that arrives at or after the deadline cannot establish finality.

`SubmitTransactionAsync` snapshots the signed bytes before the capabilities
check. A direct HTTP 202 must have a single `x-iroha-entrypoint-hash` and
`x-iroha-signed-transaction-hash`, both matching the submitted transaction.
For SoraFS pin registration the admission identifies the transaction in
`tx_hash_hex` and any supplied hash headers must agree. A rejection header
contradicts either admission. Reconcile an ambiguous outcome using the original
transaction hash before considering another submission.

`GetPipelineTransactionStatusAsync` returns `null` only for an HTTP 404 JSON
envelope with code `pipeline_transaction_status_not_found` and the exact
requested hash and scope in its details. Any rejection header must agree.
Other 404s surface as errors. Status JSON is limited to 64 KiB and absence
envelopes to 4096 bytes.

## Errors, cancellation, and transport ownership

- Every SDK error with a stable code derives from `IrohaException` (`Code`, `StatusCode`,
  `Details`). Non-success HTTP responses throw `ToriiApiException`, which parses the
  Torii `{code, message, details}` envelope and the `x-iroha-reject-code` header
  (`RejectCode`) and keeps the request URI and bounded response body.
- Protocol-shape failures throw `JsonException` or `InvalidDataException` before a DTO
  reaches application code.
- Caller cancellation remains `OperationCanceledException`.
- Pipeline finality expiry throws `TimeoutException`, distinct from caller cancellation.
- Buffered JSON, text, error, and SoraFS reads have explicit memory limits. Use
  `OpenSoraFsCidContentAsync` to stream content larger than the buffered limit.

The normal `IrohaClient(Uri, ToriiClientOptions?)` constructor creates and owns a
no-redirect transport suitable for signed, nonce-bearing operations. This is the
recommended constructor.

The `HttpClient` overload is for anonymous reads only. The caller retains ownership of
that client. Supplying bearer or canonical credentials with an injected transport fails
at construction because the SDK cannot prove that external handlers, redirects, or
retry policies will not replay an authenticated request. A per-request onboarding token
must never be present in that client's default headers.

## Typed protocol surface

Use the domain methods on `ToriiClient`, `LedgerClient`, and the dedicated builders.
The public SDK does not expose arbitrary path + JSON request helpers or raw SSE response
handles. Typed methods centralize canonical paths, strict JSON rules, response bounds,
authentication, and validation.

Major first-release areas include:

- accounts, aliases, assets, domains, NFTs, roles, triggers, peers, and blocks;
- signed iterable queries and canonical transaction submission;
- fee quotes and sponsor programs;
- pipeline, data, proof, and explorer event streams;
- contracts, runtime governance, verifying keys, privacy, VPN, and SoraFS routes.

For an existing public standalone ballot, use
`TransactionBuilder.UpdatePlainConviction(referendumId, newTotalBond, durationBlocks)`.
The direct V1 instruction contains only the referendum selector, owner, new total
bond and requested lock duration. The choice is immutable and read from finalized
state; a repeated cast is not an update.

`CallContractAsync` validates the canonical nine-field transaction payload against
the exact caller-trusted network, authority, invocation, metadata and fee before
returning a draft for local signing. Retired admission-intent layouts are rejected.

## Norito layouts

The Norito codec speaks both V1 payload layouts of
[`norito.md`](../norito.md#dense-layout-header-minor-1): the current layout (header
minor `0`) and the dense layout (header minor `1`, flags `0x00`). Dense writes every
sequence, map and set count and every enum discriminant as a shortest-form varint,
byte sequences and fixed byte arrays as raw bytes, instruction envelopes as the wire ID
plus the bare payload with no nested header, and frames without alignment padding.
Field order, per-value length prefixes, `Option`/`Result`/`bool` tags, fixed-width
scalars, schema hashes and CRC64 are the same in both.

The layout is always explicit. Nothing infers it from payload bytes:

- A frame declares its layout in the header. `NoritoCodec.ReadLayout(frame)` reads only
  the minor version and flag byte. `NoritoCodec.EncodeWithLayout(typeName, payload,
  layout)` writes that header, and `NoritoCodec.DecodeWithLayout(typeName, frame,
  layout)` accepts a frame only when its header declares exactly `layout`. The
  flag-typed `Encode`/`Decode` overloads stay current-layout entry points and refuse a
  dense frame. Unknown minors, any flag on a dense header, padding in a dense frame,
  truncated input and trailing bytes are rejected.
- A headerless payload has no header, so its owner names the layout as a
  `NoritoWireLayout`: `Compact` (minor `0` with `COMPACT_LEN`, the default of every
  encoder) or `Dense`. `Fixed` (minor `0`, flags `0x00`) is supported for frames only.

For transactions, `TransactionBuilder.BuildSigned(seed)` is unchanged and produces the
compact, versioned submission envelope. `TransactionBuilder.BuildSignedBare(seed,
layout)` signs the payload as encoded in `layout` and returns a `BareSignedTransaction`:
the headerless signed transaction, its payload bytes and the `SigningHash` the
signature covers. A signature verifies only against the layout it was made in.
`BareSignedTransaction.Decode(bytes, layout)` and `DecodeFrame(frame)` strictly decode a
single-signature transaction and require it to re-encode to the same bytes; bytes of the
other layout are refused, not misread. Decoding checks structure and canonical
encoding only: it does not verify the signature or admit account identities, and it
keeps instruction payloads uninterpreted. Multisig signature bundles, signed
attachments and `IvmProved` executables are refused.

```csharp
var dense = builder.BuildSignedBare(seed, NoritoWireLayout.Dense);
var decoded = BareSignedTransaction.Decode(dense.SignedTransactionBytes, NoritoWireLayout.Dense);
var fromFrame = BareSignedTransaction.DecodeFrame(dense.EncodeFrame()); // header minor 1 selects Dense
```

No ledger selects the dense layout yet and no transaction wire version names it, so a
dense transaction has no versioned submission bytes or entrypoint hash, and Torii
submission stays compact. Managed dense encoders exist for the transaction envelope and
for the transfer, mint, burn, key-value and trigger instructions. Every other instruction
type reaches the dense layout through the native bridge
(`connect_norito_transcode_instruction_v1`), which transcodes its compact frame by wire
id. Decoding a dense transaction likewise admits each instruction body only as the
canonical dense payload of the instruction the bridge registers under its wire id; an
unregistered wire id stays an opaque envelope.

The shared vectors `fixtures/norito_dense/vectors.json` and
`fixtures/norito_rpc/transaction_fixtures.dense.json` pin the bytes. The vector suite
needs no native bridge; dense transaction decoding and the typed dense builds do:

```bash
dotnet test --project tests/Hyperledger.Iroha.Sdk.Tests/Hyperledger.Iroha.Sdk.Tests.csproj -c Release --no-build -- \
  --filter-class '*NoritoDenseLayoutVectorTests' \
  --filter-class '*NoritoDenseTransactionFixtureTests' \
  --filter-class '*TransactionWireCodecTests' \
  --filter-class '*TransactionBuilderDenseLayoutTests'
```

## Run the sample

```bash
cd csharp
export IROHA_CSHARP_TORII_BASE_URL=https://taira.sora.org
export IROHA_CSHARP_NETWORK_ID='hash:...#....'
export IROHA_CSHARP_CANONICAL_ACCOUNT_ID='sora...'
export IROHA_CSHARP_PRIVATE_KEY_SEED_HEX='...'
dotnet run --project samples/Hyperledger.Iroha.Sdk.Sample
```

Treat seed environment variables as local-development inputs. In production,
use an application secret provider; that software-backed custody path is valid.
A hardware-backed signing boundary is an optional integration.

## Build and test

Run commands from `csharp/`:

```bash
dotnet restore Hyperledger.Iroha.Sdk.sln
dotnet build Hyperledger.Iroha.Sdk.sln -c Release --no-restore -warnaserror
dotnet run --file tests/ReleaseReproducibility.cs --disable-build-servers
dotnet test --project tests/Hyperledger.Iroha.Sdk.Tests/Hyperledger.Iroha.Sdk.Tests.csproj -c Release --no-build
dotnet test --project tests/Hyperledger.Iroha.Sdk.IntegrationTests/Hyperledger.Iroha.Sdk.IntegrationTests.csproj -c Release --no-build
```

The reproducibility check builds only the managed SDK in two isolated roots
using the restored dependencies. It compares the DLL, portable PDB, XML and
dependency file byte for byte. Release builds map SDK paths to
`/_/csharp/src/Hyperledger.Iroha.Sdk/` unless a caller supplies `PathMap`.

The integration suite is environment-gated; its test project documents the required
variables. The executable sample lives in `samples/Hyperledger.Iroha.Sdk.Sample`.

`global.json` selects Microsoft.Testing.Platform for the .NET 10 test runner.
Run from `csharp/` so both the SDK pin and runner selection apply. Native-dependent
tests require the matching ABI-34 bridge; missing native artifacts fail the suite.
For focused validation, use the platform's method selector from that directory:

```bash
dotnet test --project tests/Hyperledger.Iroha.Sdk.Tests/Hyperledger.Iroha.Sdk.Tests.csproj -c Release --no-build -- --filter-method '*Explorer*'
```

The selector matches the fully qualified method name. Use `-c Debug` when
validating a Debug build. VSTest options such as `--filter` and `--logger` do not
apply to this runner.

Public model and allocation-admission regressions cover immutable contract bytes
and RAM-FHE profiles, hostile codec lengths, and caller collections whose counts
change after admission. Run these focused checks with:

```bash
dotnet test --project tests/Hyperledger.Iroha.Sdk.Tests/Hyperledger.Iroha.Sdk.Tests.csproj -c Release --no-build -- \
  --filter-method '*CompiledInterfacesUseRequiredNumericBytesAndImmutableSnapshots' \
  --filter-method '*TypedProfileIsImmutableAcrossPolicyRecordCopies' \
  --filter-method '*HostileCompactLengthsCountsAndNestedLengthsAreRejectedBeforeAllocation' \
  --filter-method '*MutableCollectionCountsCannotExpandAdmittedAllocationBounds'
```

These controls check the API's ownership and input bounds. Whole-process peak
allocation and native proving performance require separate measurements.

## Pack

Package validation expects the native bridge stage to contain the supported runtime
artifacts. Build or obtain those artifacts and stage them with
`scripts/package_csharp_native_artifacts.py`. On Windows, staging preserves
the exact binary bytes and rejects junctions and other reparse points in
the input and output paths. Run the package checks from this directory.

```bash
dotnet pack src/Hyperledger.Iroha.Sdk/Hyperledger.Iroha.Sdk.csproj -c Release --no-build --output artifacts/packages
CSHARP_SDK_PACKAGE_CONSUMER_RUNTIME_IDENTIFIER=osx-arm64 ../ci/check_csharp_sdk_package_consumer.sh
```

Pack the Release build validated above, then run the package-consumer gate with
the host's supported runtime identifier (`linux-x64`, `linux-arm64`, `osx-x64`,
`osx-arm64`, or `win-x64`). The gate installs the local NuGet package into a fresh
consumer through `PackageReference`, verifies its staged native artifact, and
runs the managed and native smoke checks. It rejects `ProjectReference` so a
source build cannot substitute for the package being released.
Run the Windows gate in Git Bash. It writes the native Windows path of the
verified local package directory into the NuGet configuration. After that
consumer passes, the Windows CI job builds the solution, rechecks the
five-platform stage, and runs the complete test solution with the verified
`runtimes/win-x64/native` directory first on the process search path.

Repository layout:

- `src/Hyperledger.Iroha.Sdk` — package source
- `tests/Hyperledger.Iroha.Sdk.Tests` — unit and protocol-contract tests
- `tests/Hyperledger.Iroha.Sdk.IntegrationTests` — live Torii smoke tests
- `samples/Hyperledger.Iroha.Sdk.Sample` — minimal executable example

## Kaigi V1

`Hyperledger.Iroha.Kaigi` owns the final managed Kaigi call configuration,
relay manifest, authorization/usage artifact bundles, and retained record JSON
projection. Use `TransactionInstruction.CreateKaigi`, `JoinKaigi`, `LeaveKaigi`,
`EndKaigi`, and `RecordKaigiUsage` to encode canonical Norito InstructionBoxes.
Private create requires a complete `KaigiAuthorizationArtifactsV1`; private
join, leave and end pass the same complete bundle type. Usage accepts a
`KaigiUsageArtifactsV1`. The node determines the call's privacy mode and verifies
the supplied proof against trusted state.

`KaigiPrivateCallsV1` builds each private action from certified call state. The
native bridge derives the public outputs, proves the action and verifies the proof
before the builder returns. Proving blocks, so run it on a worker thread.

```csharp
using var blinding = KaigiBlindingV1.Generate();
SavePrivately(blinding.ExportCopy()); // leaving needs the same opening
var participation = await torii.GetKaigiCallParticipationAsync(callId);
var join = KaigiPrivateCallsV1.Join(participation.CallState(hostId), blinding);
```

`torii` is a `ToriiClient` with canonical request credentials. Its read is signed by the
account and returns only that account's standing. A missing call fails with
`ToriiApiException` status 404 and a refused signature with 401 or 403. An account that
was rekeyed also passes the identity it was created with. Without it the read is refused,
and the exception carries the account that the answer named as `NamedAccountId`: the call
knows this member as that account; pass it as the original account if it is a former ID of
yours.

`Create`, `Leave`, `End` and `RecordUsage` work the same way; only a first join needs the
host from the invitation. When `KaigiStaleStateV1.FromRejection` recognizes
a rejection, the call changed after the proof was made: read the participation
again and build a new instruction. Every refusal of the native bridge is a
`KaigiProofExceptionV1` with a stable `KaigiProofErrorCodeV1`.

`KaigiSessionCallsV1` builds the instructions that typed calls add: `SetMediaKey`,
`WithdrawMediaKey`, `SetTariff`, `FundUsage`, `TopUpUsage`, `ClaimUsage`,
`RefundUsage` and `Prune`. A member pays by opening a deposit and signing vouchers
for the service it received; the host claims with the newest voucher. A closed call
stays readable for its members for seven days; the ledger refuses `Prune` until then.

A member pays from what Torii answers: read the call, show its tariff to the person, open
a deposit with exactly that tariff and instance, then read the serial number that the
vouchers name.

```csharp
var view = await torii.GetKaigiCallAsync(callId);
var tariff = view.Tariff ?? throw new InvalidOperationException("the host has not set a tariff");
await ConfirmPriceAsync(tariff); // the person agrees to exactly this tariff
var call = view.CallInstance();
using var key = KaigiVoucherKeyV1.Generate();
SavePrivately(key.ExportCopy()); // every voucher of this deposit needs the same key
await SubmitAsync(KaigiSessionCallsV1.FundUsage(call, tariff, key, "12.5"));

var paying = await torii.GetKaigiCallParticipationAsync(callId);
var serial = paying.Deposit!.Serial;
var voucher = key.Sign(new KaigiUsageVoucherBodyV1(call, paying.OriginalAccountId, serial, servedMs));
SendToHost(voucher.Frame);
```

A lying node gains nothing, because the ledger refuses a deposit whose tariff or instance
differs from the stored one. A voucher with a wrong serial or instance pays nothing.
`CallInstance()` refuses a call that is not typed. `KaigiMediaKeyIdV1.Of(publicKey)`
identifies the media key that `SetMediaKey` names. This SDK does not carry encrypted
media: it has no handshakes, rooms or certified roster reads.

`KaigiAuthorizationScalarV1` retains exactly 32 little-endian bytes below the
Pasta Fp modulus, including zero. Commitment and nullifier wrappers each have
one field. Scalar JSON is an exact 32-element byte array. No hash marker,
reduction, alias tag, or issued-at timestamp is part of these values. Roster
roots retain their separate canonical Iroha Hash encoding.

`KaigiRecordV1.FromJson` reads the full retained model, including the original
`host`, private ownership sequences, current roster, nullifier history and usage
commitments. It rejects missing/unknown/duplicate fields, noncanonical scalars,
invalid sequence bounds, effective participant limits, lifecycle mismatches and
inconsistent roster ownership. Active private records reserve nullifier capacity
for every live leave and host end. Identity comparisons use the 50 account ID bytes,
which commit to the complete controller, while ignoring network display prefixes. The redacted Torii
application call view does not provide this retained model. Decoding does not
verify the response's authenticity, roster root, proof, canonical account order,
or account-rekey authority; those remain with the trusted ledger and verifier.

Call names and metadata keys use the same ABI-34 Rust NFC validator as general
transaction Name encoding. Canonical Unicode is retained exactly; there is no
managed normalization or fallback. Kaigi domains use the same ABI-34 Rust
UTS-46 validator as other domain instructions, accepting canonical ASCII labels
including admitted IDNA A-labels and rejecting alternate spellings without
normalization. Display text supports UTF-8. Account instructions carry the 50
account ID bytes. `AccountAddress.FromPublicKey` checks the key envelope and then
requires the ABI-34 Rust key admission export; missing native validation raises
`NativeBridgeUnavailable`. `AccountAddress.FromMultisigPolicy` hashes a policy whose
members are in canonical order (`CanonicalMultisigMembers`); the node admits its keys at
registration. Canonical I105 parsing rejects surrounding Unicode whitespace.
Signature verification remains a separate operation.

The nine transparent instructions and complex private-create bytes are pinned
against the shared Rust-decoded and re-encoded fixture at
`python/iroha_python/tests/fixtures/kaigi_instruction_wire_v1.json`. All five
private actions also match the exact scalar fixture at
`tests/Hyperledger.Iroha.Sdk.Tests/Fixtures/kaigi_private_instruction_wire_v1.json`.
Private proofs and typed-call instructions and vouchers are tested over the fixtures
that every SDK shares, `fixtures/kaigi/private_proofs_v1.json` and
`fixtures/kaigi/session_instructions_v1.json`.
The retained
record fixture at `tests/Hyperledger.Iroha.Sdk.Tests/Fixtures/kaigi_record_v1.json`
was emitted and round-tripped by the final Rust data-model owner, with its
participation ledger checked against its roster; SHA-256 is
`26000deff01249996443c069d2e3b0d7f5e9933583679cbd23830f5a55f1f84b`.
These are model fixtures with synthetic artifacts, not proof-generation,
four-validator, hardware or release-qualification evidence.

## Petal Stream optical transport

`Hyperledger.Iroha.Petal` is the managed port of the Rust reference
`crates/iroha_petal`: an animated, camera-readable frame sequence ("streaming QR"
in the Sakura-storm look) that moves an opaque byte payload from a screen to a phone.
The stream carries bytes only; this SDK has no peer-message codec. A KAGEMUSHA
wallet V1 sender plays one `IPM1` message with its IPM1 kind as the stream `kind`
([wallet wire §6](../specs/kagemusha_wallet_wire_v1.md)). Frames use format 6
([Petal Stream spec](../specs/petal_stream.md)): each is a portrait card of
1024 × 1668 units, a square code with a band of katakana tiles above and below it
(`PetalLayout.CardHeight`, `SquareTop`). The square carries five independent
Reed–Solomon lanes of fountain-coded atoms — the 3,376 petals of the field, cut
into four sectors (`F0`–`F3`, `PetalLanes.Field(sector)`), and the ring dots (`D`,
which carries the stream beacon every fourth frame) — and on top of every field lane
a turn lane (`T0`–`T3`, `PetalTurns`): the first 360 lit petals of a sector are
turned by 0°, 45°, 90° or 135° about their centres, two more bits each, carrying
four more atoms from the repair range. Each following group of four lit petals
carries one extra Reed–Solomon parity byte, up to 16 per sector. The 90-byte
core stays intact. Each band holds 306 tiles (`PetalLayout.KanaTiles`),
eight of them pilots with fixed symbols; the other 298 show one of sixteen katakana
(`PetalGlyphs`) and are light or dark, which carries a polarity lane (`P0`, `P1`) and a
glyph lane (`K0`, `K1`) per band (`PetalKana`): eight more atoms per band, bound to the
stream tag, the frame and the lane by a CRC-32C check. A card carries up to 52 atoms (832 bytes). Reports name the lanes `D` and `0`–`3` (a turn lane by the digit of its
field lane) and `P0`, `K0`, `P1`, `K1`. Petals inside the `天` are drawn light and the
others pink, over a faint `天`. Each blossom has a pink core and five pink stamens.
Light tiles have ink glyphs. Ring dots and dark-tile glyphs shift from pink to ice
as the rings and rows move outwards (`PetalDrawList.DotColor` and `GlyphColor`).

Every frame carries a beacon in the fifth slot of the field selected by
`PetalStream.FieldBeaconSector(frame)`. The other three sectors carry five
atoms each. The ring repeats the beacon every fourth frame. Each beacon carries
version `0x60`, kind, length and payload CRC-32C, followed by a CRC-32C over the
lane header, lane number (0–3 for fields, 4 for the ring) and those nine bytes,
then three zero bytes. The length must be nonzero and the tag must match the
low byte of the payload CRC. A failed check discards the lane.

`PetalDecodedFrame.Beacon()` prefers the ring and otherwise returns the first
checked field beacon. `PetalStreamAssembler.PushAtoms` reads a packet's beacon
before its atoms. The receiver switches streams only after two consecutive
beacons for a different identity on distinct frame counters. A rejected
beacon blocks further repairs from the capture, even when short stream tags
match. A completed payload must pass its own CRC-32C check.

```csharp
// Draw frames at the automatic rate through an IPetalCanvas adapter over the
// platform canvas (SkiaSharp, MAUI ICanvas, WPF DrawingContext, ...). The whole card is
// drawn, `width` wide and width · 1668 / 1024 tall, from its top-left corner.
var player = new PetalFramePlayer(new PetalStreamEncoder(payload, kind: 2));
player.Draw(canvasAdapter, clock.Elapsed, width: viewWidthInPixels);

// Receiver: feed each camera Y plane (CameraX plane 0, CVPixelBuffer luma).
var analyzer = new PetalCameraAnalyzer();
analyzer.PayloadCompleted += (_, done) => Handle(done.Meta.Kind, done.ToArray());
var outcome = analyzer.AnalyzeYPlane(yPlane, width, height, rowStride, pixelStride, timestampMs);
```

`PetalFramePlayer` opens at up to 12 fps and sends recovery cards at up to
10 fps. Every fourth card across both passes gets one extra 60 Hz refresh
so a slow camera can avoid repeated transitions. For 12,182 bytes the first
39 cards take 204 refreshes (3.4 seconds). `FrameAt(elapsed)` follows this
schedule from playback start. `FramesPerSecondAt(elapsed)` reports the
current card's effective rate. An explicit `framesPerSecond` keeps the
rate fixed. The counter wraps at 65,536 without restarting the opening pass.

For bitmap-only surfaces, call `RenderAt(TimeSpan.Zero, options)` before
starting the clock. At widths divisible by 64 up to 1024 pixels the first
call prepares the fixed artwork and coverage for all turns and glyphs.
The player retains one grid and returns an independent RGB buffer for each
frame. Other widths use the direct software renderer.

For a finite animation, reserve `PetalStreamEncoder.RecommendedLoopFrames`
recovery cards after the opening pass. This budgets four atoms per frame
from one sector plus 16 extra equations, rounded up to a 16-frame cycle.
A 12,182-byte payload gets 208 recovery frames after its 39 opening cards.
A fixed-rate export needs only the recovery budget.

When the analyzer returns an outcome, show `outcome.Progress.Rank` out of
`outcome.Progress.SourceAtoms` with `outcome.Guidance`. The `Phase` property
distinguishes searching, synchronizing, receiving, stalled and complete.
A locked session stalls after 1,500 ms without a rank increase. A stream
change restarts the timers and clears old merge evidence.

`PetalDecoder.Decode` reports `UnsupportedImage`, `NoFinders` or
`NoOrientation` through `PetalDecodeResult` and never throws on image content.
When the ring is unreadable the field reader tries all allowed rotations and
reflections in gate-score order. Every petal is one bit: its level, normalised by the light and dark levels measured
at the finders, is compared with a two-means threshold of its sector and colour
class. When a plain pose leaves a field lane unread, the decoder searches the pose
for radial lens distortion (`PetalPose.Distortion`). For each sector still unread,
the decoder compares local contrast in 32-unit neighbourhoods with levels
sharpened by subtracting light spill from nearby petals. It retries once with
the estimate that best separates light and dark cells. `PetalScanSession` follows
the code from frame to frame and also averages the field evidence of up to four
captures of each of six shown frames to recover missing field lanes. Independently
decoded headers must agree, and recovered lane headers must name that frame.
`PetalScanOutcome.Merged` and `PetalScanStats.Merges` and `MergedLanes` report this
recovery separately from individual captures (`LaneD`, `FieldLanes`); reset and
stream timeouts discard held evidence. `PetalDecoder.FieldEvidence` and
`MergeFields` expose the same low-level read.

`PetalTurns.ReadTurns` reads turns from the sectors whose field lanes decoded.
It samples every carrier petal in its own outward frame under a smooth correction
of the pose, fits the blur under which the petals and their lit neighbours explain
the image, and gives each carrier the turn whose template matches best once its
neighbours are subtracted. The reader tries the core first. A failed read can use
the extra parity, correcting up to 19 unknown byte errors when all 16 extra
bytes are present. If the lane is still unreadable, the reader divides the
sector into four arcs and subtracts the mean score for each orientation in
each arc before retrying with the same samples. If that fails, the reader
uses the scores from before and after neighbour subtraction to increase
the correction for light spill. It makes one final attempt only when the
new winning margins are consistent across carriers. Every attempt requires the
turn lane's CRC-32C to match its sector and field header. A camera too soft
to resolve petal shapes can still read the other lanes.
The session tries each turn lane once per shown frame (`PetalScanOutcome.Turned`,
`PetalScanStats.TurnTries` and `TurnLanes`) and, after tries that read nothing,
passes over the next captures that would try one, at most `TurnBackoff` of them.
`PetalTurns.ObservedTurns` reports every carrier's decided turn, including
extra parity. `PetalTurns.Carriers` and `PetalFrameCells.TurnWord` expose the core.
`PetalFrameCells.SetTurns` computes the additional parity during placement.
`PetalFrameCells.Turns` and the draw list's turned, notched petals
(`IPetalCanvas.FillPetal`) include it.

`PetalKana.ReadKana` reads the kana lanes of a capture whose square decoded, under the
`(tag, frame)` header its lanes name: the square's pose, extended beyond the square,
places every tile. For glyphs projected at 5–7.5 px the reader tries a 6 × 6
grid with integer weights. The reader can reuse these samples to estimate
local brightness, spill from nearby strokes and varying blur. The reader
uses Reed–Solomon parity to search for likely glyph changes. When optical
scores are close, the reader uses the tile's verified colour to order
alternatives. If no match fits the image, the reader can recalibrate the
scores and correct for contrast across the band. It then ranks changes using
pairs of plausible glyphs that differ by the same bits. The last ranking
estimates light spread from nearby tiles. It tries alternatives earlier on
weak tiles surrounded by the same colour. It also checks for two nearly tied
alternatives when the tiles on both sides are light. For combinations of
four changes, the ranking determines which pairs the reader tries together.
When three or four changes fit the remaining parity bits, the reader uses
image scores to choose among up to 32 matches per ranking. It checks all
33 parity bytes and the frame-bound CRC on one selected word. Only a
complete, frame-matched pair skips the pilot search. The full read searches
for pilots farther afield as distance from
the square increases. The pilots set the blur of the glyph templates,
correct every tile by an affine shift fitted to their offsets, and calibrate
the levels that tell light tiles from dark ones. Each data tile then takes
the polarity its level shows and the glyph whose template correlates best.
A lane passes when its Reed–Solomon codeword
decodes (with an erasure schedule) into data whose check matches the square's frame,
the frame after it or the frame before it (a rolling shutter or a stale display can
show a band from a neighbouring frame). If a polarity lane fails even with
13 erasures, the reader fits light and dark levels to the visible polarity
tiles and retries with 0, 7 or 13 erasures. If the glyph lane fails and
polarity passes, the reader uses the verified tile colours and all 16 glyph
scores to rank uncertain bytes. If the four erasure trials fail, the reader
can retry on the central 8 × 8 samples. At the strongest fitted blur it
uses a 6 × 6 grid across the tile and templates that downweight light from
neighbouring tiles. For weak bands it can reuse those samples to subtract
the light predicted by the four neighbours' verified polarities.
Each retry requires a valid codeword and the exact frame identified by polarity.
A phone held upright sees both bands. A camera framing only the square
can still recover the payload. The session reads each band
once per shown frame (`PetalScanOutcome.Kana`, `PetalScanStats.KanaTries` and
`KanaLanes`) with its own back-off (`KanaBackoff`). Bands go first. With no readable band the
scanner can try turns immediately. Otherwise it starts with the baseline
`CaptureBudgetMilliseconds`. During tracking the scanner can use 90% of
the shorter of the last two capture intervals. Three steady intervals allow
95% of the shortest minus their spread, up to 180 ms. The larger allowance
applies. An occasional turn read can span two
intervals if the next capture's base work still fits. Pass monotonic capture
timestamps and keep only the latest capture while busy. The session skips
remaining repair reads after verification. It measures work with `Stopwatch`.
The constructor's `workCost` can supply simulated costs. `PetalScanStats.SpareTurns`
counts captures that tried turns after a successful band read.
`PetalKana.ObserveBand` reports every tile's decided polarity and
glyph for diagnostics. `PetalFrameCells.Kana`, `SetKana`, `KanaPolarityWord` and
`KanaGlyphWord`, `PetalLaneData.Kana`, `PetalRenderer.Render` (the whole card,
`PetalRenderer.CardHeightPx(size)` pixels tall) and the draw list's tiles
(`PetalDrawList.Tiles`; `IPetalCanvas.FillRoundedRectangle` for a light tile's fill and
`IPetalCanvas.StrokePolyline` for the glyph strokes of `PetalDrawList.KanaGlyphStrokes`,
round caps and joins, `KanaStrokeWidth` wide) expose the bands to senders.
The direct renderer and bitmap preparation process independent rows on
available cores. At widths of 256–438 px both use 8 × 8 subpixel coverage
for the katakana bands while keeping the requested supersampling for the square.
The kana reader builds blur tables only for the raster
coordinates needed by its fine and coarse sampling grids, preserving tap
order. The fountain encoder and decoder XOR whole 16-byte atoms. Elimination
uses vector operations on mask words when available and a scalar loop for
the remaining words.

`PetalScanSession`, `PetalStreamAssembler` and `PetalRenderer`/`PetalDrawList`
expose the lower layers, and `PetalPng` writes inspection images. Memory and
work are bounded by `PetalDecodeOptions.MaxPixels` (12 MP) and
`PetalAssemblerLimits` (64 KiB payloads, 512 distinct pending atoms). Before the
first beacon, a repeat of the same tag, atom ID and 16 bytes leaves the queue
and its eviction order unchanged. Encoder output and the
software renderer are bit-identical to Rust, turn and kana lanes included, and the
decoder, the turn reader and the band reader repeat the reference's IEEE double
operations in the same order. The shared fixtures `fixtures/petal/petal_stream_v6.json`
and `petal_captures_v6.json` pin both. Run the Petal tests through the same built
xUnit v3 runner:

```bash
dotnet tests/Hyperledger.Iroha.Sdk.Tests/bin/Release/net10.0/Hyperledger.Iroha.Sdk.Tests.dll -method '*Petal*' -noLogo -noColor
```

## Local confidential wallet proofs

`Hyperledger.Iroha.Privacy.ConfidentialProver` owns a clearing native spend key,
accepts an exact `NetworkId` and `ConfidentialAssetId`, and selects the canonical
relation and proving key. Use `using` or `Dispose()`. `ProveTransferAsync` and
`ProveRedemptionAsync` prepare a bounded native job synchronously, consume and clear
the supplied note/tree owners, and run proving on the ordinary thread pool.
Disposing the prover rejects future jobs while an accepted job can finish.
Validation failures before accepting bounded inputs leave those caller owners
available for explicit disposal. Original caller arrays remain caller-owned.

Supply one or two actual `ConfidentialInputNote` values. Choose
`ConfidentialTreeEvidence.Commitments(root, leaves)` or
`ConfidentialTreeEvidence.Paths(root, paths)`; the latter needs exactly one
16-level path per real input, with no dummy path. The native result is
self-verified and checked against the requested root, relation and cardinalities.

Persist the private change amount and rho securely **before** proving consumes a
`ConfidentialChangeNote`. After its leaf index and root are independently
authenticated, reconstruct the change owner and call `ToInput(leafIndex)`.
This uses Core's default change diversifier; reusing a nondefault input diversifier
would produce another owner. `ConfidentialNotes` supplies native-backed default
diversifier, owner, commitment, root and path helpers without managed cryptography.

Run the two-proof disposable example with the current ABI-34 runtime library
available to the .NET loader. `ConfidentialProverException.Code == -101` means
the bridge is missing or lacks the required wallet contract; install the matching
current native artifact for your runtime identifier before retrying:

```sh
dotnet run --project samples/ConfidentialRedemption
```

It uses OS randomness, proves a partial redemption, restores its change opening,
then proves full redemption after disposing the parent prover. These are local
proof artifacts. Roots must come from authenticated protocol state, and a proof
does not submit a transaction or establish ledger authorization. Host execution
does not qualify all five NuGet runtime assets.

`ResolveIdentifierAsync` requires an encrypted input envelope and a typed
`ToriiRamLfeOutputOpening` supplied by the policy's independent opening authority.
The request model has no plaintext input or local encryption fallback. DTO
validation does not authenticate an opening or make a backend available; Torii
enforces signatures, context and its current encryption availability boundary.

The Exact12 fixture codec validates the dedicated proof-free X509 request, original
signed occurrence, ActionStatement projection and materialized statement. Other
protocols retain their own existing route. The retired inline X509 submission is
rejected. `TransactionBuilder.PrepareX509Transaction(admission, requestNorito)` freezes an
otherwise empty builder and the current canonical request in a native opaque owner.
The returned `PrivacyX509PreparedTransactionV1` exposes copied ordered-intent/action
digests, ActionStatement and tagged materialized PrivacyStatement. Its `Sign(seed,
credentialProof)` completes exactly the retained Proof/ActionProof occurrence;
there is no alternative payload parameter. Use `using`/`Dispose` to release custody.

Capability readiness comes only from the actual compiled implementation. Protocol
policy is optional: `PolicyCanonicalBytes` retains bounded current limits and any
scheduled ordinary update. No activation, lifecycle or registration enables use;
retired activation layouts are rejected. Protocol and consensus policy updates may
increase or decrease limits within hard bounds; no-op or stale schedules are invalid.

The sealed SDK admission retains authenticated HTTPS origin and exact network.
The C ABI validates canonical manifests and repeats selected native profile,
governed context, authority, occurrence and proof-container checks; a raw C archive
does not authenticate a Torii service. Native buffers use `iroha_privacy_free_buffer`.
`PrivacyCapabilityUnavailableException` retains the exact selected refusal, including
`JointSecurityReductionIncomplete`; direct native calls retain the same refusal
(status -24). No local fixture, mock driver, or wire codec grants availability or
State authority. TODO: validate this producer with the rebuilt native bridge and
complete holder-prover, authenticated transport, and full-operation integration
once the joint security construction is complete.
