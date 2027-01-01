# IrohaSwift

Swift SDK for the first Hyperledger Iroha 3 release on Apple platforms.

Keep `IrohaSwift` in the repository layout with `vendor/nearby` and
`vendor/boringssl-swiftpm` as sibling source packages. Nearby's reviewed manifest
binds the current BoringSSL provider directly, including when an application
consumes `IrohaSwiftMobileTransports` through the SDK. The vendored packages retain
their exact upstream source inventories and verification scripts.

`TairaTestnetProfile` exposes the public Torii origin, address discriminant,
Digital Shekel, and XOR metadata. Its client factory still requires the current
deployment's genesis-derived `NetworkId`; the stable chain UUID is not used for
signing:

```swift
let networkId = try NetworkId(literal: configuredNetworkIdLiteral)
let torii = TairaTestnetProfile.makeClient(deployedNetworkId: networkId)
```

Features:
- Collection queries for every Torii collection: typed filter builder with canonical text and JSON forms, cursor pages and on-demand iteration, typed `{code, message, details}` errors
- Torii HTTP client (balances, transactions, explorer instructions/transactions/RWAs, subscriptions, VPN quote/session/receipt flows, pipeline recovery, time service, ZK attachments, contracts)
- KAGEMUSHA wallet V1 wire helpers (`KagemushaWalletWireV1`) and the iPhone platform adapter of the Rust wallet Advance provider (`KagemushaWalletApplePlatformV1`)
- Petal Stream format 6 with a stream encoder/assembler, camera-frame decoder, turn and katakana band readers, software and vector renderers, SwiftUI player and AVFoundation camera analyzer
- Health & metrics helpers (fetch `/v1/health` text probe and `/v1/metrics` Prometheus/JSON payloads)
- Norito envelope encoder (header + CRC64-XZ) for the current layouts and the dense layout (`NoritoWireLayout`)
- Required Native NoritoBridge integration (`dist/NoritoBridge.xcframework`) powering transfer/mint/burn builders and JSON inspection helpers
- Norito RPC HTTP helper (`NoritoRpcClient`) with binary header/query/timeout handling
- One-shot pipeline submission helpers (POST `/v1/pipeline/transactions` plus hash-bound status polling)
- Ed25519 signing with CryptoKit plus native-bridge secp256k1, ML-DSA-65, GOST R 34.10-2012, BLS normal/small, and SM2 support
- Confidential key derivation (`ConfidentialKeyset.derive`) mirroring the Rust HKDF so wallets can obtain `sk_spend`, `nk`, `ivk`, `ovk`, and `fvk` locally
- Runtime capability helpers (`ToriiClient.getNodeCapabilities`, `getRuntimeMetrics`, `getRuntimeAbiActive`) mirroring the Torii `/v1/node/capabilities` and `/v1/runtime/*` surfaces
- Verifying key registry read/mutation/event helpers (`ToriiClient.getVerifyingKey`, `listVerifyingKeys`, `registerVerifyingKey`, `updateVerifyingKey`, `streamVerifyingKeyEvents`) covering `/v1/zk/vk` operations

### Collection queries

Every Torii collection (domains, accounts, asset definitions, NFTs, RWA lots,
permissions, subscription plans, subscriptions, UAID manifests, account history, contract activity/events,
account assets, asset holders, account transactions, repo agreements) is read
with one query language and returns one page envelope; see
[`specs/torii/collection_queries.md`](../specs/torii/collection_queries.md).

```swift
import IrohaSwift

let torii = ToriiClient(
    baseURL: URL(string: "https://taira.sora.org")!,
    localSigningContext: ToriiLocalSigningContext(networkId: networkId),
    canonicalRequestAuth: canonicalAuth // optional; a signature only widens visibility
)

// One page, filtered and sorted. The filter renders to the canonical text
// `owned_by = "<account>" and quantity >= "10.5"`.
let minimum = try KotodamaQuantity("10.5")
let query = ToriiListQuery(
    filter: ToriiRwa.Fields.ownedBy == accountId && ToriiRwa.Fields.quantity >= minimum,
    sort: [ToriiRwa.Fields.quantity.descending, ToriiRwa.Fields.id.ascending],
    limit: 50,
    includeTotal: true
)
let page = try await torii.rwas.page(query)
print(page.items.map(\.id), page.total ?? 0, page.hasMore)

// Every row: each page is requested only when iteration reaches it, by
// following `nextCursor`. Breaking out or cancelling the task stops paging.
for try await balance in torii.accountAssets(of: accountId).items(ToriiListQuery(limit: 100)) {
    print(balance.asset, balance.quantity)
}

// Torii rejections carry the standard error envelope; invalid controls are
// rejected locally with the same codes before anything is sent.
do {
    _ = try await torii.assetDefinitions.page(ToriiListQuery(filterText: #"colour = "red""#))
} catch let ToriiClientError.api(error) where error.code == "invalid_filter" {
    print(error.message, error.details?.field ?? "", error.details?.hint ?? "")
} catch let ToriiClientError.invalidQuery(error) {
    print(error.code, error.message)
}

// Transaction history, newest first. History pages may hold fewer rows than
// `limit` (even none) while `nextCursor` is set; `items` keeps following it.
let recent = ToriiListQuery(
    filter: ToriiTransaction.Fields.blockHeight >= 1_200 && ToriiTransaction.Fields.resultOk == false,
    limit: 50
)
for try await transaction in torii.accountTransactions(of: accountId).items(recent) {
    print(transaction.blockHeight, transaction.blockIndex, transaction.entrypointHash)
}

// Event streams take the same text grammar; this one is filtered on Torii
// with `tx_hash = "<hash>"`.
for try await message in torii.streamTransactionStatusEvents(hashHex: envelope.hashHex) {
    print(message.event.status, message.event.rejectionCode?.rawValue ?? "")
}
```

- Collections: `domains`, `accounts` (with `get(_:)`), `assetDefinitions`, `nfts`,
  `rwas`, `repoAgreements`, `accountAssets(of:)`, `assetHolders(of:)`,
  `transactions` and `accountTransactions(of:)`. Each has `page(_:)`, `pages(_:)`
  and `items(_:)`. Rows are typed (`ToriiDomain`, `ToriiAccount`,
  `ToriiAssetDefinition`, `ToriiTransaction`, …) with quantities as exact
  `KotodamaQuantity` values. Only the fields that identify a row (`id`; account,
  asset, scope and quantity for balances; entrypoint hash and block coordinates
  for transactions) are guaranteed; every other field is optional, and unknown
  fields are ignored. Read `select` projections and aggregates with
  `page(_:as: ToriiJSONObject.self)`.
- Transaction history (`transactions`, `accountTransactions(of:)`) is read newest
  first by block height and index. `sort`, `includeTotal` and `aggregate` are
  rejected locally with Torii's codes. Bounds on `blockHeight` in the filter's
  top-level `&&` also bound Torii's history scan. `assetIds` and
  `assetDefinitionIds` are lists that match element-wise: `==`/`in` keep rows
  where any element matches, `!=`/`notIn` rows where none does.
- Torii executes each collection query once over caller-visible global state.
  For collections supporting totals and `POST` aggregates, visible rows contribute
  exactly once even when they span several dataspace routes.
- Filters: `ToriiField` operators (`==`, `!=`, `<`, `<=`, `>`, `>=`), `in`, `notIn`,
  `exists`, `isNull`, `isNotNull`, combined with `&&`, `||`, `!` or
  `ToriiFilter.all { ... }`; or pass text verbatim with `ToriiListQuery(filterText:)`.
  `description` is the canonical text form and `jsonData()` the canonical JSON form.
  Integers that fit `u64`/`i64` are numbers; decimals and wider integers are exact
  decimal strings (`KotodamaDecimal`, `KotodamaQuantity`, `ToriiFilterValue.decimal`).
  `Double` is deliberately not a filter literal. Object and array literals (only
  against `metadata.<key>`) exist only in the JSON form: they are sent with
  `POST /query`, and `queryItems()` and event streams reject them.
  `ToriiEventFields` lists the event-stream fields.
- Every read is `POST <collection>/query` with the canonical body
  (`ToriiListQuery.requestBody()`); `queryItems()` gives the equivalent `GET`
  parameters. Only the first page of an iteration asks for `include_total`.

### KAGEMUSHA wallet V1

The Swift SDK carries the client side of the KAGEMUSHA wallet V1 design
([proposal](../specs/kagemusha_single_design_proposal.md) §8, wire record
[kagemusha_wallet_wire_v1.md](../specs/kagemusha_wallet_wire_v1.md)). The Rust
module `iroha_data_model::kagemusha::kagemusha_wallet_v1` owns the canonical
objects, and the Rust wallet Advance provider
(`crates/iroha_core_zk/src/kagemusha_wallet_advance_v1`) owns custody, signing
and the monotonic clock.

`KagemushaWalletWireV1` consumes `fixtures/kagemusha/wallet_v1_vectors.json` and
mirrors only what an SDK needs before it hands bytes to the typed decoder: the SHA-256
18 domain-separated digests (`digest(role:body:)`, `artifactManifestDigest`), the signing
domains (`KagemushaWalletSigningDomainV1`), the raw low-S ECDSA-P256-SHA256 rule over
32-byte signing messages (`verifySignature(publicKey:message:signature:)`), the
canonical σ-field encoding check (`isCanonicalFieldValue`), the envelope frame header
with its per-kind bounds (`inspectEnvelope`, `validateEnvelope`) and the strict
`kgm1:` text form (`encodeText`, `decodeText`). Every signature signs the 32-byte
Poseidon message `P_bytes(domain, transcript)` of its body. Poseidon values (signing
messages, signed-object digests except the artifact manifest, certificate-set, package,
statement, operation and nullifier digests, `credit_id`, `proof_digest`, the Payment, lineage, credit-opening,
credit-status and Credited digests, commitments, chains, indexed-tree and quota-array roots and
openings) are computed only by the native Rust core; Swift carries them as opaque
canonical σ-field values and never recomputes them. Structural envelope checks carry
no monetary or delivery authority; typed decoding and verification of the message
bodies remain open (TODO(G4)).

`KagemushaWalletAccountCheckCodeV1` renders the eight-digit check code (`0006 6051`)
that payer and receiver compare before a Send: `code(accountDigest:)` for the reviewed
receiver account digest, `code(accountOriginal:)` or `code(accountID:)` for the wallet's
own account. Kotlin wallets render the same text for the same account (wire record §6,
`fixtures/kagemusha/wallet_account_check_code_v1.json`). The code is display DATA only.

`KagemushaWalletApplePlatformV1` is the iPhone platform adapter of the Rust wallet
Advance provider (Secure Enclave payment key that signs exactly the 32-byte message
the Rust signer passes with `kSecKeyAlgorithmECDSASignatureMessageX962SHA256`,
passcode-bound keychain rollback anchor, protected-data canary and custody root);
`KagemushaWalletAppleSystemV1.swift` holds its replaceable operating-system seams.
Construct it with the app's App ID prefix, which names its own keychain access group.
`attestEnrollment(slot:paymentPublicKey:challengeDigest:)` produces the App Attest
evidence of enrollment step E5; key use and the anchor are reached only through the
Rust provider. Trusted native application startup calls the bridge's
`start_native_wallet` loader with independently provisioned installation pins,
authenticated genesis and the complete signed producer graph. Swift receives only
that opaque runtime handle. `KagemushaWalletRuntimeV1.begin` submits exact
credential, Enrollment CertificateSet, account, account public key and asset-scope
originals. The key is the account's 32-byte Ed25519 key; Native requires that it binds
the account (`specs/account_id_commitment.md` section 6.5). The existing account signs
the returned native challenge, and finish presents the same key with the signature. A successful finish
transfers custody to `KagemushaWalletV1`. A refused finish, for a key that does not bind
the account or a wrong signature, keeps the pending challenge, and begin returns that same
challenge again. `cancelPendingOpen` recovers interrupted
begin delivery; `retryOpenCompletion` recovers an interrupted finish response for
the same live handle without repeating authorization.

`KagemushaWalletV1` exposes observations, exact recovery, folding and activity.
Fresh mutations belong to an admitted `KagemushaWalletExchangeCallV1`.
`reviewSend(requestId:request:destinationAccountOriginal:expectation:)` and
`reviewUnload(requestId:expectation:amount:quote:certificates:chargeBeneficiary:)`
bind the original request ID before Native issues a review. Their closed result is
`ready`, `existing` (Preparing or a retained outcome), or tokenless `waiting`.
Only `ready` is displayed for fresh owner confirmation; `executeReviewed(review)`
uses the ID already bound to that actual capability.

The expectation is mandatory: `.fresh` or `.originalUnstarted(exactProjection)`.
A continuation retains the original request ID, full original projection and every
exact action/companion original, and needs a newly issued Native review plus fresh
confirmation. Native authenticates current source and definite absence; a generic
Unknown status or a hash-only old marker grants no continuation. The bridge ABI has no
old review overload or request-ID-at-execute fallback.

Execution returns `executed`, `existing`, or `retainedReview`. Only typed Native65
restores the exact same live capability after maintenance preflight; an explicit
retry uses that same review and acknowledged approval fence without new confirmation.
A generic execution failure leaves the review consumed. Cleanup preserves the
original error and retires the exact owner if cleanup remains uncertain. Existing
outcomes, conditional attempts and retained-review retries provide no fresh latency
sample. Use exact request status/recovery for selected work. A signed blacklist is local-only:
`installBlacklist(list:certificates:)` stores
it on the phone (a replacement's version must increase), and Native then refuses to pay a
listed receiver or accept a Payment from a listed payer with
`KagemushaWalletErrorV1.blockedStatus` (-15); no proof, wallet state or peer message
carries it. An open Request names no payer. Request setup bytes are
canonical object frames, while peer transports require an Envelope frame. Use
`envelope(_:original:)` and `original(_:envelope:)` for native, bounded conversion
with the expected kind and this wallet's scheme; conversion grants no authority.
Direct-time challenges are bound to the issuing wallet and can be finished or
cancelled exactly once; cancellation changes no anchor. Invalid local response
bounds leave the challenge usable, while native dispatch consumes it even on failure.
Headers and rebuilt authenticated native artifacts are mandatory. An unprovisioned
runtime reports `artifactsUnavailable`; full real-wallet and phone qualification
remain open.

`KagemushaWalletEnrollmentV1` drives E2–E6 under a native-provisioned exclusive
owner. Native configuration selects the genuine approved scheme/policy/root originals.
The existing account first authorizes local key creation, then signs the exact E5
binding over that generated key and original evidence. Native retains E5 before
returning network bytes, including the App Attest key identifier and first assertion.
Enrollment begin returns native-retained issuer dispatch DATA for the selected request ID,
account and asset. `acceptPermit` verifies the rooted signed pre-key permit before returning
the existing-account challenge. Native checks the process-bound, suspend-inclusive elapsed
deadline again at actual key generation. Restart discards live authorization while preserving
the original server attempt for a fresh signed permit.
The issuer still owns live-challenge, account eligibility and platform verification.
Native authenticates and retains its exact E6 evidence and signed credential before
selecting credential zero. `loadRuntime` qualifies the complete proof-source graph;
`beginEnrolled(accountPublicKey:)` then starts the separate account-admission challenge
using those retained originals. Enrollment begin, authorize and E5 retention carry the same
account key. Missing artifacts remain unavailable without losing enrollment custody.

E1 refusals use the closed `u16` codes 1–12 of the design's §2.4 table. The service
relays the issuer's code unchanged without substituting free text. `KagemushaWalletEnrollmentRefusalV1`
names each code, and its `holderClass` (`phone`, `app`, `attempt` or `account`) says what
the holder can do; the app owns the wording. `init(relayedCode:)` admits a code only when
Native's closed table (`connect_norito_kagemusha_wallet_enrollment_refusal_v1`) and this
projection agree, so zero, unknown and Android-only codes are protocol errors for iPhone
evidence. `KagemushaWalletEnrollmentOutcomeV1.parse` reads the one outcome header of a
response: `refused(reason)` (403, terminal for this attempt), `deliveryWithheld(reason)` (403,
code 11 or 12 at E6 delivery: the Issued outcome and its E6 stay retained, so keep the slot
and retry delivery) or `outcomeUnknown` (409: recover or abandon, never restart). A
`Unavailable` response carries no outcome header and is retried with the same originals.
Capacity shortfalls before commit are the typed native statuses
`KagemushaWalletErrorV1.notEnoughStorageStatus` (-12) and `notEnoughMemoryStatus` (-14).

After Bootstrap, `activation()` returns the exact retained signed Activate frame for
ledger submission. It does not confirm ledger activation. Bootstrap originals cannot
be collected before the activation plan retains its complete source copies. Full
issuer/ledger integration and real-device qualification remain separate gates.
Retain each exact signed Activate envelope with the admitted exchange's
`retainActivationAttempt(signedWire:)` before dispatch. Its
`confirmLedgerAttempt` authenticates one direct finality original and synchronizes
missing epoch boundaries under the same exchange. Activate and Unload observations
return `awaiting`, `rejected`, or `confirmed`; only confirmed success establishes
activation or payout, and rejection applies only to that signed envelope. The
confirmed identity is the native consensus commit hash. There is no manual
block-walking confirmation API.

For DA writes, configure the client's local signing context for the target
network and its canonical request credentials for the producer. `submitDaBlob`
uses resumable 1 MiB parts for large payloads. On `pending_pin_authorization`,
review the effective retention in the receipt. With `artifactDirectory` set,
pass the saved `da_request.json` and `da_response.json` to
`iroha app da authorize-pin --request da_request.json --response da_response.json --operator-public-key KEY`
using the producer's CLI configuration and the trusted Torii receipt verification
key. Set `submission.pinScopeSignature` to the resulting signature bytes and
resubmit the same request. A finalized `.taikaiSegment` pin returns `published`
for local stream publication. Other DA classes return `accepted` for local
admission. A finalized duplicate can return either class's corresponding
status on the first call. Provider storage confirmation requires independent
evidence.

Configure the client with its local network signing context and canonical account credentials for prove and verify calls. Use `getDaProofPolicies`,
`listDaCommitments`, `proveDaCommitment`, `verifyDaCommitment`,
`listDaPinIntents`, `proveDaPinIntent`, and `verifyDaPinIntent`. Manifest and
storage-ticket query conveniences accept 32-byte hex, but encode the canonical
Norito JSON transparent-byte wrapper. Proof models preserve `UInt64` exactly
and reject malformed hash checksums, unknown fields, contradictory verification
results, and Merkle paths inconsistent with their bundle location. List calls
use typed forward-only cursors bound to an exact ledger-tip height and block
hash; pass the returned `nextCursor` into the next list request. Commitment and
pin-intent proof selectors are separate from list requests and do not accept
offset pagination.

## Installation

The current SDK ships in this repository under `IrohaSwift/`. Use the local
package from the same source revision as the Iroha node you target until the
signed first-release cut is promoted. The remote coordinates below are release
targets, not evidence that the tags are already public.

The bridge requires the four `soranet_mldsa_*` exports owned by
`crates/soranet_pq/include/soranet_pq.h`. Swift loads those current symbols
unconditionally; an incomplete native artifact fails admission.

Install the authenticated native release archive before resolving the package.
`scripts/validate_norito_bridge_archive.py --consumer` accepts an independently
trusted archive SHA-256 and full producing commit, verifies the clean matching
source checkout, headers, pins, lock, ABI and native slices, and installs into
an absent `dist/NoritoBridge.xcframework`. Consumer Macs need Python 3.10+ and
Apple command-line tools, without the producer's Rust toolchain or exact tool
binaries. See [consumer installation](../docs/norito_bridge_release.md#consumer-installation)
for the command and trust inputs. The signed public release remains unpromoted;
use an authenticated local candidate or build the bridge from source:

```bash
cd /path/to/iroha
export CARGO_TARGET_DIR=/absolute/non-symlink/path/to/iroha-apple-cargo
export NORITO_BRIDGE_OUT_DIR=/absolute/non-symlink/path/to/iroha-apple-artifacts
export NORITO_BRIDGE_BUILD_DIR=/absolute/non-symlink/path/to/iroha-apple-build
export NORITO_BRIDGE_ARCHIVE_OUTPUT=/absolute/non-symlink/path/to/NoritoBridge.xcframework.zip
mkdir -p \
  "$CARGO_TARGET_DIR" \
  "$NORITO_BRIDGE_OUT_DIR" \
  "$NORITO_BRIDGE_BUILD_DIR" \
  "$(dirname "$NORITO_BRIDGE_ARCHIVE_OUTPUT")"
test ! -e "$NORITO_BRIDGE_ARCHIVE_OUTPUT"
export CARGO_BUILD_JOBS=1
export CARGO_INCREMENTAL=0
export CARGO_NET_OFFLINE=true
unset RUSTC_BOOTSTRAP
export RUSTC="$(rustup which --toolchain 1.99.1 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.99.1 rustdoc)"
export MOBILE_SDK_PYTHON_BINARY=/absolute/path/to/python3.12
export SOURCE_DATE_EPOCH="$(git show -s --format=%ct HEAD)"
scripts/build_norito_xcframework.sh \
  --lockfile-path /absolute/non-symlink/path/to/reviewed-release-lock/Cargo.lock \
  --archive-output "$NORITO_BRIDGE_ARCHIVE_OUTPUT"
```

The build requires Python 3.12, stock Rust 1.99.1, and an explicit
`--lockfile-path`; `RUSTC_BOOTSTRAP` must be unset. Normal builds and release
qualification require a separately materialized, read-only external snapshot of
the same canonical reviewed graph. The root source lock and selected build lock
have independent file identities and equal authenticated bytes. These builds
reject in-tree or symbolic Cargo targets. Explicit local integration uses the
fixed checkout directories described below. A nonempty external isolated target
is supported; builds sharing that target or output are serialized by held locks,
and every Apple slice is freshly invoked. The archive owner requires the explicit
epoch, snapshots the complete authenticated generation under the output lock, and
atomically publishes a sorted ZIP with normalized modes and timestamps.

### Swift Package Manager (`Package.swift`)

The immutable first-release dependency is:

```swift
dependencies: [
    .package(
        url: "https://github.com/hyperledger/iroha-swift",
        exact: "0.1.0"
    )
]
```

For development against this checkout, use the source-adjacent package:

```swift
// Package.swift
dependencies: [
    .package(name: "IrohaSwift", path: "/path/to/iroha/IrohaSwift")
],
targets: [
    .target(
        name: "YourApp",
        dependencies: [
            .product(name: "IrohaSwift", package: "IrohaSwift"),
            .product(name: "IrohaSwiftMobileTransports", package: "IrohaSwift"),
            .product(name: "IrohaSwiftTransferUI", package: "IrohaSwift")
        ]
    )
]
```

Import only the products your application uses:

```swift
import IrohaSwift
import IrohaSwiftMobileTransports
import IrohaSwiftTransferUI
```

The host app, not SwiftPM, owns Apple privacy strings and entitlements. Add the
keys used by the rails you enable (replace only the human-readable strings):

```xml
<!-- Info.plist: needed only when the app captures QR with the camera. -->
<key>NSCameraUsageDescription</key>
<string>Scan a wallet transfer QR code.</string>

<!-- Info.plist: Google Nearby. Keep the Bonjour service exact: it is
     IrohaPeerNearbyV1.bonjourService, derived from IrohaPeerNearbyV1.serviceID. -->
<key>NSBonjourServices</key>
<array>
    <string>_D543FE801144._tcp</string>
</array>
<key>NSBluetoothAlwaysUsageDescription</key>
<string>Discover a nearby device for a wallet transfer.</string>
<key>NSLocalNetworkUsageDescription</key>
<string>Exchange a wallet transfer with a nearby device.</string>

<!-- Info.plist: Core NFC reader mode. List your application identifier. -->
<key>NFCReaderUsageDescription</key>
<string>Exchange a wallet transfer over NFC.</string>
<key>com.apple.developer.nfc.readersession.iso7816.select-identifiers</key>
<array>
    <string>F0504B45504B524E464301</string>
</array>
```

NFC selects each app's card by the ISO/IEC 7816-4 application identifier the app
registered with Apple (and in its Android `HostApduService` aid-filter); both phones
of an exchange use the same one. Pass it as
`IrohaPeerNfcCoreNFCConfigurationV1(applicationIdentifier:)`
(`IrohaPeerNfcApplicationIdentifierV1(hex:)`) and list it in the reader's
`select-identifiers` and the HCE `select-identifier-prefixes` below. Apps without
their own registration use the protocol identifier `F0504B45504B524E464301`
(`IrohaPeerNfcApplicationIdentifierV1.protocolDefault`), as shown.

The receiver creates its open Request with `KagemushaWalletExchangeCallV1.request(setupId:amount:)`
and hosts its carrier with `IrohaPeerNfcCardSessionControllerV1.start(sessionID:receiveRequest:)`.
The payer uses `IrohaPeerNfcReaderServiceV1.readRequest()` to read the open Request.
The result returns after CoreNFC invalidates that exact reader session; a missing
invalidation callback fails the read instead of releasing the app to present an
overlapping authentication prompt. The app displays the amount and receiver, then
starts hardware confirmation from the payer's explicit confirmation action.
After approval it retains both the exact Payment and `paymentCompanion(payment:)`
in a durable sender checkpoint and calls `run(restoredCheckpoint:)` to deliver the
Payment and receive its Credited acknowledgement. The companion comes from that
retained Send's historical credential and issuer, including after renewal.
Cancelling approval keeps the original Request for an explicit retry and starts no
delivery reader.

If contact is interrupted, `run(restoredCheckpoint:)` resumes the exact retained
Payment without another debit. A receiver whose card session stops restarts with
`start(sessionID:receiveRequest:)` and the same session identifier, Request bytes,
and retained admission or acknowledgement. While a receiver finishes saving, the
reader retries admission/commit storage-failure replies within the same hold,
bounded by twelve attempts and the operation deadline. The card retains one
context-bound durability worker across APDU timeouts; replays await that same work.
Cancellation or session retirement prevents late results from entering another
session and retains the shared worker lease until the callback actually returns.

The reader restarts polling immediately after recoverable contact loss and keeps
the contact open for redetection for up to thirty seconds, within its whole-operation
deadline. Returning contact resumes the saved checkpoint immediately; cancellation
ends the wait. `durableResponseTimeoutMilliseconds` can extend only `BEGIN_PAYMENT`
and `COMMIT` responses (up to 35 seconds) for receiver persistence and proof work.
Discovery, connection, reads, writes and final acknowledgement retain the shorter
`platformCallTimeoutMilliseconds` deadline.

An established card session that reaches Apple's duration limit reports
`.failed(.sessionDurationReached)` before `.ended`; other failures and explicit
cancellation do not identify that expiry. `.ended` describes radio termination,
not completion of detached wallet callbacks. Capture the presentation's
`latestSessionSettlement` handle before replacing it and await `wait()` before
reusing its application state. The handle completes only after that presentation
can dispatch no more callbacks, its reserved Request/admission/commit callbacks
have returned, and its durability lease has been released. Cancellation removes
only the waiter. Settlement does not imply monetary success: the application
must retain and check the exact Request/admission/acknowledgement results before
rearming. The SDK does not automatically restart a card session. Apple enforces a
cooldown after expiry; a replacement can return `cardSessionSystemUnavailable`,
so applications must bound any automatic retry and honor explicit user stops.

The schema-3 Spartan profile (`kagemushaSpartanPaymentV3`) uses the same commands,
chunk framing, checkpoints and resume. Its originals are bound only by the installed
wallet. `IrohaPeerNfcProfilePolicyV1(profile: .kagemushaSpartanPaymentV3)` alone can
read a hosted Request (tap 1), but every Payment, checkpoint, card session and
delivery fails closed. Use the `profilePolicy` of a `KagemushaSpartanPeerNfcBindingV1`
for the whole exchange:

- **Payer.** Call `payer(wallet:sendOperationId:request:)` after the protected Send
  of exactly that Request.
  - The only Payment it accepts is Native's retained output of that operation, at
    most `IrohaPeerNfcV1.maximumPaymentMessageBytes`.
  - Native binds the Payment to the Request's signed terms. The completed Request's
    payer wallet must be this wallet, under the snapshot's signed asset.
  - `senderCheckpoint(sessionID:acknowledgement:)` is the durable checkpoint for
    `run(restoredCheckpoint:)`.
  - A CreditStatus counts only after `verifyCreditStatus(sendOperationId:request:status:)`
    checks it against that retained Payment. This happens before the reader persists
    or confirms it. The folded status has no readable scheme; that Native check
    enforces it.
- **Receiver.** Call `receiver(wallet:requestId:request:)`.
  - It hosts only Native's own issued Request for that identity. Native's
    issue-or-retrieve returns the exact original, even after a later head.
  - A Payment counts at COMMIT only after `verifyPayment(_:matching:)`.
  - The COMMIT handler's acknowledgement must come from
    `acknowledgement(receiveOperationId:payment:)`. That is Native's
    Payment-matched `receivedCreditStatus(requestId:receiveOperationId:payment:)`, which
    answers only when the released Receive took exactly the delivered complete Payment
    (at most `IrohaPeerNfcV1.maximumPaymentMessageBytes`). The request-only
    `receivedCreditStatus(requestId:receiveOperationId:)` reads a selected operation's
    archived status for display.
  - A restarted card passes `durableAcknowledgement(sessionID:payment:acknowledgement:)`
    as `restoredDurableAcknowledgement`.

Wallet V1 binding is unchanged. Values validated under one binding are never accepted
under another.

Reader builds also need the Near Field Communication Tag Reading capability,
which produces this entitlement:

```xml
<key>com.apple.developer.nfc.readersession.formats</key>
<array>
    <string>TAG</string>
</array>
```

Both reader and card controllers expose `updateAlertMessage(_:)` for localized progress
on the system NFC sheet. Use contact-established/lost observations for connection feedback;
local payment or receipt completion alone does not establish a live radio connection. Card
updates after stop are ignored, and contact observations do not change retained payment bytes.

Receiver/CardSession builds additionally require an Apple-provisioned HCE
profile containing the following entitlements. Do not make CardSession a
runtime fallback: require iOS 17.4 or newer and proceed only when
`IrohaPeerNfcCardSessionControllerV1.availability(...)` reports an eligible
device.

```xml
<key>com.apple.developer.nfc.hce</key>
<true/>
<key>com.apple.developer.nfc.hce.iso7816.select-identifier-prefixes</key>
<array>
    <string>F0504B45504B524E464301</string>
</array>
```

A Nearby receiver may advertise before it holds a Request:
`IrohaPeerNearbyDiscoveryContextV1.freshReceiver(profile:)` binds the session to a
random value. After HELLO and AUTH, the receiver sends the open Request, the payer
sends Payment with its PayerCompanion, and the receiver sends Credited inside the
authenticated session. The payer receives four records and the receiver three;
retired encrypted-Ask kind 4 is rejected.

The three user-visible codes are Request, Payment and Receipt (Credited), in that order.
Request uses the `KWRQAC1` carrier with its destination-account original; Payment uses
`KWPYPC1` with its exact payer companion. Their respective payload bounds are 14,146
and 12,098 bytes; each envelope remains bounded at 10,034 bytes. Native authenticates
both originals when `receiveWithCompanion(requestId:payment:companion:)` receives the Payment.
`paymentCompanion(payment:)` uses setup selector 55. Call `wallet.beginExchange()` and
`exchange.admit()` synchronously before UI, actor or worker enqueue. Fresh mutations belong
to the admitted `KagemushaWalletExchangeCallV1`; keep the exchange through Request, review,
time and carrier waits. Finish accepted tasks after teardown, then end the exchange off the
main thread. `requestEnd()` fences admission before enqueueing that join. Exact-origin
review/time cleanup remains available after the fence.

`call.observeCredited(sendRequestId:credited:)` uses selector 56 to retain the exact receipt
in Native before verification; it returns payer evidence without dispatching ArchiveSent.
`wallet.resumeDeferredReceipt()` (57) processes at most one retained intake, and
`wallet.drainDeferredArchive()` (58) performs a bounded Native-selected maintenance turn.
Its wait/reconciled/executed outcomes remain distinct from Payment delivery and from the
nested completion status. Native alone checks recovery, exchange occupancy, fold coverage,
charging, count and age. No host queue handle or force flag exists. The read-only
`deliveryProjection` accepts only the exact completed Archive anchor; newer receipts use
`observeCredited`. Direct Archive producers and selectors 3, 41 and 54 are retired.

#### NoritoBridge policy (SwiftPM)

`Package.swift` checks for `dist/NoritoBridge.xcframework` next to the repository root and fails package resolution when the bridge is missing. Runtime errors such as `ConnectCodecError.bridgeUnavailable` and `SwiftTransactionEncoderError.nativeBridgeUnavailable` include the same bridge-location hint for broken or unloaded bridge symbols.

The canonical XCFramework contains `ios-arm64`, the universal
`ios-arm64_x86_64-simulator` slice, and the universal
`macos-arm64_x86_64` slice. The macOS slice must contain both `arm64` and
`x86_64`; the artifact checker rejects single-architecture substitutions.

Every bridge build includes mandatory privacy support using stock
Rust 1.99.1. Building an artifact does not establish provider, proving, hardware,
or release qualification. To build with the reviewed external graph:

```bash
export CARGO_TARGET_DIR=/absolute/non-symlink/path/to/iroha-apple-cargo
export NORITO_BRIDGE_OUT_DIR=/absolute/non-symlink/path/to/iroha-apple-artifacts
export NORITO_BRIDGE_BUILD_DIR=/absolute/non-symlink/path/to/iroha-apple-build
mkdir -p \
  "$CARGO_TARGET_DIR" \
  "$NORITO_BRIDGE_OUT_DIR" \
  "$NORITO_BRIDGE_BUILD_DIR"
export CARGO_BUILD_JOBS=1
export CARGO_INCREMENTAL=0
export CARGO_NET_OFFLINE=true
unset RUSTC_BOOTSTRAP
export RUSTC="$(rustup which --toolchain 1.99.1 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.99.1 rustdoc)"
scripts/build_norito_xcframework.sh \
  --lockfile-path /absolute/non-symlink/path/to/reviewed-release-lock/Cargo.lock
```

Every Apple slice includes the mandatory privacy support and
records the fixed `privacy-production-enabled` provenance marker. There is no
enable/disable option. Provider, hardware, proving and release qualification
still require their respective evidence.
The builder always compiles all five target libraries into the one caller-selected target,
uses the explicitly selected `Cargo.lock`, and fails closed if `xcodebuild` cannot
package them. The validator, Swift pin projector, and archive owner require the
same explicit `--lockfile-path`; omitted, symbolic, source-contained alternate,
and unreviewed external selections are rejected.

For local Debug tests on an Apple Silicon iOS Simulator, select the application's
public wallet runtime authority and signer as described below. Install the pinned
Rust toolchain with the `aarch64-apple-ios-sim` target and populate the offline
Cargo cache. Run from the Iroha repository root.

```bash
scripts/build_norito_simulator.sh
scripts/with_norito_simulator.sh  # recheck the existing artifact without building
```

Run each local simulator build through the wrapper. It preserves the caller's
working directory and passes all arguments through to the command. For example,
from a sibling application checkout, run

```bash
../iroha/scripts/with_norito_simulator.sh xcodebuild test -workspace App.xcworkspace \
    -scheme App -destination 'platform=iOS Simulator,name=iPhone 16e'
```

Several wrapper commands can use the same bridge at once. A rebuild takes
exclusive access before Cargo starts and keeps it through the final checks.
If another command holds an incompatible lock, retry when it finishes. A
failed preflight restores the previous framework, or removes the rejected
framework on a first build.

The wrapper sets `MOBILE_SDK_IOS_SIMULATOR_DEBUG=1` and evaluates the ordinary
manifest with `--manifest-cache none` before starting the command. Setting the
variable alone can reuse a cached manifest after the checkout or files change.
The manifest checks the source commit, ABI, simulator slice, module map, headers
and archive checksum under `target/norito-simulator`. The wrapper then compares
every native source, the lockfile and the wallet selection with those recorded
when the bridge was built, including uncommitted edits, and names what changed.
Run `scripts/build_norito_simulator.sh` again if the wrapper rejects the bridge.
Rebuild after switching commits, even if only Swift files changed. Uncommitted
Swift-only edits can reuse the archive. If a wallet variable is unset, the wrapper prints
the value compiled into the bridge. Keep the selector unset for device, macOS,
Release and external artifact builds. This path does not qualify release artifacts.

For integration inside this checkout, set the application's independently selected
`MOBILE_SDK_WALLET_RUNTIME_AUTHORITY` and
`MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX` public signer configuration.
Prepare the pinned Rust toolchain and its Apple targets, and populate the
Cargo cache for offline use. From the canonical repository root, run:

```bash
python3.12 scripts/build_norito_local_integration.py
export MOBILE_SDK_APPLE_ARTIFACT_DIR="$PWD/target/norito-bridge-local/artifacts"
```

The launcher prepares the fixed, ignored mode-0700 cache directories, selects
the pinned Rust compilers, and passes its Python 3.12 executable to the
authenticated `--local-integration` builder. It builds all five Apple slices, including
the iOS simulator archives. Pass `--allow-dirty-source` explicitly if needed.
Follow the pin projection and validation steps in
[Checkout-local Swift integration](../docs/norito_bridge_release.md#checkout-local-swift-integration)
before consuming the artifact. Its local-only scope is ineligible for release,
archive publication, and CI handoff.

A separate `MOBILE_SDK_LOCAL_UNIT_ARTIFACT_DIR` input may select a producer-validated
single-host macOS archive for debug unit tests. It requires genuine current-source
static capture, strict archive auditing, complete-archive native consumer checks, and the
explicit `local-unit` artifact schema. It retains every package test and exact
ABI-34 admission. It cannot be selected together with the external/release input;
iOS and Release compilation reject it. It is never accepted by the canonical
three-slice validator, pin owner, archive owner, or release publication.

For the complete local macOS Debug test suite, use this command from the repository
root with Python 3.12, full Xcode selected through `xcode-select` or `DEVELOPER_DIR`,
and rustup installed:

```bash
python3.12 scripts/test_swift_local.py
```

Unset `MOBILE_SDK_LOCAL_UNIT_ARTIFACT_DIR`, `MOBILE_SDK_APPLE_ARTIFACT_DIR`, and
`MOBILE_SDK_REQUIRE_EXTERNAL_APPLE_ARTIFACT` before running it. The command builds
the current native source, produces and verifies its local-unit artifact, then
runs every Swift test and verifies the inputs again. Cargo reuses
`target/native-sdk-host-local` (override with an absolute `--target-dir`). SwiftPM
uses a fresh `swift-build` directory inside each
`target/qualification/swift-local-*` run so XCTest loads the current bundled
fixtures together with its executable. Earlier `IrohaSwift/.build` outputs remain
untouched. Fresh artifacts and logs remain beside the Swift build outputs.
`--jobs` optionally sets the Cargo job budget.
The command leaves `dist/` untouched and never accepts a stale ABI. Direct
`swift test` still requires a matching artifact to be prepared and selected first.

The local native guard retains broad source snapshots and their changes as
diagnostics. Admission independently verifies every emitted compiler dependency,
including proc macros and build scripts, plus native recipes, runtime assets,
manifests and configuration. Those inputs must retain both their bytes and file
identities through the build, archive retention, ABI probe and Swift execution;
an unused whole Rust file may change only when it is outside that complete
projection. A refused capture remains refused. Retry with the command above to
create fresh evidence in the warm build lane. This local scope does not establish
release or physical-device qualification.

The Apple pull-request lane preserves that build envelope while avoiding a
hosted-runner timeout: five isolated macOS jobs each build one attested target
library, and the sole Swift assembler accepts them only when their independent
archive digests and exact source, lock, toolchain, SDK, deployment-target, and
feature attestations all match. The assembler then produces the same three-slice
XCFramework and authenticated handoff used by the Swift lifecycle consumer.
Each attestation also retains its runner's Python, Git, and rustup evidence;
those orchestration tools may differ because they do not enter the hermetic
Cargo invocation.

CI runs `.github/workflows/mobile_sdk_artifacts.yml` to authenticate the exact
external Apple artifact, enforce mandatory missing-artifact rejection, run the
complete Swift suite, package the final ZIP, and validate SwiftPM consumers.
Release validation must include an ordinary application package that depends on
the public `IrohaSwift` product and executes native operations without unsafe
linker flags, as well as the packaged XCFramework ZIP consumer.

### SwiftPM delivery

SwiftPM is the sole supported Swift delivery path; CocoaPods support is retired.
`IrohaSwift/VERSION` owns the Swift package version, canonical `v<version>` tag,
and `NoritoBridge-v<version>.xcframework.zip` name. Materialize that authenticated
framework before resolving the path-based binary target. The package's ordinary
native export references preserve runtime symbol lookup without unsafe flags.
Public installation evidence requires the immutable asset, reviewed package
source, an installed Release consumer, and signed provenance (see
[`docs/norito_bridge_release.md`](../docs/norito_bridge_release.md)).

Usage:
```swift
import IrohaSwift

let toriiURL = URL(string: "https://torii.example")!
let sdk = IrohaSDK(baseURL: toriiURL)
let gostSDK = IrohaSDK(baseURL: toriiURL, defaultSigningAlgorithm: .gost2012_256A)

// Generate an ML-DSA-65 signing key
let signingKey = try sdk.generateSigningKey()
let accountId = try AccountId.makeI105(publicKey: try signingKey.publicKey(),
                                      algorithm: signingKey.algorithm.wireName)
let asset = "66owaQmAQMuHxPzxUN3bqZ6FJfDa"

let walletToken = "<wallet-session-token>"
let networkId = try NetworkId(literal: configuredNetworkIdLiteral)
let feePayment = FeePaymentIntent.authority(chargeLimits: [], gasLimit: nil)
let toriiAuth = try ToriiClientAuthentication.bearerToken(
    walletToken,
    accountId: accountId,
    dataspaceId: "banka.paynet"
)
let torii = ToriiClient(
    baseURL: toriiURL,
    authentication: toriiAuth,
    localSigningContext: ToriiLocalSigningContext(networkId: networkId)
)

// Account onboarding requires the dedicated route token explicitly. It remains
// separate from an optional global X-API-Token configured on the client. Plan,
// prepare, durably persist, and only then submit one exact envelope; no body
// contains a key or token.
// The bundled Norito bridge encodes the exact receipt body and verifies its
// domain-separated hash, exact genesis-derived network, and authority signature before
// prepare or submit. The signature is checked under the receipt's
// `authority_public_key` only after that key builds the receipt's authority account.
// An older/missing bridge fails closed; JSON is never used as receipt hash input.
let onboardingIntent = try ToriiAccountOnboardingPlanRequest(
    alias: "merchant@paynet",
    accountId: accountId
)
// Persist this exact request with the workflow; every prepare, proof read, reopen,
// and submit requires it so a signed receipt cannot substitute the original intent.
let onboardingReceipt = try await torii.planAccountOnboarding(
    onboardingIntent,
    onboardingToken: routeToken,
    expectedAuthority: configuredOnboardingAuthority,
    expectedNetworkId: networkId
)
// Persist the caller's 64-character lowercase hexadecimal request ID across retries.
// It identifies this operation; it does not promise server-side deduplication.
let verifiedReceiptPlanHashHex = try ToriiAccountOnboardingReceiptVerifier.canonicalHash(
    canonicalBodyNorito: ToriiAccountOnboardingPlanBodyNorito.encode(onboardingReceipt.body)
).hexEncodedString()
let onboardingBinding = try ToriiPreparedOperationBindingV1(
    semanticHashHex: verifiedReceiptPlanHashHex,
    kind: .onboarding,
    requestId: persistedCallerRequestId,
    executionExpiresAtUnixMs: onboardingReceipt.body.validUntilMs
)
let onboardingPreparation = try await torii.prepareAccountOnboarding(
    onboardingReceipt,
    request: onboardingIntent,
    binding: onboardingBinding,
    feePayment: feePayment,
    onboardingToken: routeToken,
    expectedAuthority: configuredOnboardingAuthority,
    expectedNetworkId: networkId
)
switch onboardingPreparation {
case let .proofRequired(proof):
    // This result is nonterminal. After every prepare or reopen, obtain one
    // signed atomic observation before treating the original intent as satisfied.
    try JSONEncoder().encode(proof).write(to: onboardingProofURL, options: .atomic)
    let retained = try JSONDecoder().decode(
        ToriiAccountOnboardingProofRequiredPrepareResponseV1.self,
        from: Data(contentsOf: onboardingProofURL)
    )
    let verification = try await torii.verifyAccountOnboardingCurrentState(
        retained,
        request: onboardingIntent,
        receipt: onboardingReceipt,
        binding: onboardingBinding,
        expectedAuthority: configuredOnboardingAuthority,
        expectedNetworkId: networkId,
        canonicalAuth: canonicalAuth
    )
    print(verification)
case let .prepared(envelope):
    // The coordinator must persist these exact bytes before the first submit.
    try JSONEncoder().encode(envelope).write(to: onboardingEnvelopeURL, options: .atomic)
    let retained = try JSONDecoder().decode(
        ToriiAccountOnboardingPreparedTransactionV1.self,
        from: Data(contentsOf: onboardingEnvelopeURL)
    )
    let outcome = try await torii.submitPreparedAccountOnboarding(
        retained,
        expectedFeePayment: feePayment,
        request: onboardingIntent,
        onboardingToken: routeToken,
        expectedAuthority: configuredOnboardingAuthority,
        expectedNetworkId: networkId
    )
    // Treat Pending as nonterminal and reconcile this same retained hash.
    print(outcome.outcome)
}

// Faucet preparation is a separate child mutation and must happen only after
// onboarding is Applied. A ProofRequired result is nonterminal until one fresh
// atomic account-and-alias observation matches; rerun it after reopening
// durable state. Use a distinct `.faucet` binding/idempotency digest, persist
// the returned `ToriiAccountFaucetPreparedTransactionV1`, then pass those same
// bytes and this independently configured policy to both prepare and submit.
// A V1 claim always carries a positive direct PoW anchor height and nonempty
// canonical lowercase nonce hex; neither field has a null/optional form.
// The faucet authority's key (canonical multihash) comes from the same trusted
// configuration and must build `configuredFaucetAuthority`.
let faucetPolicy = try ToriiAccountFaucetPolicyV1(
    faucetAuthority: configuredFaucetAuthority,
    faucetAuthorityPublicKey: configuredFaucetAuthorityPublicKey,
    assetDefinitionId: configuredFaucetAssetDefinitionId,
    amount: try KotodamaQuantity(configuredFaucetAmount)
)
// `prepareAccountFaucet(..., policy: faucetPolicy, expectedNetworkId: networkId)`
// and `submitPreparedAccountFaucet(..., policy: faucetPolicy,
// expectedNetworkId: networkId)` reject authority, asset, amount, or fee-intent
// substitution before a retained envelope is submitted.

// Operator alias setup is plan-only on Torii. The wallet verifies the plan
// hash, its genesis-derived network identity, and byte-identical instruction
// frames, signs one ordinary transaction, and submits it through the existing
// pipeline endpoint.
let setupPlan = try await torii.planAliasSetup(setupRequest, canonicalAuth: canonicalAuth)
try await sdk.submitAliasSetupPlan(
    setupRequest,
    networkId: networkId,
    plan: setupPlan,
    bodyEncoder: encodeCanonicalAliasPlanBody,
    feePayment: feePayment,
    signingKey: signingKey
)

// Or opt into any native-bridge signing algorithm explicitly.
let gostSigningKey = try gostSDK.signingKey(fromSeed: Data("seed".utf8))

// Read the account's balance of one asset (see "Collection queries")
let balances = try await torii.accountAssets(of: accountId).page(
    ToriiListQuery(filter: ToriiAccountAsset.Fields.asset == asset)
)
print(balances.items.map(\.quantity))

// List attachments published via the Torii app API
torii.listAttachments(canonicalAuth: canonicalAuth) { result in
    print("attachments:", result)
}

// Build and submit a signed transfer.
// A non-empty `description` is preserved exactly in signed transaction metadata under `memo`.
let transfer = TransferRequest(
    networkId: networkId,
    authority: accountId,
    assetDefinitionId: "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
    quantity: "1.23",
    destination: "<destination_account_i105>",
    feePayment: feePayment,
    ttlMs: 60_000
)
let envelope = try sdk.buildSignedTransfer(transfer: transfer, signingKey: signingKey)
let status = try await sdk.submitAndWait(envelope: envelope)
print("pipeline status:", status)

// Interleave canonical instruction frames and deployed-contract calls in one
// atomic transaction. All items share the signed gas limit.
let invocation = try TransactionContractInvocation(
    contractAddress: contractAddress,
    expectedCodeHash: expectedCodeHash,
    entrypoint: "apply",
    arguments: argumentRecord
)
let mixedEnvelope = try sdk.buildSignedExecutableBatch(
    networkId: networkId,
    authority: accountId,
    entries: [
        .instruction(registerFrame),
        .contractCall(invocation),
        .instruction(transferFrame),
    ],
    feePayment: .authority(chargeLimits: [], gasLimit: 500_000),
    signingKey: signingKey
)
```

Executable batches must be non-empty. Contract-call entries require a positive
signature-bound gas limit and an exact lowercase V1 Bech32m contract address;
invalid payloads are rejected before signing.

### Review a transfer fee before submission

Use the wallet's Ed25519 keypair and the network's signing context. Use the
configured I105 `networkPrefix` for both sender and recipient. Preparation
authenticates only a fee quote request and rejects drafts that already have
charge limits.

```swift
let sender = try keypair.accountId(networkPrefix: networkPrefix)
let payments = IrohaSDK(
    baseURL: toriiURL,
    localSigningContext: ToriiLocalSigningContext(networkId: networkId),
    canonicalRequestAuth: ToriiCanonicalRequestAuth(
        accountId: sender, privateKey: keypair.privateKeyBytes
    )
)
let draft = TransferRequest(
    networkId: networkId, authority: sender, assetDefinitionId: asset,
    quantity: "1.23", destination: recipient,
    feePayment: .authority(chargeLimits: [], gasLimit: 1_000), ttlMs: 60_000
)
let prepared = try await payments.prepareTransfer(draft, keypair: keypair)
```

Show the payer from `prepared.quote.intent` and all `prepared.chargeLimits`.
These limits are signed maxima. Check ledger balances for the actual debit.
After confirmation, persist `prepared.hashHex` and submit the exact signed bytes
with `try await payments.submitAndWait(envelope: prepared.envelope)`.
If the outcome is uncertain, look up the original hash with
`try await payments.collections.getTransactionStatus(hashHex: prepared.hashHex)`.
A timeout or missing status alone does not justify another payment.
Ask for confirmation again if a new quote is needed.

### Cancel an asset lock with an exact state precondition

`CancelAssetLockInstructionV1` implements the first-release two-field
compare-and-cancel contract. The convenience initializer hashes exact,
nonblank lock-id text without surrounding whitespace or a BOM with native
Blake2b-256, sets Iroha's hash marker bit, and emits the checksummed `EscrowId`
literal. The preimage is bounded by
`CancelAssetLockInstructionV1.maxLockIdUTF8BytesV1` (4,096 UTF-8 bytes, not
characters), while the on-wire `EscrowId` remains 32 bytes. Internal bytes are
never trimmed or normalized. The expected remaining amount must use canonical
positive `Quantity` spelling:

```swift
let cancellation = try CancelAssetLockInstructionV1(
    lockId: "appeal-case-2048",
    expectedRemainingAmount: "250"
)
let instructionJSON = try cancellation.noritoJSON()
let instructionFrame = try cancellation.transactionInstructionFrame()
```

Use the `escrowId:` initializer when the exact canonical marked hash literal
comes from finalized ledger state. `noritoArchive()`, `decodeNoritoArchive(_:)`,
`decodeBareJSON(_:)`, and `decodeInstructionJSON(_:)` enforce the byte-canonical
two-field V1 shape. Missing `expected_remaining_amount`, zero or noncanonical
quantities, aliases, extra fields, malformed hash literals, legacy one-field
archives, and trailing bytes all fail closed. Old development state carrying
the retired one-field layout must be discarded and reseeded.

Lease renewal and native auto-renew use the same local-signing flow through
`planAliasLeaseRenewal`, `planAliasAutoRenew`, and
`submitAliasLifecyclePlan`. An exact auto-renew no-op returns without creating
or submitting an empty transaction. Visibility-aware reads are available as
signed or unsigned overloads of `resolveAccountAlias`,
`resolveAccountAliasIndex`, and `aliasesByAccount`; signed calls emit the
canonical Iroha account/signature/timestamp/nonce headers. Alias plan and
intent values never contain API tokens or private keys.
The default alias frame codec uses the bundled Rust instruction registry to
typed-decode and canonically re-encode every complete planner frame; an older
or missing bridge fails closed. Advanced callers may still inject an equivalent
registry codec for testing or alternate packaging.

Wallet-scoped Torii deployments commonly require the `Authorization`,
`X-Account-Id`, and `X-Dataspace-Id` headers on every request. Use
`ToriiClientAuthentication` or `defaultHeaders` on `ToriiClient` so the SDK
attaches those headers centrally instead of repeating them at each call site.
Credential-bearing headers are rejected over plain HTTP or host-mismatched
requests by the shared transport-security check.

`TransferRequest`, `MintRequest`, and `BurnRequest` expect
an exact genesis-derived `NetworkId` plus canonical unprefixed Base58
asset-definition IDs on the Swift surface. Human chain labels are display and
configuration values only and are never converted into a signing domain.

`IrohaSDK` validates the exact network identity and canonical account/asset
identifiers before signing and fails fast on malformed inputs. Override
`creationTimeProvider` when you need deterministic timestamps for fixture
generation or offline signing flows. `defaultSigningAlgorithm` controls the SDK
helpers used by `generateSigningKey()` / `signingKey(fromSeed:)`; `Keypair`
convenience APIs are Ed25519-only while native-backed algorithms use
`NoritoBridge`.

### Peer transport V1

The QR, NFC, and Nearby carriers (`IrohaPeerWireV1`, `IrohaPeerQRV1`,
`IrohaPeerNfcV1`, `IrohaPeerNearbyV1`, with the platform adapters in
`IrohaSwiftMobileTransports`) move complete KAGEMUSHA wallet V1 envelope frames
inside IPM1 messages ([kagemusha_wallet_wire_v1.md](../specs/kagemusha_wallet_wire_v1.md)
§6); no transport has a second codec. A carrier checks each frame only
structurally (`KagemushaWalletWireV1.inspectEnvelope`); its framing is outside every
digest and signature and grants no authority, so the wallet still performs typed
decoding and signature verification.

### Petal Stream optical transport

Petal Stream is the animated "streaming QR" in the Sakura-storm look (format
6). Each portrait card shows a square of four sakura-blossom finders, a
storm of 3,376 petals on 34 concentric bands (light inside a faint `天`, pink
outside) and three dotted rings, with a band of 306 katakana tiles above and
below it. Pink centres and five pink stamens mark each blossom. The ring dots
and glyphs on dark tiles fade from pink to ice blue towards the edges of the
card. The square carries five independent lanes (ring dots `D` and the
four quarter-turn sectors `0`–`3` of the petal field), each one whitened
Reed–Solomon codeword of fountain-coded 16-byte atoms, and a turn lane on top
of every field lane: once a field lane is read, the first 360 of its lit petals
each show two more bits by being turned 0°, 45°, 90° or 135° about their
centres. Up to 64 more lit petals carry extra parity in groups of four.
Each band's 298 data tiles show one bit in
their polarity (light or dark tiles, lanes `P0`, `P1`) and four in their
katakana (one of イロハニヘトワカレムノケアヒスン in
lanes `K0`, `K1`).

Every frame carries a checked stream beacon (`0x60`) in the final slot of
one rotating field sector. The four sectors carry 19 atoms in total. Lane
`D` repeats the beacon every fourth frame and adds one atom otherwise. With
turns and both katakana bands, a frame carries up to 52 atoms (832 bytes).
A receiver can join through any one field sector, even in a mirrored capture
with the rings obscured.

Before the first beacon the assembler stores one copy of each distinct
combination of tag, atom ID and bytes. Beacons bind the lane header, lane
number and metadata with CRC-32C. The tag must match the low payload CRC
byte and all three reserved bytes must be zero. The assembler consumes a
field beacon before its atoms, including after a merge. A stream change
requires consecutive sightings of the new identity on two distinct frames.
The scanner skips repair lanes when it rejects a checked identity, even
if the short stream tags match.

`Sources/IrohaSwift/Petal/` is a function-by-function port of the normative
Rust crate `crates/iroha_petal` (decoder, turn and band readers included) and
passes the shared fixtures `fixtures/petal/petal_stream_v6.json` and
`fixtures/petal/petal_captures_v6.json`.

```swift
// Play an IPM1 message with automatic pacing. Payloads may be up to
// 16 MiB - 1. Receivers accept 64 KiB by default.
let encoder = try PetalStreamEncoder(payload: message.encoded, kind: 1)
PetalStreamView(encoder: encoder)                    // IrohaSwiftTransferUI

// Receiver: feed camera frames into one scan session.
let analyzer = PetalCameraAnalyzer { outcome in       // IrohaSwiftMobileTransports
    if let done = outcome.completed { handle(done.payload) }
}
analyzer.attach(to: videoDataOutput)
```

`PetalStreamView` shows the first `encoder.systematicFrames` cards at up
to 12 fps. For 12,182 bytes this takes 39 cards and 204 display ticks at
60 Hz (3.4 s). The view then sends fresh cards at up to 10 fps to give
slower cameras time to combine captures. Throughout playback every fourth
card lasts an extra 1/60 s. This helps a camera avoid repeatedly exposing
across card changes. The opening pass runs once, even when the 16-bit
counter wraps.
Set `framesPerSecond` in the initializer for a fixed rate throughout playback.
Custom players can use `encoder.playback.seconds(at:)` and
`encoder.playback.frame(at:)` to schedule frames against a monotonic clock.

Use `outcome.phase.guidance` for camera feedback and `outcome.progress.rank`
out of `outcome.progress.sourceAtoms` for progress. The scanner searches for
the card, synchronizes on a checked beacon and receives independent atoms.
After 1.5 seconds without rank growth it suggests reframing. Completion
requires a verified payload CRC. A new stream restarts the idle and
absolute timeouts.

- `PetalStreamEncoder` / `PetalStreamAssembler` are the sender and receiver
  stream codecs; `PetalDecoder.decode(_:)` reads one `PetalLuma` frame (any
  rotation, optionally mirrored) and `PetalScanSession` combines decoding,
  reassembly and idle/absolute timeouts. The field lanes are first read against
  the light and dark levels of the finders. The decoder searches the pose
  (`PetalPose`) for lens distortion when it misses the outer petals. For unread
  sectors it compares local contrast normalisation with subtraction of light
  from nearby petals. Only the more uniformly separated result gets a second
  Reed–Solomon search per sector, including when captures are averaged.
- `PetalScanSession` averages up to four captures of each of the last six
  shown frames to recover field lanes lost to noise or display banding.
  Independently decoded lane headers identify each group; unkeyed or torn
  captures are excluded, and recovered lanes must name the same shown frame.
  `PetalScanOutcome.merged` reports recovered lanes separately from the lanes
  read in one capture; `PetalScanStats.merges` and `.mergedLanes` count the
  attempts and recoveries (`.laneD` and `.fieldLanes` the single-capture reads).
  `PetalDecoder.fieldEvidence(_:frame:)` and `.mergeFields(_:skip:)` expose the
  same averaging for custom camera pipelines.
- Each turn lane starts with an RS(90, 68) codeword containing four repair
  atoms and a CRC-32C check bound to the field lane header.
  `PetalTurns.carriers(_:sector:)` lists the 360 core cells.
  `PetalTurns.physicalCarriers(_:sector:)` includes the extra parity cells.
  `PetalFrameCells.setTurns(_:)` places the core and computes this parity.
  `turnWord(sector:)` returns the 90-byte core. The reader tries the core
  first. If it fails and extra parity is available, the reader retries with
  up to 38 parity bytes, treating any missing suffix as erasures. If the lane
  still fails, the reader divides its sector into four arcs and removes each
  turn position's mean score per arc to compensate for directional blur.
  A final trial uses stronger neighbour subtraction on that sector's saved
  samples. If score margins are consistent, it retries Reed–Solomon once
  with one low-confidence byte erased per four available parity bytes.
  Every attempt requires the field-bound CRC-32C.
  `PetalTurns.readTurns(_:frame:skip:)` fits pose offsets and camera blur
  from a sample of the carrier petals and their neighbours. If the fitted
  blur is too high the reader stops there. Otherwise it reuses the sampled
  windows and initial decisions, reads the remaining petals, then subtracts
  lit neighbours to refine each turn. `PetalScanSession` tries each
  turn lane once per shown frame and backs off after failed reads. It reports
  the results in `PetalScanOutcome.turned` and
  `PetalScanStats.turnTries`/`turnLanes`.
  `PetalTurns.observedTurns(_:frame:)` exposes every carrier's decision for
  diagnostics. The reader builds its tables once and reuses its working memory
  across captures.
- `PetalKana` holds the kana lanes: the codec (`P0`/`P1` one RS(37, 20)
  codeword of one repair atom, `K0`/`K1` one RS(149, 116) codeword of seven,
  each closed by a CRC-32C over the stream tag, the frame and the lane) and the
  band reader. `PetalKana.readKana(_:frame:header:skip:)` places every tile of
  a decoded capture by the square's pose. For 5–7.5 px projected glyphs it
  tries a 6 × 6 grid with integer weights. The reader can reuse these
  samples to estimate local brightness, spill from nearby strokes and
  varying blur. The reader uses Reed–Solomon parity to search for likely
  glyph changes. When optical scores are close, the reader uses the tile's
  verified colour to order alternatives. If no match fits the image, the
  reader can recalibrate the scores and correct for contrast across the
  band. It then ranks changes using pairs of plausible glyphs that differ by
  the same bits. The last ranking estimates light spread from nearby tiles.
  It tries alternatives earlier on weak tiles surrounded by the same colour.
  It also checks for two nearly tied alternatives when the tiles on both
  sides are light. For combinations of four changes, the ranking determines
  which pairs the reader tries together. When three or four changes fit the
  remaining parity bits, the reader uses image scores to choose among up to
  32 matches per ranking. It checks all 33 parity bytes and the frame-bound
  CRC on one selected word. Only a complete, frame-matched pair skips the
  pilot search. The full read fits an
  affine correction, blur and light and dark levels to each band's eight
  pilots, then gives each data tile the polarity its level shows and the
  katakana whose template correlates best. The first check also accepts the
  previous and next frames to account for rolling shutter. If the pilot
  threshold fails even with 13 erasures, the reader fits a new threshold to
  visible polarity tiles and retries with 0, 7 or 13 erasures. If the glyph
  lane fails, a verified polarity lane selects the light or dark template
  scores for each tile. All 16 glyph scores contribute to a confidence estimate.
  If four erasure trials fail, the reader can retry on the central 8 × 8
  samples. At the strongest fitted blur it uses a 6 × 6 grid across the tile
  and templates that downweight light from neighbours. For weak bands it can
  reuse those samples to subtract light predicted by the four neighbours'
  verified polarities. All retries require the verified polarity frame's CRC-32C. `PetalScanSession` reads each band
  once per shown frame with its own back-off. After merging,
  the session skips optional reads as soon as the payload verifies. If no band
  reads a lane it can try turns immediately. After a successful band read,
  `PetalScanSession.captureBudgetMilliseconds` gives a 33.3 ms baseline for
  the total work. While tracking, the reader can use 90% of the shorter of
  the last two intervals. Three steady intervals can raise this to 95% of
  the shortest of the three minus the difference between the longest and
  shortest. Each interval counts for at most 200 ms and the budget stays
  capped at 180 ms. A pause over 500 ms or a repeated or reversed timestamp
  clears the estimate. When the budget rises, a turn read can use up to
  1.5 budgets if the previous capture skipped turns and two base reads
  plus the turn read fit two budgets. The session measures work
  on a monotonic clock. `init(limits:workCost:)` accepts model costs instead.
  `PetalScanStats.spareTurns` counts actual turn attempts after band success.
  `PetalScanOutcome.kana` and
  `PetalScanStats.kanaTries`/`kanaLanes` report the reads, and
  `PetalKana.observeBand(_:frame:band:)` exposes every tile's decision.
- When a thumb, a glare or the edge of the frame hides one corner blossom,
  three blossoms that form a corner still locate the code: the fourth corner is
  inferred, refined against the dotted rings and reported as
  `PetalDecodedFrame.inferredCorner` (0 top-left, 1 top-right, 2 bottom-right,
  3 bottom-left of the upright code). After a frame decodes, the session reads
  the next frames with `PetalDecoder.track(_:previous:)`, which follows the
  blossoms from the last pose (at most 500 ms old) instead of searching the
  whole image; `PetalScanStats.tracked` and `.inferred` count both.
- `PetalRenderer` is the pixel-exact reference software renderer of the card
  (`PetalRenderer.cardHeightPixels(_:)` tall for a given width).
  For widths of 256–438 px it samples the katakana bands on an 8 × 8 grid
  per pixel while keeping the requested supersampling for the square.
  `PetalDrawList` describes a frame for vector backends (finders, the faint
  `天`, lit petals as notched ellipses along their turned axes, lit dots, and
  the katakana tiles with their glyph strokes, `kanaGlyphStrokes(_:)`) and
  `PetalCoreGraphicsRenderer` / `PetalFrameView` / `PetalStreamView`
  (`IrohaSwiftTransferUI`) draw the portrait card with CoreGraphics and
  SwiftUI, antialiased and with every petal's notch, which tells the turn
  reader a petal from one turned by half a turn.
- `PetalCameraAnalyzer` (`IrohaSwiftMobileTransports`) is an
  `AVCaptureVideoDataOutput` delegate that reads the Y plane of bi-planar YUV
  frames (or converts BGRA), reports `PetalScanOutcome` values through a
  callback and an `AsyncStream`, and stops after the payload completes.
  Scanner setup: use the 1280×720 session preset
  (`AVCaptureSession.Preset.hd1280x720`) where the device sustains about five
  decoded frames per second and fall back to 640×480 only when it cannot.
  The field lanes are harder to read at 480p; averaging repeated captures of a
  shown frame can recover them. The turn lanes need a camera that resolves the
  petals' shapes. Keep the whole card in view, so the bands are read too.
  Automatic exposure over-exposes a mostly black screen, so set
  the exposure target bias to about −1 EV
  (`AVCaptureDevice.setExposureTargetBias`) or lock the exposure once the code
  has been seen (`specs/petal_stream.md` section 8).

Run the Petal suites (codec, fixture conformance, golden captures, turn and
kana lanes, renderer, SwiftUI and camera glue) with:

```bash
swift test --package-path IrohaSwift --disable-automatic-resolution --filter Petal
```

### Push Devices

`ToriiClient.registerPushDevice` and `unregisterPushDevice` wrap `/v1/notify/devices`. Apps obtain their FCM/APNs token from the platform SDK, then submit the token with canonical request auth for the owning account:

```swift
let body = ToriiPushDeviceRequest(accountId: accountId,
                                  platform: "FCM",
                                  token: fcmToken,
                                  topics: ["activity"])
try await torii.registerPushDevice(body, canonicalAuth: auth)
try await torii.unregisterPushDevice(body, canonicalAuth: auth)
```

### Subscriptions

Subscription plans live on asset definitions and are billed by triggers. Use
`bill_for.period = previous_period` for arrears billing (charge on the first for
last month) or `next_period` for fixed-price plans billed in advance.

```swift
let plan: ToriiSubscriptionPlan = [
    "provider": .string("<provider_account_i105>"),
    "billing": .object([
        "cadence": .object([
            "kind": .string("monthly_calendar"),
            "detail": .object([
                "anchor_day": .number(1),
                "anchor_time_ms": .number(0)
            ])
        ]),
        "bill_for": .object([
            "period": .string("previous_period"),
            "value": .null
        ]),
        "retry_backoff_ms": .number(86_400_000),
        "max_failures": .number(3),
        "grace_ms": .number(604_800_000)
    ]),
    "pricing": .object([
        "kind": .string("usage"),
        "detail": .object([
            "unit_price": .string("0.024"),
            "unit_key": .string("compute_ms"),
            "asset_definition": .string("usd#pay")
        ])
    ])
]

```

Direct subscription mutation helpers are not exposed. Build the equivalent
subscription instructions locally, sign them with wallet key material, and
submit the resulting transaction through `submitTransaction` or
`/v1/pipeline/transactions`.

### Canonical request signing

Authenticated app-facing Torii endpoints require `X-Iroha-Account`,
`X-Iroha-Signature`, `X-Iroha-Timestamp-Ms`, and `X-Iroha-Nonce` headers.
Use `ToriiCanonicalRequest` to build them; it signs the canonical request plus
the freshness metadata and auto-generates timestamp/nonce values when you do not
pass them explicitly. I105 remains the account spelling in data and paths; the
builder emits that identity in `X-Iroha-Account` as portable lowercase ASCII
canonical-address hex (`0x…`). Exact canonical lowercase-ASCII account aliases
(`label@dataspace` or `label@domain.dataspace`) remain unchanged after a bounded
structural preflight. Torii remains authoritative for UTS-46, active-catalog
resolution, and controller verification. String-based signing headers derive
and bound Foundation's percent-encoded wire query; pure query canonicalizers
continue to consume already-wire query text. Canonical signing
reserves the `0x` prefix for canonical-address hex, and also rejects non-token
methods, fragments, and paths that are not exact root-relative percent-encoded
wire paths:

```swift
let url = URL(string: "https://torii.example/v1/accounts/<account_i105>/assets?limit=5")!
let headers = try ToriiCanonicalRequest.buildHeaders(
    method: "get",
    url: url,
    accountId: "<account_i105>",
    privateKey: Data(repeating: 7, count: 32),
    networkId: networkId
)
var request = URLRequest(url: url)
headers.forEach { key, value in
    request.setValue(value, forHTTPHeaderField: key)
}
```

Attachment upload/list/get/delete methods require
`ToriiCanonicalRequestAuth` in both async and completion-handler forms. They
sign the exact method, encoded path, body, and immutable genesis-derived
`NetworkId` from `ToriiLocalSigningContext`, then reject redirects and replay.
Identifier resolve/claim-receipt and RAM-LFE execute/receipt-verify methods use
the same required authentication contract; claim receipt additionally requires
the exact canonical I105 path account to equal `canonicalAuth.accountId`.

RAM-LFE owner requests send normalized input and a fresh 32-byte nonce to the
trusted resolver. Use an authenticated confidential channel. The resolver sees the
input and returns an opaque HKDF-SHA3-512 PRF result and signed execution receipt.
Encrypted evaluation remains unavailable. The BFV profiles are codec diagnostics
only and cannot pass production receipt verification.

Pin an active policy independently before calling
`verifyExecutionResolverAttestation(using:)` or
`verifyResolverAttestation(using:intendedNetworkId:)`. Both require ML-DSA-87.
The signed message is the UTF-8 domain (`iroha.ram_lfe.execution.v1` or
`iroha.identifier.resolution.v1`), a zero byte and the complete bare Compact V1
Norito payload. Verification uses pure ML-DSA with an empty context. The identifier
helper also requires the independently selected network. A valid resolver signature
does not authenticate the separate opening authority, phone canonicality authority
or ledger admission. Verify those independently. The phone attestor must have a
different ML-DSA-87 key from both the resolver and the opener.

### Sora VPN native lease flow

`ToriiClient` exposes the quote-first Sora VPN flow used by native XOR lease
escrow. Request a signed quote, submit the returned `OpenVpnLeaseEscrow`
transaction with the wallet, then create the VPN session with the committed
payment transaction hash and the same metering public key:

```swift
let auth = ToriiCanonicalRequestAuth(
    accountId: "<account_i105>",
    privateKey: Data(repeating: 7, count: 32)
)
let quote = try await torii.createVpnQuote(
    ToriiVpnQuoteCreateRequest(meteringPublicKeyHex: meteringPublicKeyHex),
    canonicalAuth: auth
)
// Submit quote.openLeaseInstruction as a signed transaction, then pass its hash:
let session = try await torii.createVpnSession(
    ToriiVpnSessionCreateRequest(
        quoteId: quote.quoteId,
        paymentTransactionHash: paymentHash,
        meteringPublicKeyHex: meteringPublicKeyHex
    ),
    canonicalAuth: auth
)
```

Relay operators submit cumulative receipt/voucher evidence with
`submitVpnReceipt`; the response's optional `settleLeaseInstruction` carries
`SettleVpnLease` when a settlement transaction must be signed and submitted, so
the operator receives only earned XOR and the customer gets the refundable balance.
The submission status is exactly `settlement_pending` until that instruction
commits; only a receipt read from committed WSV state uses `settled`. Exact
`disconnected`, `expired`, and `replaced` lifecycle statuses remain valid.

> **Account selectors:** Account-scoped collections (`ToriiClient.accountAssets(of:)` and `accountTransactions(of:)`) accept canonical I105 account ids or on-chain account aliases (`name@dataspace` / `name@domain.dataspace`). Torii resolves aliases to canonical account ids before serving the response. `accounts.get(_:)` requires the canonical I105 id.

### UAID portfolio and Space Directory

`getUaidPortfolio`, `getUaidBindings`, and `uaidManifests(of:)` accept only the
canonical `uaid:<64 lowercase hex>` literal with its low bit set. Portfolio and
binding responses require the exact current field sets, canonical I105 accounts,
and full asset ids bound to their returned definition, account, and dataspace;
nullable labels and aliases are preserved exactly and are never trimmed.
Manifest queries use `ToriiListQuery` filters (`dataspace_id`, `status`), cursor
pages and optional exact totals. Responses require `items` and `next_cursor`;
manifest rows retain lifecycle-derived status and lowercase hashes. The
embedded `ToriiUaidAssetPermissionManifest` is numeric V1, requires `issued_ms`,
`activation_epoch`, and `entries`, and rejects null for fields whose canonical
JSON representation is omission.

### Detached asset transfers

Use the SDK-owned two-phase `/v1/assets/transfer` flow for online payments. It
prepares exactly one numeric transfer, requires an explicit balance scope and
short creation/TTL window, and never accepts a private key, nonce, arbitrary
metadata, aliases, or legacy field spellings.

```swift
let request = ToriiAssetTransferRequest(
    authority: authority,
    assetDefinitionId: assetDefinitionId,
    assetBalanceScope: "dataspace:10", // or exactly "global"
    amount: "750",
    destination: destination,
    memo: "invoice 42",
    feePayment: .authority(chargeLimits: [], gasLimit: nil),
    creationTimeMs: torii.recommendedCreationTimeMs(),
    transactionTtlMs: 120_000
)
let draft = try await torii.prepareDetachedAssetTransfer(request)

// SigningKey keeps signing local. The public-key/signature overload is also
// available for Keychain or hardware-backed signers.
let submitted = try await torii.submitDetachedAssetTransfer(
    draft,
    signingKey: signingKey
)
let finality = try await torii.waitForDetachedAssetTransferFinality(
    draft,
    submittedResponse: submitted
)
```

Preparation fails closed unless ABI-34 native inspection proves the versioned
scaffold has the exact authority, network identity, protocol receipt chain, definition, source scope, amount,
destination, memo, typed fee payer, creation time, TTL, and no extra metadata.
The prepare route obtains the canonical fee quote and replaces only the charge
maxima before returning the scaffold. To select sponsorship, pass
`.sponsor(programId:programRevision:chargeLimits:gasLimit:)` with one exact
`FeeSponsorProgramId` and non-zero immutable revision; there is no account-only
sponsor selector or authority fallback.
Submission locally verifies Ed25519 authority/signature binding, uses native
finalization, and requires Torii's final transaction and entrypoint hashes to
match. `IrohaSDK` forwards the same prepare, submit, and finality methods.

For crash recovery, persist the evidence from `finalizeDetachedAssetTransfer`
before calling `submitFinalizedDetachedAssetTransfer`. If the response is lost
or ambiguous, pass that same evidence to `recoverDetachedAssetTransferSubmission`
on the original network. Recovery checks the exact global hash and can replay
only the saved signed request. The entire clock confidence interval must fit
the five-minute creation age and thirty-second future skew limits and end
before expiry. Otherwise recovery polls without posting. It reports expiry
only after a fresh global lookup confirms absence beyond that interval.

Detached transfers and clock reads require a direct response from the requested
URL. A success carrying a rejection code cannot confirm a transfer or supply
the clock for a replay. The client accepts a healthy `application/json` sample
of at most 64 KiB from `/v1/time/now` and ignores that endpoint's HTTP `Date`
header. Keep the evidence across timeouts, cancellations and lookup failures.

For a locally assembled transaction, give `quoteFees` or `quoteAndApplyFees`
the witness you will attach when signing. For example, for Ed25519 use the
transaction key even if a separate off-chain key authenticates the HTTP request.

```swift
let result = try await torii.quoteAndApplyFees(
    unsignedPayload: unsigned,
    authorityWitness: .single(algorithm: .ed25519, publicKey: transactionKey.publicKey),
    canonicalAuth: auth
)
```

For multisig, pass `AuthorityWitness(policy: spec.policy)`. The SDK checks that
the witness commits to `unsigned["authority"]` before dispatch. The quote body
contains `payload` and `authority_witness` as separate fields. Sign `result.payload`
unchanged. The Ed25519 convenience method `InstructionTransactionV1.quotedPayload`
also takes a separate `transactionKey: Keypair` to sign its local drafts.
`quoteFees` and
`getFeeSponsorProgram` expose the underlying account-signed
`/v1/fees/quote` and exact program lookup routes. Transaction metadata named
`fee_sponsor`, `gas_asset_id`, or `gas_limit` is retired and rejected.
The unsigned payload must carry the closed transaction domain as
`"domain": {"kind":"network","value":"hash:<64 uppercase hex>#<CRC16>"}`;
the retired `chain`, `chainId`, and `chain_id` keys and the genesis marker are rejected.

For the native retail payment policy, hash the customer's exact ordered
payment intent and inspect the complete assessment marker before signing:

```swift
let intent = RetailFeeQuoteRequestV1(
    accountId: accountId,
    assetDefinitionId: feeAssetDefinitionId,
    transfers: [RetailFeePaymentLegV1(destinationAccountId: recipient, amountMinorUnits: 100)]
)
let intentHash = try intent.intentHash()
let assessment = try RetailFeeAssessmentV1.decodeMarker(assessmentMarker)
guard assessment.intentHash == intentHash.map { String(format: "%02X", $0) }.joined() else {
    throw RetailFeeNativeError.invalidNativeOutput
}
let canonicalMarker = try assessment.marker()
```

The three ABI-34 retail fee operations use native typed Norito and reject
noncanonical markers. Local decoding does not verify that an assessment is
current or authorized. Signed read and verified finality remain required before
payment approval; admission checks the assessment against ledger state.

### Kotodama contract manifests

`ToriiClient.fetchContractManifest(artifactId:canonicalAuth:)` reads
`/v1/contracts/artifacts/{dataspace_id}/{hash}` with canonical account authentication and verifies the configured network and exact artifact identity before returning a strict `ToriiContractManifestRecord`. The model preserves
the `seiyaku`/`誓約` identity, the branded `kotoage`/`言挙げ`, `hajimari`/`始まり`, and
`kaizen`/`改善` lifecycle surface, exact flat-preorder argument and return schemas, bounded
access hints, triggers, state and error declarations, `kotoba`, and provenance. Unknown
fields, mismatched convenience hashes, English lifecycle aliases, and callbacks that bypass
a declared `kotoage` entrypoint are rejected during decoding. V1 type schemas use one flat
preorder node tape: a `List` node carries only `capacity`, and its element subtree follows it
immediately. The decoder rejects the retired nested `element` field, incomplete or overlong
tapes, and forged `AccountView`, `AssetView`, `AssetDefinitionView`, `DomainView`, `NftView`,
or `QueryPage<View>` shapes.

Contract alias and state reads are also SDK-owned. Use
`resolveContractAlias(_:)` for `/v1/contracts/aliases/resolve` and construct a
throwing `ToriiContractStateQuery` with one typed target (`.address` or
`.alias`) and one typed selector (`.path`, `.paths`, or `.prefix`) before calling
`queryContractState(_:)`. Responses reject unknown fields, duplicate JSON keys,
non-canonical base64, selector/target substitution, invalid pagination, and the
retired per-entry `decode_error` shape. A Torii JSON decode failure is instead a
top-level `ToriiClientError.api` carrying Torii's stable error envelope.

Both phases of a detached contract call require a response from the requested
URL. An HTTP success carrying a rejection code cannot confirm the call.

Wallets must use the two-step detached call flow when the signing key is held by
the client. Build the invocation from a trusted contract artifact and argument
schema, and commit to the exact final metadata before asking Torii for signing
bytes. That metadata is the caller's own entries plus the consensus-bound call
keys Torii adds (`contract_address`, `contract_code_hash`, `contract_alias` when
targeting an alias, `contract_entrypoint`, and `contract_payload` when the
entrypoint takes arguments); Torii adds no `contract_module` or
`contract_event_*` entries, so a draft intent claiming them is rejected:

```swift
let intent = try ToriiContractCallDraftIntent(
    invocation: trustedInvocation,       // resolved address, code hash, entrypoint, argument record
    metadata: exactMergedMetadata
)
let draft = try await torii.prepareDetachedContractCall(
    ToriiContractCallRequest(
        authority: authority,
        contractAlias: "bisp::hbl.sbp",
        entrypoint: "spend_to_merchant",
        payload: .object(["amount": .string("750")]),
        metadata: callerMetadata,
        draftIntent: intent,
        creationTimeMs: creationTimeMs,
        transactionTtlMs: 120_000,
        feePayment: .authority(chargeLimits: [], gasLimit: 500_000)
    )
)
let signature = try signAfterUserPresence(draft.signingMessage)
let response = try await torii.submitDetachedContractCall(
    draft,
    publicKeyHex: publicKeyHex,
    signatureB64: signature.base64EncodedString()
)
let finality = try await torii.waitForDetachedContractCallFinality(
    draft,
    submittedResponse: response
)
```

`ToriiContractCallDraft` retains the normalized request and all resolved
contract, ABI, entrypoint, argument-record, metadata, gas, sponsor, payload,
time, and TTL bindings. Unsigned preparation fails closed without the independent
`ToriiContractCallDraftIntent`; response fields are never accepted as their own
proof of intent. The payload has exactly nine canonical fields; retired admission
fields and extra binary slots are rejected even with a matching recomputed payload
hash. Detached finalization preserves those exact verified payload bytes.
Submit accepts only the public key and detached signature; it fails closed unless the
returned receipt and queued pipeline status match the draft exactly.
`waitForDetachedContractCallFinality` then uses the canonical `scope=global`
pipeline lookup and returns only an applied, globally scoped, state-resolved
status with a positive block height.

Typed multisig writes use a required nonzero 32-byte `proposalNonce`, encoded as
64 lowercase hexadecimal digits. Persist it before the first request and retain
it across retries. `MultisigOccurrence.derive` calls the native owner to derive
`proposalId` from the network, original concrete account and nonce. A new payment
with identical contents uses a new nonce; its `instructionsHash` can remain the same.
Approvals require both the exact occurrence ID and the reviewed content hash.

For proposals and unsigned approvals, supply a `ToriiMultisigUnsignedTransactionIntent` containing
the configured network, independently resolved account, occurrence ID, content
hash, complete executable and exact metadata. Swift exposes signing bytes only
when they match that intent and the client's local signing network. Alias-based
preparation requires the caller to pin the resolved account in this independent
intent. Submitted proposal responses also bind their occurrence and content hash
to this intent. Proposal resolution accepts an occurrence ID and checks the returned ID.

### Explorer instruction history

Torii explorer endpoints expose instruction-level data, including transfer details.
Use `getExplorerTransfers` to fetch a page and derive transfer records:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    let transfers = try await torii.getExplorerTransfers(
        query: ToriiListQuery(limit: 50),
        matchingAccount: "<account_i105>",
        assetDefinitionId: "<base58-asset-definition-id>"
    )
    for record in transfers {
        switch record.details {
        case .asset(let asset):
            print("transfer:", asset.amount,
                  asset.assetDefinitionId ?? "unknown asset",
                  "from:", asset.senderAccountId ?? "unknown",
                  "to:", asset.destinationAccountId)
        case .assetBatch(let entries):
            for entry in entries {
                print("batch transfer:", entry.amount,
                      entry.assetDefinitionId,
                      "from:", entry.senderAccountId,
                      "to:", entry.receiverAccountId)
            }
        }
    }
}
```

Explorer collections use `ToriiListQuery` and `ToriiPage`, with `items` and an explicit
`nextCursor`. Read `explorerInstructions`, `explorerTransactions`, `explorerRwas`,
`explorerAccounts`, `explorerDomains`, `explorerAssetDefinitions`, `explorerAssets`,
`explorerNfts`, `explorerBlocks`, `explorerLatestTransactions`, and
`explorerLatestInstructions` through `.page(query)`, `.pages(query)`, or `.items(query)`.
They use fixed bounded order and reject `sort`, `includeTotal`, and `aggregate`. Cursors
are opaque; empty pages may still have a continuation. The shared iterator follows them
and rejects repeated cursors. The `IrohaSDK.collections` accessor exposes the same API.

Explorer list/detail/stream calls and contract activity/event reads are public-dataspace requests
when the client has no `canonicalRequestAuth`. If the client was initialized with a default
canonical request signer, the SDK signs the exact requests automatically so Torii can add
restricted dataspaces visible to that account. Invalid or partial authentication fails at Torii;
it never falls back to anonymous visibility.

If you prefer a flattened, UI-ready shape, ask for transfer summaries:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    let summaries = try await torii.getExplorerTransferSummaries(
        query: ToriiListQuery(limit: 50),
        matchingAccount: "<account_i105>"
    )
    for summary in summaries {
        print(summary.direction, summary.amount, summary.assetDefinitionId)
    }
}
```

For batch transfers, `transferIndex` tracks the entry position within the instruction payload.
Convenience flags `isIncoming`, `isOutgoing`, and `isSelfTransfer` help with UI direction labels.
If you need to recompute direction for another account or show counterparties, use
`direction(relativeTo:)` and `counterpartyAccountId(relativeTo:)`. Direction helpers also accept
`isIncoming(relativeTo:)`, `isOutgoing(relativeTo:)`, and `isSelfTransfer(relativeTo:)`.
Use `signedAmount(relativeTo:)` when you need a simple +/‑ string for UI totals.
Summaries conform to `Identifiable`, using `transactionHash|instructionIndex|transferIndex` as the
stable identifier.
Use `matchingAccount` or `assetDefinitionId` to filter transfer records and summaries.

For a one-shot transaction history helper, use `getTransactionHistory` (alias of
`getAccountTransferHistory`):

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    let history = try await torii.getTransactionHistory(accountId: "<account_i105>",
                                                        limit: 50)
    for item in history {
        print(item.isIncoming ? "in" : "out", item.amount, item.assetDefinitionId)
    }
}
```

You can also pass `assetDefinitionId` or `assetId` to narrow results. The `assetId` filter matches
the source internal asset balance-bucket literal (`<base58-asset-definition-id>#<canonical-i105-account-id>`) as reported by explorer
transfers.
Transaction-scoped helpers (`getExplorerTransactionTransferSummaries`,
`streamTransactionTransferSummaries`) accept the same filters.

To stream multiple pages, use `iterateAccountTransferHistory`:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    for try await item in torii.iterateAccountTransferHistory(accountId: "<account_i105>",
                                                              limit: 25) {
        print(item.direction, item.amount, item.assetDefinitionId)
    }
}
```

You can also list transaction summaries or fetch a transaction detail payload:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    let txPage = try await torii.explorerTransactions.page(ToriiListQuery(limit: 25))
    if let first = txPage.items.first {
        let detail = try await torii.getExplorerTransactionDetail(hashHex: first.hash)
        print("transaction status:", detail.status)
    }
}
```

To fetch a single instruction payload, use `getExplorerInstructionDetail` with the transaction hash
and instruction index.

If you need transfer details for a specific transaction, call
`getExplorerTransactionTransferSummaries(hashHex:matchingAccount:)`.
Use `streamTransactionTransferSummaries` or `transactionTransferSummariesPublisher` to keep
receiving live transfer updates for that transaction.

For RWA lots, use the dedicated explorer and chain-state helpers:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    let lots = try await torii.explorerRwas.page(ToriiListQuery(
        filter: (ToriiField("owned_by") == "<account_i105>")
            .and(ToriiField("domain") == "commodities"),
        limit: 25
    ))
    if let first = lots.items.first {
        let detail = try await torii.getExplorerRwaDetail(rwaId: first.id)
        print(detail.quantity, detail.heldQuantity, detail.primaryReference)
    }

    let lotsOnChain = try await torii.rwas.page(ToriiListQuery(limit: 10))
    print(lotsOnChain.items.map(\.id))
}
```

Chain-state RWA lots are a collection like any other (see "Collection queries").
Reads are public; when the client has `canonicalRequestAuth` (with an immutable
`ToriiLocalSigningContext` for the deployment's exact genesis `NetworkId`), the
SDK signs the final method, path and canonical body locally and dispatches once
without redirects, which adds the restricted dataspaces visible to that account.
Aliases as signers and precomputed canonical headers fail closed.

For local instruction composition, `RwaInstructionBuilders` and the matching
`IrohaSDK` convenience methods now cover the dedicated RWA instruction family.
The richer registration/merge/control-policy payloads stay as `NoritoJSON`
objects so callers can pass canonical Rust-side JSON shapes directly:

```swift
let newRwa = try NoritoJSON.fromJSONObject([
    "domain": "commodities",
    "quantity": "10.5",
    "spec": ["scale": 1],
    "primary_reference": "vault-cert-001",
    "metadata": ["origin": "AE"],
    "parents": [],
    "controls": ["freeze_enabled": true]
])
let registerRwa = try sdk.buildRegisterRwa(rwa: newRwa)
let transferRwa = try sdk.buildTransferRwa(
    sourceAccountId: "<source_i105>",
    rwaId: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef$commodities",
    quantity: "1.5",
    destinationAccountId: "<destination_i105>"
)

let metadata = try NoritoJSON(["serial": "vault-01"])
let setMetadata = SetMetadataRequest(
    networkId: networkId,
    authority: "<source_i105>",
    target: .rwa("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef$commodities"),
    key: "serial",
    value: metadata
)
```

To react to new blocks as they commit, subscribe to the explorer SSE streams:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    for try await instruction in torii.streamExplorerInstructions() {
        if let details = instruction.transferDetails() {
            print("transfer:", details)
        }
    }
}
```

Use `streamExplorerTransactions()` if you only need transaction summaries.
Combine users can call `explorerInstructionsPublisher` / `explorerTransactionsPublisher`.
For a UI-ready transfer feed, use `streamExplorerTransferSummaries(matchingAccount:)` or
`explorerTransferSummariesPublisher`.
Transfer stream helpers accept `matchingAccount`, `assetDefinitionId`, and `assetId` filters.
If you need history plus live updates in one stream, use `streamAccountTransferHistory`.
Combine users can call `accountTransferHistoryPublisher` for the same flow.

### Account addresses

```swift
let address = try AccountAddress.fromAccount(publicKey: signingKey.publicKey(), algorithm: "ed25519")
print(address.canonicalHex())          // 0x and 100 lowercase hex digits
print(address.toI105(networkPrefix: 753))
```

An account ID is 50 bytes: a header, a curve byte and the BLAKE2b-384 commitment to the
account's single key, multisig policy or protocol domain (`specs/account_id_commitment.md`).
`AccountAddress` wraps those bytes (`idBytes`); it holds no key or policy, so a signer's key
travels next to the account and is checked by commitment, never read out of the ID.
`fromAccount` admits the key through the native owner
(`connect_norito_account_public_key_admit_v1`) before committing to it, and
`MultisigPolicyBuilder.buildAccountAddress()` does the same for every member. Parsing,
rendering and the Norito form (the `Vec<u8>` of the 50 bytes,
`noritoAccountIdPayload(layout:)`) are pure Swift. Account addresses are domainless and accept
no domain label or selector; alias labels and routing context are managed separately.

### Payment requests in numeric QR codes

Use a plain I105 QR for sharing an address. For a payment request, give the
renderer the exact ASCII digits returned by `PaymentQRV1` and select numeric
mode at level M, starting at version 10 with a four-module quiet zone.
Preserve all zeroes when scanning. Supply both network values from the
wallet's trusted configuration. See the [payment QR format](../specs/payment_qr.md).

```swift
let digits = try PaymentQRV1.encode(
    networkId: networkId, chainDiscriminant: chainDiscriminant,
    accountId: recipientI105, amount: "12.5",
    assetDefinitionId: assetDefinitionId, description: "Coffee"
)
let request = try PaymentQRV1.decode(
    scannedDigits, expectedNetworkId: networkId, chainDiscriminant: chainDiscriminant
)
```

Supply at least one of the three payment fields. An amount requires a canonical
Base58 asset definition ID and exact positive Quantity text (`"12.5"` is valid,
`"12.50"` is refused). The description takes 1–128 UTF-8 bytes. The decoder
checks the genesis hash and renders the 50-byte recipient with the configured
I105 sentinel. A checksum detects accidental damage. Treat all scanned fields as
untrusted and confirm the recipient, asset and amount before signing separately.
Decoding never signs or submits a transaction.

### Pipeline submission defaults

`IrohaSDK` posts signed payloads to `/v1/pipeline/transactions` and polls
`/v1/pipeline/transactions/status` until the transaction reaches authoritative finality. The
helpers in `TxBuilder` (for example `submitAndWait(transfer:keypair:)`) wrap the same
flow. No additional configuration is required when targeting Torii builds that ship the
pipeline surface. The primary binary submitter rejects noncanonical or non-V1 signed wires before
network access. Its HTTP `202` acknowledgment must include both `x-iroha-entrypoint-hash` and
`x-iroha-signed-transaction-hash` matching the lowercase transaction hash computed from the
signed payload. Before submitting a saved `SignedTransactionEnvelope`, the SDK verifies
that its polling hash matches the signed bytes. The JSON submission method checks
agreement between the headers and any receipt.
Fee quotes, sponsor program lookups, submissions and pipeline status reads
require the response URL to match the request and reject a successful HTTP status carrying
`x-iroha-reject-code`. This also applies to sessions using a custom URL protocol.

When using a custom `ToriiTransactionSubmitting`, `IrohaSDK.submit` accepts
a minimal acknowledgement or a receipt with both hashes matching the signed
envelope. If either hash is missing or mismatched, reconcile the envelope
hash before deciding how to proceed. Cancellation before or during generation
of the idempotency key prevents dispatch.

Status polling treats HTTP `404` as pending only when Torii returns
`pipeline_transaction_status_not_found` and the requested hash and global scope in
`details.pipeline_transaction_status_not_found`. If present, `x-iroha-reject-code`
must contain that same code exactly once. Other `404` responses throw and cannot
trigger a detached transfer replay.
Pipeline submissions include an `Idempotency-Key` header derived from the transaction
hash. This deduplication hint does not authorize replay after an ambiguous outcome;
reconcile the exact hash first. Override `sdk.pipelineSubmitOptions.idempotencyKeyFactory`
or set it to `nil` when integrating with custom gateways.

### Metadata & governance helpers

`TxBuilder` includes Norito-backed builders for metadata edits and governance actions.
Use the new `NoritoJSON` helper to encode values deterministically before signing:

```swift
let metadata = try NoritoJSON(["region": "eu-west", "tier": 2])
let setMetadata = try SetMetadataRequest(networkId: networkId,
                                         authority: accountId,
                                         target: .account(accountId),
                                         key: "profile",
                                         value: metadata)
let envelope = try sdk.buildSetMetadata(request: setMetadata, signingKey: signingKey)
try await sdk.submit(envelope: envelope)
```

To observe the async flow directly:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    Task {
        let envelope = try sdk.buildSignedTransfer(transfer: transfer, keypair: kp)
        let status = try await sdk.submitAndWait(envelope: envelope) // POSTS + polls
        print("final state", status.state)
    }
}
```

If you need the immediate submission receipt without waiting for a terminal state,
call `torii.submitTransaction(data: envelope.norito)` directly. An empty acknowledgment
returns `nil`. For JSON and NoritoBridge receipts, Swift validates the checksummed
`hash:…#…` literals against the acknowledgment headers and exposes the hashes as
lowercase hex. For this signed submission, `receipt.hash` (the entrypoint hash) and
`receipt.payload.signedTransactionHash` both match `envelope.hashHex`. Use
`receipt.hash` or `envelope.hashHex` with `torii.getTransactionStatus(hashHex:)`.
The SDK requires a canonical signer multihash and a nonzero signature encoded as
uppercase hexadecimal bytes. These format checks do not authenticate the signer.

`submitTransaction` validates the transaction submit schema from `/v1/node/capabilities`
(`data_model_version` + `signed_transaction_schema_hash_hex`) and throws
`ToriiClientError.dataModelMismatch` or
`ToriiClientError.transactionSchemaMismatch` if the node was built from a mismatched release.

`ToriiClient.getMetrics()` requests JSON and requires `Content-Type: application/json`.
Pass `asText: true` to request the text/Prometheus variant.

Swift concurrency wrappers are available on iOS 15/macOS 12 and newer:

```swift
if #available(iOS 15, macOS 12, *) {
    Task {
        let balances = try await torii.accountAssets(of: accountId).page()
        print("balances:", balances.items)

        let status = try await sdk.submitAndWait(transfer: transfer, keypair: kp)
        print("final status", status.status.kind)

        let timeSnapshot = try await sdk.getTimeNow()
        print("network time", timeSnapshot.now)
    }
}
```

### Pipeline status polling

`IrohaSDK` exposes `submitAndWait` helpers (envelope + transfer/mint/burn variants) that
POST to `/v1/pipeline/transactions` and poll `/v1/pipeline/transactions/status` until a
canonical `Applied` status or a failure (`Rejected`/`Expired`) is observed. `Approved` and
`Committed` remain progress states. Tune only polling timing via
`PipelineStatusPollOptions` or by setting `sdk.pipelinePollOptions`. A positive
`timeout` covers both status reads and the waits between them. Zero disables the
time limit. The SDK checks polling options and REST availability before submitting.

```swift
var options = PipelineStatusPollOptions()
options.pollInterval = 0.25 // seconds between polls
options.timeout = 20        // abort if no status within 20 seconds

if #available(iOS 15, macOS 12, *) {
    let status = try await sdk.submitAndWait(envelope: envelope, pollOptions: options)
    print("hash", status.hash, "status", status.status.kind)
}
```

The public status response is deliberately metadata-only: an exact canonical typed
transaction hash matching `^[0-9a-f]{63}[13579bdf]$`,
closed status kind, optional committed height, read scope, and resolution source. The
decoder rejects unknown status kinds and retired rejection, diagnostic, trigger, or batch
fields. Status lookups request `scope=global` and require the same scope and hash
in the response. Detailed committed-transaction data requires an involved account or operator to
submit a canonical signed `FindTransactions` query; Swift does not expose that method until
its generated signed-query surface is available.

Completion-based variants return a `Task<Void, Never>` so callers can cancel outstanding
polls. The finality policy is not configurable: only a global, state-resolved `Applied`
observation with a positive block height proves execution. State-resolved failures bubble
up as `PipelineStatusError.failure` (`Rejected`/`Expired`), while queue/cache hints remain
pending even when they carry a terminal kind. Other non-final observations eventually yield
`PipelineStatusError.timeout` when no terminal status arrives in time.
`ToriiPipelineTransactionStatus.isTerminal`, `isApplied`, and `isRejected` all require
global scope and State resolution. For local submission observations, inspect
`state` to see the reported kind and poll the transaction hash for finality.
Failure errors expose the status kind but never public rejection or execution details.

Need to monitor a transaction initiated elsewhere? Use the dedicated helper:

```swift
if #available(iOS 15, macOS 12, *) {
    do {
        let status = try await sdk.pollPipelineStatus(hashHex: String(repeating: "b", count: 64))
        print(status.status.kind)
    } catch {
        print("pipeline error:", error)
    }
}
```

### Recovering a signed transaction after a timeout

Persist the transaction hash and network with the payment intent **before** dispatch.
Call `submitAndReconcile` once for that intent. The SDK polls the original hash after
a valid acknowledgement, a POST timeout, a lost connection, or HTTP 408 or 504.
These interruptions and offline errors during status reads consume attempts from
one polling budget. The deadline starts after the submission attempt. A failure
during the node compatibility check throws before submission or polling.

```swift
let options = PipelineStatusPollOptions(pollInterval: 1, timeout: 20, maxAttempts: 10)
let outcome = try await sdk.submitAndReconcile(envelope: envelope, pollOptions: options)
switch outcome {
case .applied(let status):
    print("Applied", status.hash)
case .failed(let status):
    print(status.status.kind, status.hash) // Rejected or Expired in global state
case .unresolved(let hash, let attempts):
    print("Still awaiting confirmation", hash, attempts)
}
```

After a restart, cancellation or unresolved result, restore the original network
and use only the saved hash. This call never signs or submits a transaction.

```swift
let outcomeAfterRestart = try await sdk.reconcileTransaction(hashHex: savedHash, pollOptions: options)
```

Keep the record until a definitive result is available. A missing status or a
cache hint does not prove that a payment failed. Cancellation, invalid receipts,
mismatched hashes and other validation errors still throw. An error after dispatch
is not permission to submit again. Existing `submitAndWait` behavior is unchanged.

### Recovering a Nexus transfer

Nexus transfer drafts use the current Unix time in milliseconds when
`creationTimeMs` is omitted and a 100,000 ms lifetime when `ttlMs` is omitted.
Both values appear in `draft.input` and the signing payload. Rebuilding from
`draft.input` preserves the timestamp and reproduces the signing bytes.
An explicit lifetime or nonce must be positive. The nonce may be absent.

After a failed `NexusAppClient.transferWithWallet` or `finalizeAndSubmit` call,
inspect `NexusAppError.submissionState`. A `.notSubmitted` failure precedes
the call to Torii. Both `.unknown(transactionHashHex:)` and
`.submitted(transactionHashHex:)` carry the local transaction hash. Use it
to check pipeline status before deciding whether to submit again.

A submitter error or a receipt with a missing or conflicting hash leaves the
outcome unknown. An ordinary receipt must bind both its entrypoint and signed
transaction hashes to the local envelope. A successful minimal acknowledgement
may omit the receipt. Once acknowledged, a cancelled status wait reports
`status_wait_aborted` and a timeout reports `status_wait_failed`. Both retain
`.submitted`. Task cancellation detected before dispatch still throws
`CancellationError`.

Custom `NexusToriiSubmitting` implementations must conform to `Sendable` and
should check cancellation before dispatching a queued POST. The client
forwards cancellation synchronously to the submitter. Cancellation while awaiting the
acknowledgement returns `submit_failed` with `.unknown`, even when final status
polling was disabled. The transport may still complete the POST. The client
ignores late replies and never submits a second time. The polling deadline
starts after acknowledgement. A timeout of zero leaves polling cancellable
without a deadline.

### Caller-managed transaction archive

A single-key signed transaction carries the signature, payload, empty
multisig option and [authority witness](../specs/account_id_commitment.md#52-transactions).
The witness encodes the algorithm and key of the payload authority. Detached
review rejects a missing or different witness. The signing prehash and
external transaction ID remain bound to the payload.

`FilePendingTransactionQueue` can persist signed envelopes for explicit application recovery,
but `IrohaSDK` never drains or submits that archive. Each submission makes at most one POST.
`submit` and `submitAndWait` surface redirects, transport failures, and 429/5xx responses
immediately. Only `submitAndReconcile` automatically checks the original hash after the
interruptions described above. After an ambiguous outcome, use `reconcileTransaction`
with the saved hash before deciding whether to submit another transaction.

```swift
let archiveURL = FileManager.default
    .urls(for: .documentDirectory, in: .userDomainMask)[0]
    .appendingPathComponent("pending.queue")
let archive = try FilePendingTransactionQueue(fileURL: archiveURL)
try archive.enqueue(envelope)
```

`FilePendingTransactionQueue` stores base64-encoded `SignedTransactionEnvelope` blobs, so
operators can archive or inspect them later. Archiving does not authorize automatic replay;
the application owns reconciliation and any later explicit submission.

### Native payment workflow

`NativePaymentSession` uses the authenticated ABI-34 bridge. Supply
independently pinned signed genesis, a runtime software signing key and a separate
32-byte finality key. Keep that finality key outside configuration and journals.
Recovery requires the same key, journal and checkpoint directories, intent and
fee terms. Swift does not guarantee erasure of managed secret copies.

```swift
let session = try NativePaymentSession(
    configuration: configuration, signedGenesis: genesis, pins: trustedPins,
    softwareKey: signingKey, finalityKey: checkpointKey, workQueue: paymentQueue)
defer { try? session.close() }
let payment = try session.payment(intent: intent, fees: fees)
defer { try? payment.close() }
let outcome = try await payment.submit(options: NativePaymentRunOptions())
defer { try? outcome.close() }
if let receipt = try outcome.receipt() {
    defer { try? receipt.close() }
    let credit = try inbox.credit(receipt, customer: customer, destinationAsset: destination)
}
```

Pass the complete SettleAtomic intent and fee policy as `NoritoJSON`. Use a
background queue for blocking native waits. Cancellation signals observation
and awaits accepted work. `resume` keeps the existing transaction identity and
`recover` only observes it. Only `submit` with `retryRejectedStep` can authorize
a replacement after authenticated rejection. Each submit can sign at most
one new transaction. The payment retains up to eight transaction identities
including the original. The allocation budget covers
bridge input snapshots and retained output bytes. The in-memory verifier window
is independent of the three encrypted checkpoints for each payment.

`NativePaymentReceiver` verifies consecutive proofs and execution evidence
against independent pins and expected terms. `NativePaymentInbox` accepts only
an opaque verified receipt for credit. Deliver `pendingNotification` before
calling `acknowledge`. For a full return, pass the original receipt, an unsigned
decimal expiry and explicit fees to `session.fullReturn`. Obtain the verified
link through `outcome.linkedReturn()` or `NativePaymentVerifiedReturn.verify`.
The original settlement remains successful.

### Native privacy bridge

The four Goldilocks STARK/FRI protocols bind
`PrivacyProofSystemIdV1.starkFriSha3_384Goldilocks` and
`PrivacyEngineIdV1.nativeGoldilocksSha3_384StarkFri`, each at Norito tag 0.
These identities correspond to the native canonical labels
`stark-fri-sha3-384-goldilocks-v1` and
`native-goldilocks-sha3-384-stark-fri-v1`: SHA3-384 owns the outer byte suite.

`PrivacyNativeBridge` is selector-free.
`compiledProfileCatalogV1()` returns this binary's canonical typed
`PrivacyCompiledProfileCatalogV1` Norito archive, while `protocolsV1` exposes
the closed `PrivacyProtocolIdV1` enum in exact wire order. The local catalog
contains no governance or readiness state. Call
`ToriiClient.getPrivacyExact12CapabilityManifestV1(canonicalAuth:)` over HTTPS
to fetch the exact canonical committed manifest; redirects, JSON, compressed
representations, missing canonical request authentication, and a missing or
stale native bridge fail closed. The signed fetch bypasses local cached responses
and sends `Cache-Control: no-cache, no-store` for current committed state.
`PrivacyExact12CapabilityAdmissionV1` issues
an opaque per-protocol token only when the committed row is available and
byte-identical to the native-validated compiled catalog. The generic
transaction-frame initializer rejects both privacy submission wires, and the admitted
factory revalidates the native catalog, manifest, consensus action ceiling, and
protocol-specific request or envelope profile tuple at construction and final encoding.
The client must supply `localSigningContext.networkId`: the authenticated origin,
the capability manifest's top-level raw32 `network_id`, the opaque token and every
retained statement must match that exact network. The manifest digest binds this
network field together with committed height, policy and protocol rows.
Final batch encoding also compares the token and statement against the batch's
exact `networkId`; an admission from another network cannot be reused. Managed
fixture projection and standalone native validation do not mint network authority.

The bridge ABI requires exactly seven privacy C exports, including
`iroha_privacy_validate_exact12_capability_manifest_v1` and
`iroha_privacy_validate_exact12_submit_proof_construction_v1`. Swift passes the exact
Torii archive to the canonical Rust validator before projecting its fields.
Rust checks the canonical manifest, compiled profiles, and committed resource policies.
Swift compares each row against the actual native catalog; a mismatch is retained
on that row and blocks only admission for that selected protocol. Each protocol is
`available` only when its canonical implementation is supported; ordinary
committed policy selects effective limits. Unrelated protocols and documentary release or
deployment evidence do not gate it. X509 currently reports
`joint-security-reduction-incomplete` and remains unavailable. Every authority-bearing
path compares the selected tuple against the native local catalog and the exact
expected network. Managed decoding grants no network or proof authority; a bridge
without the manifest validator is unavailable. This first-release wire has no
qualification field or fallback decoder for the retired layout. Runtime availability
does not claim engineering release, platform or network qualification.
`exact12FixtureBundleV1()` returns byte-complete Rust-derived statements,
envelopes, submit instructions, transaction intents, unsigned payloads, signed
transactions, and transaction hashes for all twelve rows;
`validateExact12FixtureBundleV1(_:)`
accepts only the canonical bundle and enforces a 2 MiB input ceiling. ABI 34
availability requires both compiled-catalog symbols, both exact-12 fixture symbols,
the capability-manifest and construction validators, the zeroizing-free symbol,
and successful typed probes. Generic
request/build/verify dispatch and free-form selectors are absent; proofs use
protocol-specific typed APIs.

`PrivacyExact12FixtureCodecV1` is the native-independent counterpart for the
Rust-derived bundle in
`fixtures/privacy/exact12_typed_fixture_bundle_v1.norito.b64`. It exposes typed
outer rows and strictly decodes or encodes the canonical compact-length Norito
archive without loading `NoritoBridge`. The codec enforces the closed protocol
order, exact submit route, byte and allocation ceilings, canonical STANDARD
Base64, schema-specific frame padding, statement/envelope/proof discriminants,
instruction and transaction bindings, signed-payload identity, and the pipeline
transaction hash. Use `requireCanonicalArchive(_:expectedCanonicalArchive:)`
with the independently supplied Rust fixture to close the BLAKE3-derived
statement and transaction-intent bindings; Swift does not substitute a
different digest algorithm for those fields.

The enum contains exactly twelve IDs: `zk-ace-pq-authorization-v1`,
`anonymous-pgc-k-out-of-n-v1`, `verange-transparent-range-v1`,
`iroha-zk-ams-v1`, `vega-existing-credential-zk-v1`,
`iroha-zk-x509-stark-p256-v1`,
`iroha-jindo-polynomial-commitment-v1`,
`iroha-bootle-lantern-anoncred-v1`, `orchard-halo2-actions-v1`,
`monero-fcmp-plus-plus-v1`, `iroha-ivm-private-note-stark-v1`, and
`pq-masp-stark-v1`. Exact initialization rejects aliases, retired IDs, case
changes, and whitespace normalization. Each identity exposes its exact
four-byte `noritoDiscriminant`, `canonicalTypedVariantLabel`,
`expectedProofSystem`, and `expectedEngine`; the proof-system and native-engine
tags remain distinct Swift types even where their current numeric ordinals
coincide. Unknown tags and legacy variant labels fail closed.
`ZkX509SigningPreparationV1.prepareOwnershipSigningV1(statementNorito:)` accepts
one canonical Norito `PrivacyStatementV1` archive carrying the X.509 variant.
The current native holder implementation returns its canonical `message` and
32-byte SHA-256 `digest` together. A P-256 message-signing API hashes `message`
exactly once; a prehash API signs `digest` directly. Keep the subject key in the
external signer and normalize its signature to low-s, fixed 64-byte `r || s`
before building a witness. This preparation neither authenticates current
State nor proves a credential, pairs a device, or establishes network readiness.
Missing native support and noncanonical or wrong-protocol input fail explicitly.

`PrivacyX509DirectTransactionV1.prepare` retains one direct, proof-free X509
request and its exact transaction fields. It derives the ordered intent and
ActionStatement from the canonical signed-attachment plan and exposes the
materialized statement for proving. `sign(rawProof:signingKey:)` revalidates the
original network admission, binds the exact raw Proof/ActionProof occurrence,
and signs with the matching single Ed25519 authority. It enforces the 9 MiB proof
and 10 MiB complete signed-transaction ceilings, including version and signature
framing. Oversize transport returns `transactionBounds`. The X509 execution wire
is `iroha.privacy.submit_zk_x509_certificate.v1`; the generic submit-proof wire
is refused for X509. This builder does not create contract or mixed-action
bindings. It does not establish proof validity, State freshness, or production
qualification; unavailable native or network admission still refuses construction.
The Exact12 X509 row carries its original ActionStatement frame in the intent
projection field; the other eleven protocols retain their existing projections.


The confidential-v2 Swift wallet helpers expose
`ConfidentialNoteOpening`, `ConfidentialNoteCommitment.deriveFromOpening`,
`ConfidentialNoteNullifier`, `ConfidentialOwnerTag`,
`ConfidentialNoteEncryption.encryptNote`,
`ConfidentialNoteDecryption.decryptNote`,
`ConfidentialNoteDecryption.decryptNoteWithOwnerTag`,
`LocalZkAssetMerklePathProvider`, and
`ToriiClient.getMerklePathForCommitment(asset:commitment:canonicalAuth:)`. Every note
decryption requires the configured exact `NetworkId` and derives the expected
owner tag from the supplied spend key; diversified notes must use the explicit
expected-owner-tag overload. Decrypted note plaintext rejects noncanonical
length varints before reconstructing the opening. Confidential note byte-vector
contents keep their raw bytes after the vector length. Proof witnesses remain
owned by each native engine. `ConfidentialProver` constructs local transfer,
full-redemption and private-change proofs through the shared Rust wallet owner;
there is no generic confidential witness archive. Direct verifier-record hashes use packed fixed
arrays, hashes inside `Option` or `Vec` use ConstVec element framing, and all
Iroha `Hash` values retain their marker bit. The verifier-record `status` field
uses the canonical four-byte `u32` enum discriminant. Swift
Merkle providers reject ambiguous local frontiers and Torii responses with
duplicate JSON keys, noncanonical integer
fields, non-lowercase fixed32 hex, depth/count drift, root drift,
direction-bit drift, or non-verifying paths before wallet code receives proof
material.

### Local confidential proofs

Create one `ConfidentialProver(networkId:assetDefinitionId:spendKey:)`, then call
`await proveTransfer(tree:inputs:outputs:)` or
`await proveUnshield(tree:inputs:publicAmount:change:)`. The native owner selects
the circuit and proving keys, checks conservation and membership, and verifies
the resulting proof locally. Supply one or two actual notes and either complete
commitments or one path per note in `ConfidentialTree`; an absent second input
requires no dummy note. Authenticate the network, canonical asset and expected
root before proving.

Securely retain each change opening before proving. Once its new leaf index and
root are authenticated, `change.asInput(leafIndex:)` supplies the native default
change diversifier, independently of the consumed notes' diversifiers.

Use integer literals for ordinary `ConfidentialAmount` values or its exact
decimal initializer for amounts up to `u128::MAX`. `ConfidentialProverError`
distinguishes invalid inputs, unavailable bridge, closed owner and native error
codes. Proving runs on a background queue. Call `close()` when finished: accepted
jobs finish with their own native ownership, even if their Swift task is cancelled.
Native key and witness owners clear their storage; Swift-managed `Data` copies
do not carry an erasure guarantee. A local artifact submits no transaction and
does not establish ledger or protocol activation authority.

With the current authenticated NoritoBridge artifact configured, run the
standalone public-API example with `swift run confidential-redemption-example`.
It uses secure random disposable keys and notes and makes no network request.
Its source is [ConfidentialRedemption.swift](Examples/ConfidentialRedemption/ConfidentialRedemption.swift).
The direct native consumer check is
`swift test --filter ConfidentialProverNativeTests`; unavailable native support
fails this check instead of skipping it.

### Confidential key derivation

Wallets derive the confidential key hierarchy locally:

```swift
let seed = Data(repeating: 0x42, count: 32)
let localKeyset = try ConfidentialKeyset.derive(from: seed)

if #available(iOS 15, macOS 12, *) {
    let sdkKeyset = try await sdk.deriveConfidentialKeyset(seedHex: localKeyset.spendKeyHex)
    assert(sdkKeyset == localKeyset)
}
```

`IrohaSDK.deriveConfidentialKeyset` is a local convenience wrapper around
`ConfidentialKeyset.derive`. No Torii request is made. Provide either
`seedHex` or `seedBase64`; inputs are trimmed automatically, all-zero spend keys are
rejected as inert material, and invalid encodings surface as
`ConfidentialKeyDerivationError`.

### Confidential encrypted payloads

Construct memo envelopes for confidential transfers:

```swift
let payload = try ConfidentialEncryptedPayload(
    ephemeralPublicKey: Data(ephemeralPublicKeyBytes),
    nonce: Data(nonceBytes),
    ciphertext: memoCiphertext
)

let noritoBytes = try payload.serializedPayload()      // bare Norito struct bytes
let envelope = try payload.noritoEnvelope()            // header + CRC64-XZ
```

Each initializer validates the X25519 public key length and rejects low-order
public keys, enforces the XChaCha20-Poly1305 nonce length (24 bytes), and
requires non-empty ciphertext. Use `ConfidentialEncryptedPayload.deserialize(from:)`
to parse existing Norito bytes and `asHexDictionary()` when logging or exporting
the fields.

### Confidential gas schedule

Operators can inspect the active confidential verification costs directly from Torii:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    if let schedule = try await sdk.getConfidentialGasSchedule() {
        print("proof base:", schedule.proofBase)
        print("per nullifier:", schedule.perNullifier)
    } else {
        print("node has not advertised confidential gas knobs yet")
    }
}
```

`getConfidentialGasSchedule()` wraps `GET /v1/configuration`, parsing the logger/network/
queue sections along with `confidential_gas` when present. When the node has not enabled
confidential proofs yet the helper simply returns `nil`, mirroring the Python/JS DTOs.

### Configuration snapshots

`getConfiguration()` returns the typed snapshot, including the active Norito-RPC transport policy:

```swift
if #available(iOS 15.0, macOS 12.0, *) {
    let snapshot = try await sdk.getConfiguration()
    if let noritoRpc = snapshot.transport?.noritoRpc {
        print("Norito-RPC stage:", noritoRpc.stage)
        print("mTLS required:", noritoRpc.requireMtls)
    }
}
```

Generic shield, shielded-transfer, and unshield instructions are not part of
the first-release SDK surface.

`ProofAttachment` emits registry-bound envelopes (`backend`, `proof_b64`, `vk_ref`, optional
`vk_commitment_hex`/`envelope_hash_hex`); embedded key bytes are not accepted by the Swift builder.
The complete canonical nested `ProofBox`, including compact field prefixes and
the fixed V1 vector count, is capped at 64 MiB. Call
`ProofAttachment.maximumProofByteCountV1(forBackend:)` to preflight a backend's
exact proof-vector ceiling without allocating proof storage.

### Multisig spec builder

Use `setThreshold(_:)` and `addMember(publicKey:weight:)` in place of
`setQuorum(_:)` and `addSignatory(accountId:weight:)`. Supply canonical public-key
multihashes for the signers. Each weight and the threshold are positive `UInt16`
values. The builder sorts members by algorithm name and key bytes, rejects
duplicates and checks that the total weight reaches the threshold.

```swift
let specPayload = try MultisigSpecBuilder()
    .setThreshold(3)
    .setTransactionTtl(milliseconds: 86_400_000)
    .addMember(publicKey: signerAMultihash, weight: 2)
    .addMember(publicKey: signerBMultihash, weight: 1)
    .build()
let specJSON = try specPayload.encodeJSON(prettyPrinted: true)
let multisigAccount = try specPayload.accountAddress().toI105(networkPrefix: networkPrefix)
```

Registration and `ToriiMultisigSpecResponse.spec` share `MultisigSpecPayload`.
Read `spec.policy.members` and `spec.policy.threshold`. The wire fields are
`policy` (version 1, threshold and members with `public_key` and `weight`)
and `transaction_ttl_ms`. The SDK rejects a zero TTL, a policy larger than
262,144 encoded bytes or a mismatch with the supplied account.

Use
`specPayload.previewProposalExpiry(requestedTtlMs:now:)` to surface the effective TTL
and approximate expiry for proposal/relayer flows; it clamps overrides to the policy cap
and flags when a requested TTL was reduced for UX messaging. Call
`specPayload.enforceProposalExpiry(requestedTtlMs:)` to reject overrides above the cap
before submitting a proposal so clients surface the same error the node would emit.

Submit the registration via the new Norito-backed transaction builders:

```swift
let request = MultisigRegisterRequest(
    networkId: try NetworkId(literal: configuredNetworkIdLiteral),
    authority: "<authority_account_i105>",
    accountId: multisigAccount,
    spec: specPayload,
    feePayment: .authority(chargeLimits: [], gasLimit: nil),
    ttlMs: 120_000
)

// completion handler variant
try sdk.submitAndWait(multisigRegister: request, keypair: councilKeypair) { result in
    switch result {
    case .success(let status):
        print("multisig account registered:", status.kind)
    case .failure(let error):
        print("error:", error)
    }
}

// or async/await
if #available(iOS 15.0, macOS 12.0, *) {
    let status = try await sdk.submitAndWait(multisigRegister: request, keypair: councilKeypair)
    print("registered multisig:", status.kind)
}
```
`accountId` is the canonical multisig account id that the specification derives
(`specs/account_id_commitment.md` §3.2). A network that has activated
`iroha.multisig.derived_registration.v1` refuses any other id. Alias domains are independent of
canonical account identity, and direct multisig signing is forbidden.

The SDK routes the request through the Norito native bridge so transactions are signed
locally and submitted through `/v1/pipeline/transactions` with the same deterministic
encoding the CLI uses.

### Inspect confidential asset policies

Wallets and auditors can poll an asset definition’s confidential policy and pending
transition metadata via `/v1/confidential/assets/{definition_id}/transitions`:

```swift
if #available(iOS 15, macOS 12, *) {
    let policy = try await torii.getConfidentialAssetPolicy(assetDefinitionId: "66owaQmAQMuHxPzxUN3bqZ6FJfDa")
    if let pending = policy.pendingTransition {
        print("Next mode:", pending.newMode, "opens at", pending.windowOpenHeight ?? pending.effectiveHeight)
    }
}
```

The request is unsigned and sees public data spaces, unless the client has a
`canonicalRequestAuth` or the call gets a `canonicalAuth` argument. The signature adds the
restricted data spaces that the account may read.

`ToriiConfidentialAssetPolicy` exposes the active/pending modes, verifier parameter ids,
and the derived window-open height so UI layers can display countdowns without manual JSON
decoding. The completion-based overload mirrors the async helper for apps that still rely
on callback-first code.

### Verifying key registry

Binding-only IVM verifier labels are retired and rejected. Production proof-backed IVM invocation remains closed until the complete native execution relation and finalized State authority are implemented and qualified.

Inspect verifying keys via the Torii helpers:

```swift
if #available(iOS 15, macOS 12, *) {
    let detail = try await torii.getVerifyingKey(backend: "pipa-r/pasta", name: "payments_v1")
    let current = try await torii.listVerifyingKeys(query: ToriiVerifyingKeyListQuery(backend: "pipa-r/pasta"))
    print("vk status:", detail.record.status, "count:", current.count)
}
```

### Runtime capabilities

Query runtime adverts to surface ABI metadata:

```swift
if #available(iOS 15, macOS 12, *) {
    let capabilities = try await torii.getNodeCapabilities(canonicalAuth: canonicalAuth)
    let metrics = try await torii.getRuntimeMetrics(canonicalAuth: canonicalAuth)
    let abiActive = try await torii.getRuntimeAbiActive(canonicalAuth: canonicalAuth)
    print("abi:", capabilities.abiVersion,
          "signed_tx_schema:", capabilities.signedTransactionSchemaHashHex ?? "missing",
          "active:", abiActive.abiVersion,
          "scheduled:", metrics.upgradeEventsTotal.scheduled,
          "activated:", metrics.upgradeEventsTotal.activated)
}
```

Completion-based APIs (`getNodeCapabilities(completion:)`, etc.) are also available when
Swift concurrency is not an option.

The runtime changes only through governed change sets (`ChangeSetV1`): SORA Parliament
schedules a change set that moves the committed selection from its predecessor to its
successor. `listRuntimeUpgrades()` returns the committed selection and its identity, the
next block's committee and every recorded change set with its status (`scheduled`,
`activated`, `lapsed` or `cancelled`), frozen notice and `supportWindowBlocks`. Each record
also keeps its complete JSON. `proposeRuntimeUpgrade(changeSet:provenance:)` and
`cancelRuntimeUpgrade(idHex:)` draft the Parliament proposal for local signing. While the
universal root commits a `runtime_provenance_policy_v1`, a proposal that schedules a change set
needs `ToriiRuntimeChangeSetEndorsement`s from its threshold of distinct trusted release
signers (`iroha runtime upgrade endorse` prints one); a root without that policy takes none. All three are operator routes and require the
client's `ToriiOperatorSigningContext` (see the operator context below); without it they fail
before any request is sent. The support window starts at `effectiveHeight` and lasts
`supportWindowBlocks` blocks. Activation at block start requires elapsed notice, support
from every member of that height’s committee and a change that still applies to the
committed selection. A change still waiting at the end of its window lapses.

```swift
if #available(iOS 15, macOS 12, *) {
    let snapshot = try await torii.listRuntimeUpgrades()
    for item in snapshot.items {
        print(item.idHex, item.record.status, item.record.changeSet.effectiveHeight)
    }

    // A ChangeSetV1 object whose predecessor is `snapshot.selectionIdHex`; its effective
    // height must be an exact JSON integer no larger than 2^53 - 1.
    let changeSet = try ToriiRuntimeChangeSet(
        json: ToriiJSONValue.decodeExact(from: Data(contentsOf: changeSetURL))
    )
    let endorsements = try endorsementURLs.map {
        try ToriiRuntimeChangeSetEndorsement(json: ToriiJSONValue.decodeExact(from: Data(contentsOf: $0)))
    }
    let proposal = try await torii.proposeRuntimeUpgrade(
        changeSet: changeSet,
        provenance: endorsements
    )
    let cancellation = try await torii.cancelRuntimeUpgrade(idHex: snapshot.items[0].idHex)
    // Sign and submit `proposal.txInstructions` / `cancellation.txInstructions` locally.
}
```

`PipelineSubmitOptions` controls only the optional idempotency key attached to the single
submission attempt. The default uses the transaction hash:

```swift
sdk.pipelineSubmitOptions = PipelineSubmitOptions(
    idempotencyKeyFactory: { envelope in envelope.hashHex }
)
```
Pipeline submissions always use `/v1/pipeline/transactions` and
`/v1/pipeline/transactions/status`. The owned Torii transport rejects redirects and does not
retry signed bodies; only HTTP `202` acknowledges admission. A custom
`ToriiTransactionSubmitting` implementation must provide the same one-shot contract.

Node-local pipeline and clock reads use a separate operator context. Construct
it once from the deployment's exact genesis `NetworkId` and operator signing
key, then install it on `ToriiClient` (or `IrohaSDK`):

```swift
let operatorContext = try ToriiOperatorSigningContext(
    networkId: networkId,
    signingKey: operatorSigningKey
)
let operatorTorii = ToriiClient(
    baseURL: toriiURL,
    operatorSigningContext: operatorContext
)
let preflight = try await operatorTorii.getPipelinePreflight()
let recovery = try await operatorTorii.getPipelineRecovery(height: 42)
let clock = try await operatorTorii.getTimeStatus()
```

`ToriiPipelinePreflightPipeline` exposes the ZK trace ceiling
`ivmMaxCyclesUpperBound` and decoded instruction limit
`ivmMaxDecodedInstructions` as `UInt64` values. Preflight fee
accounts must be exact canonical I105 ids; alias-shaped `name@domain` values
fail decoding.

`preflight.sumeragi` carries only `blockCadenceMs`, the signed-genesis target
block time. Torii serves no stall threshold, so `preflight.stallThresholdMs` is
derived as `ToriiPipelinePreflight.stallBlockCadences` (20) × `blockCadenceMs`,
and `preflight.isStatusStalled(status)` reports a stall only when
`status.queueSize > 0` and the time since the last non-empty block (or since
the last block, before the first non-empty one) exceeds it. Twenty cadences
cover one crashed leader's view change at the Sumeragi default timings; call
`status.isQueueStalled(stallThresholdMs:)` directly when the deployment's local
consensus timers are known.

These helpers sign the exact `GET`, substituted path, query, and empty body,
then dispatch once without redirects or retries. They reject bearer/API-token
fallback and caller-supplied operator headers. Swift has no peer, policy, or
proof-retention convenience method; use no invented SDK surface for those
routes.

### Verifying key registry

Interact with the Torii verifying-key endpoints to inspect and monitor native PIPA-R verifier metadata. Verifying-key lists use one JSON array format, including `ids_only` responses:

```swift
if #available(iOS 15, macOS 12, *) {
    let detail = try await torii.getVerifyingKey(backend: "pipa-r/pasta", name: "vk_main")
    print("vk status:", detail.record.status)

    let idsOnly = try await torii.listVerifyingKeys(
        query: ToriiVerifyingKeyListQuery(backend: "pipa-r/pasta", idsOnly: true)
    )
    print("known ids:", idsOnly.map(\.id.name))
}
```

Direct register/update helpers send only the public authority and verifier
metadata. Torii never receives a private key and never submits the transaction;
it returns a validated `ToriiVerifyingKeyTransactionDraft` for local signing.
Configure one immutable network trust context on clients that prepare signing
payloads; read-only clients may omit it:

```swift
if #available(iOS 15, macOS 12, *) {
    let torii = ToriiClient(
        baseURL: toriiURL,
        localSigningContext: ToriiLocalSigningContext(
            networkId: try NetworkId(literal: configuredNetworkIdLiteral)
        )
    )
    let draft = try await torii.registerVerifyingKey(
        ToriiVerifyingKeyRegisterRequest(
            authority: "alice",
            backend: "pipa-r/pasta",
            name: "vk_main",
            version: 1,
            circuitId: "pipa-r/pasta/confidential-transfer-v1",
            publicInputsSchemaHashHex: String(repeating: "a", count: 64),
            gasScheduleId: "native_pipa_r_default",
            verifyingKeyBytes: Data([1, 2, 3]),
            status: .active
        )
    )
    print("unsigned payload bytes:", draft.transactionPayload.count)
}
```

Pass `draft.transactionPayload` to Iroha SDK signing abstractions, which apply
the Iroha prehash themselves. Use `draft.signingMessage` only with low-level
signer interfaces that expect an already-prehashed 32-byte message; signing that
value through an SDK payload signer would hash it twice. After signing,
assemble and submit the signed transaction through the normal pipeline API.
Before returning a draft, the client decodes the canonical transaction, requires
the configured chain and requested authority, and accepts exactly one matching
register/update instruction whose identifier and complete verifying-key record
equal the request. Completion-style register/update overloads return the same
draft type.

```swift
if #available(iOS 15, macOS 12, *) {
    // Every event, narrowed on Torii: rejected transactions and committed blocks.
    let filter = ToriiEventFields.txStatus == "Rejected"
        || ToriiEventFields.blockStatus == "Committed"
    Task.detached {
        do {
            for try await message in torii.streamEvents(filter: filter) {
                switch message.event {
                case let .transaction(transaction):
                    print(transaction.hash, transaction.status, transaction.rejectionCode?.rawValue ?? "")
                case let .block(block):
                    print("block", block.status.name)
                case let .data(notice), let .other(notice):
                    print(notice.event, notice.summary ?? "") // diagnostic text only
                default:
                    break
                }
            }
        } catch {
            print("event stream error:", error)
        }
    }

    // Proof outcomes, narrowed on Torii by backend and matched locally by proof hash.
    let proofs = torii.streamProofEvents(
        filter: ToriiProofEventFilter(backend: "pipa-r/pasta", proofHashHex: String(repeating: "a", count: 64))
    )
    Task.detached {
        do {
            for try await message in proofs {
                switch message.event {
                case .verified(let body):
                    print("verified:", body.id.proofHashHex, body.verifyingKeyId?.name ?? "")
                case .rejected(let body):
                    print("rejected:", body.id.proofHashHex)
                case .pruned(let pruned):
                    print("pruned", pruned.removedCount, "at height", pruned.prunedAtHeight)
                }
            }
        } catch {
            print("proof stream error:", error)
        }
    }

    // Verifying-key and trigger events carry only their kind and a diagnostic summary.
    Task.detached {
        do {
            for try await message in torii.streamVerifyingKeyEvents() {
                print("verifying key changed:", message.event.summary ?? "")
            }
        } catch {
            print("verifying-key stream error:", error)
        }
    }
}
```

Every SSE `data` object carries `category` and `event`. `ToriiEvent` models the
pipeline events (`transaction`, `block`, `warning`, `witness`) and proof events and
keeps every other event as a `.data` or `.other` notice, so new event kinds never
fail a stream. Statuses are typed from their variant names
(`PipelineTransactionState`, `ToriiPipelineBlockEvent.Status`); a rejected
transaction carries a `ToriiTransactionRejectionCode` and a fixed public
`rejectionReason`. The codes `ivm_fault` and `anonymous_ballot` decode as
`.ivmFault` and `.anonymousBallot`. Event filters use the same builder over `ToriiEventFields`,
restricted to what subscriptions can match: `==` and `in` combined with `&&` and
`||`, `!` only over a status equality, and `txBlockHeight.isNull`. Other built
filters are rejected locally with `invalid_filter`; `streamEvents(filterText:)`
passes text through unchanged. Verifying-key and trigger events have no stable
fields, so `streamVerifyingKeyEvents()` and `streamTriggerEvents()` recognise them
by kind on an unfiltered stream; read the current record (for example with
`getVerifyingKey`) before acting on one. Trigger executions arrive as `.other`
(`ExecuteTrigger`, `TriggerCompleted`) on `streamEvents()`. `ToriiProofEventFilter`
narrows the stream on Torii with `serverFilter()` (`proof_backend`,
`proof_call_hash`, `proof_envelope_hash`) and matches the event kind and
`proofHashHex` locally; a pruning event matches when it removed that proof.

The canonical `/v1/events/sse` feed is live-only: its
Swift helpers expose no resume argument and never emit `Last-Event-ID`. A reconnect
can therefore have a gap. If Torii emits terminal `event: stream_error`, the typed
helpers fail with `ToriiClientError.stream(ToriiStreamError)`, preserving the stable
code, message, optional dropped-message count, and replay flag. Malformed terminal
error payloads fail closed as `ToriiClientError.invalidPayload` rather than being
silently filtered as an unrelated event. These generic event helpers remain anonymous
without `canonicalRequestAuth`; when configured, the SDK signs the final GET including
its exact `filter` query so restricted-dataspace events visible to that account are included.

### Hardware acceleration

`NoritoNativeBridge` now exposes the same acceleration controls as the Rust host via
`AccelerationSettings`. SIMD, Metal and CUDA are enabled by default with finite
process resource ceilings; device support and qualification determine availability.
Configure before encoding or interacting with the bridge:

```swift
// Enable Metal compute kernels and tweak Merkle GPU thresholds.
var accel = AccelerationSettings(enableMetal: true,
                                 merkleMinLeavesMetal: 256,
                                 preferCpuSha2MaxLeavesAarch64: 128)
let accepted = accel.apply() // True when the available native owner accepts policy.

// Or initialize the SDK with explicit settings
let tunedSDK = IrohaSDK(baseURL: torii.baseURL, accelerationSettings: accel)

// Load the same structure from an iroha_config JSON file.
if let configURL = Bundle.main.url(forResource: "acceleration", withExtension: "json") {
    do {
        let configSettings = try AccelerationSettings.fromIrohaConfigFile(at: configURL)
        let sdkFromConfig = IrohaSDK(baseURL: torii.baseURL, accelerationSettings: configSettings)
        _ = sdkFromConfig // use in your app
    } catch {
        assertionFailure("Invalid acceleration config: \\(error)")
    }
}
```

Optional counts use `nil` to inherit defaults and preserve an explicit zero.
Negative or overflowing file values are errors. Resource ceilings live under
`[accel.resource_limits]`; zero remains a zero ceiling. The loader accepts an explicit
file URL or bundled configuration and throws for malformed present policy. It does
not read runtime environment toggles. The native process owner supplies enabled
defaults; loading the Swift bridge preserves any existing native policy. Policy
acceptance is separate from hardware availability and qualification.
SDK construction without explicit acceleration settings inherits the current process
policy, preserving file-configured opt-outs.

To surface telemetry and parity evidence in dashboards, read the runtime state before
publishing metrics:

```swift
if let state = AccelerationSettings.runtimeState() {
    print("Metal supported:", state.metal.supported,
          "configured:", state.metal.configured,
          "available:", state.metal.available,
          "parity OK:", state.metal.parityOK)
    print("CUDA supported:", state.cuda.supported)
}
```

`runtimeState()` returns both the applied configuration and the Metal/CUDA runtime
status exposed by the bridge (`available` reflects whether the backend passed parity
self-tests on the current host). The helper returns `nil` when the Norito bridge
symbols are unavailable, matching the behaviour of the setter.

### Norito layouts

The Swift codec writes and reads the three V1 payload layouts of `norito.md`
through one `NoritoWireLayout` parameter:

| Layout | Header | Per-value length | Sequence/map count | Enum tag | `u8` element |
| --- | --- | --- | --- | --- | --- |
| `.fixed` | minor `0`, flags `0x00` | `u64` | `u64` | `u32` | `[len = 1][byte]` |
| `.compact` | minor `0`, flags `0x02` | varint | `u64` | `u32` | `[len = 1][byte]` |
| `.dense` | minor `1`, flags `0x00` | varint | varint | varint | raw byte |

`.compact` is the layout of every current ledger wire and stays the default of
every builder; its bytes are unchanged. `.dense` is the layout of `norito.md`,
"Dense layout (header minor 1)"; it has no header padding and no layout flags.
No ledger definition or signed-transaction wire version selects it yet, so no
public transaction builder emits it.

The layout is chosen explicitly and never guessed from payload bytes:

- A frame declares it in the header. `noritoEncode(typeName:payload:layout:)`
  writes that header (`flags:` remains the minor-`0` spelling), and
  `NoritoHeader.layout` reads it back from `minor` and `flags`. Frame decoding
  refuses an unknown minor version, reserved flags, any flag or padding on a
  dense header, truncated input and a checksum mismatch. Decoders written for
  the current layouts refuse a dense frame instead of reading it.
- A headerless payload's owner names it. The public encoders
  `AccountAddress.noritoAccountIdPayload(layout:)` and
  `CanonicalNorito.encodeAccountId(_:layout:)` take `layout:`, and so do the
  SDK's internal fee-payment, metadata, executable, transaction-payload and
  signed-transaction codecs that the transaction builders and inspectors use.
  Each typed decoder reads a payload only in the layout it is given, and a
  signature covers the payload bytes of one layout.

Instruction bodies keep one typed form, their current-layout Norito frame, in
every layout. A dense transaction carries each instruction's bare dense payload,
which the native bridge (`connect_norito_transcode_instruction_v1`) decodes into
the frame of exactly the instruction its wire ID registers and transcodes back
when a dense payload is written. A dense transaction therefore decodes,
verifies and re-encodes down to typed instruction frames, and a dense payload
builds from the same frames as the current layout. Only a wire ID the bridge
does not register stays an opaque bare payload, which encodes only in the dense
layout it was decoded from.

`NoritoDenseLayoutTests` pins every rule to the shared vectors in
`fixtures/norito_dense/vectors.json`, and `NoritoRpcDenseFixtureTests` decodes,
verifies and byte-identically rebuilds every transaction of
`fixtures/norito_rpc/transaction_fixtures.dense.json` next to its
current-layout twin. Both read the canonical fixture directories directly.

### Norito fixtures & parity

`getSumeragiStatus()` returns the sole native protocol-1 status model. Its
current-round, memory and same-applied-cut beacon readiness observations do not
confer finality authority. The JSON decoder requires every nullable field,
rejects duplicate/unknown fields and signed or non-integral number tokens, and
keeps all `UInt64` values exact. `SumeragiStatusWire` encodes the same model in a
complete canonical uncompressed Norito frame; bare payloads and retired status
layouts are rejected. JSON and wire parity share the Rust-generated corpus at
`fixtures/sumeragi/native_status_v1.tsv`.

`getSumeragiLanes()` parses the operator route `GET /v1/sumeragi/lanes`
(`specs/sumeragi_lanes.md` §8) into `ToriiSumeragiLaneStatus`. Each record requires
its committed `daLayout` RS16 geometry, including the encoding and resource bounds.
Lane observations do not confer finality.

The Rust xtask is the sole owner of the shared Norito RPC fixtures in
`fixtures/norito_rpc`. For that shared corpus, `IrohaSwift/Fixtures` is a generated
descriptor-only mirror containing `transaction_payloads.json` and
`transaction_fixtures.manifest.json`; shared `.norito` payload blobs remain in the
canonical directory. Swift-owned `swift_*` test artifacts are separate and are not
copies of the shared corpus.

Regenerate the canonical outputs and every SDK mirror before updating tests or
dashboards:

```bash
cargo run --locked -p xtask --features dev-tools --bin xtask -- \
  norito-rpc-fixtures --output-root /path/to/first-new-norito-rpc-publication
cargo run --locked -p xtask --features dev-tools --bin xtask -- \
  norito-rpc-fixtures --output-root /path/to/second-new-norito-rpc-publication
```

Both external output roots are create-only and must not already exist. Before
any tracked update, require identical exact path sets, entry types, modes,
completion manifests, and every file byte. Apply the reviewed identity-relative
patch from either sealed root, then verify the tracked owner and Swift
descriptor mirror with:

```bash
cargo run --locked -p xtask --features dev-tools --bin xtask -- norito-rpc-verify
make swift-fixtures-check
```

Run both the fixture parity check and dashboard validation in one shot:

```bash
make swift-ci
```

The parity checker compares the two generated JSON files directly with
`fixtures/norito_rpc` and rejects copied shared payload blobs. Commit the canonical
outputs and all generated SDK mirrors together; never use Java resources, an archive,
or a retained historical payload as an alternate Swift fixture source.

### Connect (WalletConnect-style relay)

`ConnectQueueJournal` counts the entire Norito envelope against
`maxBytesPerQueue`. A live record that exceeds the limit on its own throws
`ConnectQueueError.overflow` and leaves the stored queue unchanged. A record
that fits exactly can replace older entries after the journal prunes expired ones.
Journal handles in the same process serialize operations for each session and
direction. Separate processes must coordinate access to shared files themselves.

For a qualified deployment carrying complete native execution proofs, construct
`ConnectClient` with `webSocketFactory: .urlSessionForExecutionProofs()`. This
explicitly sets the URLSession WebSocket message bound to four MiB plus 4,096
framing bytes. Ordinary factories retain their platform defaults. This option
does not qualify a wallet or proof profile: Torii, P2P peers and proxies must use
the matching reviewed execution transport configuration, and wallets must still
validate the complete canonical transaction and its approved fee limit.

The SDK ships `ConnectClient` and `ConnectSession` helpers for WebSocket
session management, typed frame exchange, and encrypted envelope handling.
Frame encoding/decoding flows through `ConnectCodec`, which requires the Norito
bridge (throws `ConnectCodecError.bridgeUnavailable` when the XCFramework is
absent). The launch identity is always the exact tuple `(NetworkId, app_pk,
nonce16)`; the SDK derives and verifies the SID instead of accepting a caller-
supplied identifier:

```swift
Task {
    do {
        let torii = ToriiClient(baseURL: URL(string: "https://node.example")!)
        let networkID = try NetworkId(literal: canonicalNetworkID)
        let keyPair = try ConnectCrypto.generateKeyPair()
        let nonce = try secureRandomBytes(count: 16)
        let created = try await torii.createConnectSession(
            networkID: networkID,
            appPublicKey: keyPair.publicKey,
            nonce: nonce
        )
        let request = try ConnectClient.makeWebSocketRequest(
            baseURL: torii.baseURL,
            sid: created.sid,
            role: .app,
            token: created.tokenApp
        )
        let connect = ConnectClient(request: request)
        let session = try ConnectSession(
            networkID: networkID,
            appPublicKey: keyPair.publicKey,
            nonce: nonce,
            relayToken: created.tokenRelay,
            client: connect
        )
        connect.start()
        let open = ConnectOpen(appPublicKey: keyPair.publicKey,
                               appMetadata: ConnectAppMetadata(name: "Demo dApp", iconURL: nil, description: nil),
                               constraints: ConnectConstraints(networkID: networkID),
                               permissions: ConnectPermissions(methods: ["SIGN_REQUEST_TX"]))
        try await session.sendOpen(open: open) // one-shot app→wallet sequence 1
        for try await event in session.eventStream() {
            print("connect event:", event)
        }
    } catch {
        print("connect setup failed: \(error)")
    }
}
```

`ToriiClient` exposes the Connect REST surface so apps can create sessions,
manage their registry/policy/manifest, and inspect one session through
`GET /v1/connect/status?sid=...` with its management token. The separate
`getConnectStatus()` aggregate targets `/v1/connect/status/aggregate` and
requires a `ToriiOperatorSigningContext`; never provision that node operator
key to an app or wallet.

```swift
let torii = ToriiClient(baseURL: URL(string: "https://torii.example")!)
let session = try await torii.createConnectSession(
    networkID: networkID,
    appPublicKey: appPublicKey,
    nonce: nonce
)
// Keep tokenManagement server-side; the canonical wallet URI carries token and relay.
let apps = try await torii.listConnectApps()
let manifest = try await torii.getConnectAdmissionManifest()
let wsRequest = try ConnectClient.makeWebSocketRequest(baseURL: torii.baseURL,
                                                       sid: session.sid,
                                                       role: .app,
                                                       token: session.tokenApp)
let connect = ConnectClient(request: wsRequest)
```

The request builder requires canonical unpadded base64url values for exactly
32-byte SIDs and role tokens. It keeps the role token out of the URL and sends
it only in the `Authorization` header.

Wallet approval code can derive the relay binding with
`ConnectCrypto.relayAuthHash(sessionID:relayToken:)` before signing the approval
preimage. Verify approvals with `ConnectCrypto.verifyApprovalSignature`; it binds
the exact network constraints, SID, app ML-KEM encapsulation key, wallet ciphertext,
canonical single-key I105 account, accepted permissions/proof, and relay authorization.
The approval signature uses the algorithm registered for that account. Keep
`session.tokenManagement` server-side for deletion and per-session status calls.

Encryption/decryption of ciphertext envelopes is handled by the bridge-backed helpers:
derive keys via `ConnectCrypto`, call `session.setDirectionKeys(_:)`, and `ConnectSession`
will decrypt ciphertext frames into `ConnectEnvelope` instances automatically (use
`nextControlFrame()` or `await session.nextEnvelope()` for decrypted payloads).

Store the application’s session-scoped ML-KEM-768 keys via `ConnectKeyStore` to retain the
attestation bundle (SHA-256 digest + device label + created-at). The default store writes
to Application Support; inject a custom directory if you need sandboxed storage. Integrity
checks use a canonical JSON ordering; noncanonical HMAC orderings are rejected. Key files are
owner-only (`0600`): a more open file is tightened before it is read, and a symbolic link is
refused. With `requireBiometrics: true` each load of a stored key shows the system prompt with
`authenticationReason`. Call `generateOrLoad` off the main thread in that case, and add
`NSFaceIDUsageDescription` to the app; a cancelled prompt throws `keychainFailure`.
> After deriving direction keys (e.g., via `ConnectCrypto.deriveDirectionKeys`), call
> `ConnectSession.setDirectionKeys(_:)` to unlock automatic decryption of encrypted
> control frames. Use `ConnectEnvelope.decrypt(frame:symmetricKey:)` for direct access
> to the decrypted payload when you need to inspect non-control envelopes.

#### Retry policy

`ConnectRetryPolicy` mirrors the Rust reference implementation (`connect_retry::policy`) so every SDK samples the same exponential back-off with full jitter (base 5 s, cap 60 s). Provide the Connect session identifier as the seed to keep reconnection jitter deterministic across platforms:

```swift
let policy = ConnectRetryPolicy()
let seed = sessionID // 32-byte Data from the Connect session
for attempt in 0..<5 {
    let delayMs = policy.delayMillis(forAttempt: UInt32(attempt), seed: seed)
    try await Task.sleep(nanoseconds: UInt64(delayMs) * 1_000_000)
    try await connect.start()
}
```

The Android and JavaScript SDKs use the same seed/attempt mapping, so reconnect back-off remains identical regardless of the client stack.

### Governance API helpers

For anonymous Parliament, call
`ToriiClient.draftAnonymousParliamentInstructionV1(_:instructionJSON:expectedFrame:canonicalAuth:)`
with `.attempts`, `.transitions` or `.credentials`. Supply only public instruction
JSON and a trusted compact Norito frame from the wallet (for enrollment,
`registration.nrt`). The SDK checks the exact wire ID and bytes before returning
the draft. Runtime upgrades use their own signed creator. Keep voter secrets local
and submit a wallet-produced ballot only through `AnonymousBallotClientV1`.
It uses an ephemeral session without account credentials, cookies or
redirects. All three ballot routes request identity encoding and require
HTTPS by default. Use `allowLocalHTTP: true` only for development with
exact `localhost`, loopback or an RFC 1918 IPv4 literal. Only a complete
UTF-8 JSON refusal served as `application/json` within 65,536 bytes can
supply a stable code. A handled submission has an empty 202 response.
Confirm inclusion in the whole public board. The choice and tally are
public. The network origin may be visible.

`ToriiClient` signs seven economic reads and returns each record as the exact
Norito bytes Torii sent: `getEconomicFacilityWireV1`,
`getEconomicMandateWireV1`, `getEconomicOrderWireV1`,
`getEconomicReceiptWireV1`, `getEconomicPetitionWireV1`,
`getEconomicParticipationWireV1` and `getOwnEconomicParticipationWireV1`.
Configure `localSigningContext` and pass `canonicalAuth`. Each ID is 64
lowercase hexadecimal digits and a response is at most 32 KiB. Before returning,
the client checks the record type, checksum, network and requested IDs, and the
signing account for the facility read and the own participation read. Keep these
two records private. The facility record says how much income the facility holds
for that account. Absence and withholding are part of the
[record](../crates/iroha_data_model/src/governance/economics/reads.rs). The
reads do not follow redirects or retry, and a successful read establishes no
financial authority.

`ToriiClient` now wraps the governance REST endpoints so apps can draft contract deployment proposals and ballots and fetch referendum state without reimplementing the HTTP layer. The responses include Norito transaction skeletons (`tx_instructions`) that you can feed into the SDK transaction builders:

```swift
let canonicalAuth = ToriiCanonicalRequestAuth(
    accountId: "<canonical-domainless-account-id>",
    privateKey: Data(repeating: 0x01, count: 32) // Replace with a securely loaded seed.
)
let proposal = ToriiGovernanceDeployContractProposalRequest(proposalOperator: canonicalAuth.accountId,
                                                            contractAlias: "demo::universal",
                                                            codeHash: Data(repeating: 0xf0, count: 32),
                                                            abiHash: Data(repeating: 0xe1, count: 32),
                                                            abiVersion: 1,
                                                            manifestProvenance: .init(
                                                                signer: "ed25519:…",
                                                                signature: "ed25519:…"
                                                            ))
let draft = try await torii.draftGovernanceDeployContractProposal(
    proposal,
    canonicalAuth: canonicalAuth
)

// Convert the instruction skeleton into a signed transaction envelope
// (TxBuilder helpers reuse the Norito payload emitted by Torii).
// try txBuilder.submit(envelope: yourConversionHelper(draft.txInstructions))

let tally = try await torii.getGovernanceTally(
    id: "referendum-123",
    canonicalAuth: canonicalAuth
)
print("approve:", tally.approve, "reject:", tally.reject)
```

Governance mutation DTOs are closed, public-only types. They cannot carry a
private key, witness, or an unrecognized JSON extension; sign the returned
transaction skeleton locally. Deployment proposals deliberately expose no
proposal window, voting mode, or `limits` field. Their typed 32-byte hashes
encode as exact lowercase 64-hex JSON strings, ABI V1 encodes as a number, and the response contains
only `proposal_id` plus `tx_instructions` (there is no compatibility `ok` flag).
Manifest provenance uses `ToriiContractManifestProvenance` rather than opaque
JSON.

Both V1 ZK submission formats share `GovernanceZkBallotPublicInputs`, whose
only fields are `root_hint`, `owner`, `amount`, `duration_blocks`, `direction`,
and `nullifier`. The flat envelope and nested `BallotProof` routes are available
through `draftGovernanceZkBallotV1` and `draftGovernanceZkBallotProofV1`.
Plain ballots accept a `UInt64` duration in Swift and encode it as the canonical
decimal JSON string required by Torii. ZK backend tags are exact non-empty
tokens: whitespace and control-character variants are rejected before an HTTP
request is dispatched. Referendum and election selectors use one first-release
grammar across REST and locally signed transactions: 1–128 RFC 3986 unreserved
ASCII bytes, without a leading dot.

Proposal-backed equal-Parliament-ballot, finalize, and enact draft routes are
retired; binding proposal transitions use certificate-driven Parliament
attempts. Locally signed `CastZkBallotRequest` transactions use the same
closed `GovernanceZkBallotPublicInputs` model as REST, including typed `UInt64`
durations and exact ballot directions. Arbitrary `NoritoJSON` public-input
objects are intentionally not accepted.

SCCP governance reads and `ToriiParliamentProposalV1` draft inputs validate all
18 action bodies, their exact ordered base subjects, deployment destinations,
amounts, light-client settings and parameter bounds. The public draft parser also
rejects duplicate JSON keys and noncanonical integer tokens. Live network identity,
authorization, bootstrap authentication and committed state remain node checks.

The same helpers are exposed on `IrohaSDK` via convenience methods (for example,
`sdk.draftGovernancePlainBallot(...)`, `sdk.getGovernanceProposal(idHex:)`). Unlock statistics (`/v1/gov/locks/stats`) accept optional `height` and `referendum_id` filters.

### Norito RPC helper

Use `NoritoRpcClient` when you need direct access to the binary RPC surface.
The helper mirrors the JavaScript client and centralizes the
`application/x-norito` headers, optional query parameters, and timeout
handling.

```swift
import IrohaSwift

let rpc = NoritoRpcClient(
    baseURL: URL(string: "https://torii.dev.sora.net")!,
    session: URLSession(configuration: .ephemeral),
    defaultHeaders: ["User-Agent": "SwiftNRPC/1.0"]
)
let payload = try noritoEncode(typeName: "PipelineSubmitRequestV1",
                               payload: signedEnvelopeBytes)

if #available(iOS 15.0, macOS 12.0, *) {
    Task {
        let response = try await rpc.call(
            path: "/v1/pipeline/submit",
            payload: payload,
            params: ["dry_run": "false"]
        )
        print("submit response bytes:", response.count)
    }
}
```

- Relative/absolute paths are supported and query parameters are percent-encoded.
- `Content-Type`/`Accept` default to `application/x-norito` with per-call overrides and
  removal (`headers: ["Accept": nil]`).
- `NoritoRpcError` exposes the HTTP status code + textual body for non-2xx responses.
- Regression tests live in `IrohaSwift/Tests/IrohaSwiftTests/NoritoRpcClientTests.swift`.

## SoraFS replication-order instructions

`SorafsReplicationInstructionBuilders` emits the exact native V1 JSON variants
and can schema-close them again with `decode(_:)`:

```swift
let issue = try SorafsReplicationInstructionBuilders.issueReplicationOrder(
    orderId: orderId,
    orderPayload: replicationOrderBytes,
    issuedEpoch: 20,
    deadlineEpoch: 28,
    musubiArchiveId: archiveId
)
let complete = try SorafsReplicationInstructionBuilders.completeReplicationOrder(
    orderId: orderId,
    providerId: providerId,
    completionEpoch: 27,
    expectedAuthority: try SorafsProviderIngestCompletionAuthorityV1(
        providerOwner: providerOwner,
        completionSigner: completionSigner,
        signerPolicy: try SorafsProviderIngestCompletionSignerPolicyV1(
            policyId: policyId,
            revision: 2,
            predecessorDigest: predecessorDigest,
            policyDigest: policyDigest
        )
    ),
    expectedAssignmentRevision: 3,
    finalizedAnchor: try SorafsProviderIngestFinalizedAnchorV1(
        height: 41,
        blockHash: blockHash
    )
)
let expire = try SorafsReplicationInstructionBuilders.expireReplicationOrder(
    orderId: orderId,
    expirationEpoch: 29
)
```

IDs must be non-zero lowercase 64-hex strings. Issue validates canonical,
bounded `ReplicationOrderV1` framing, the embedded order ID, target/provider
assignment policy, and deadline ordering. Its schema-closed JSON always carries
the fifth `musubi_archive` field as a canonical archive ID or `null`; the
four-field pre-binding shape is rejected. Completion requires the exact six-field
hard cut: `order_id`, `provider_id`, `completion_epoch`,
`expected_authority`, `expected_assignment_revision`, and `finalized_anchor`.
The authority retains the provider owner, mandatory completion signer, and four-part signer-policy chain;
missing, retired three-field, alias, or unknown shapes are rejected.

## NoritoBridge packaging

The release process for the Norito Swift bindings is documented in
[`docs/norito_bridge_release.md`](../docs/norito_bridge_release.md). Follow the
authenticated external-artifact build, validation, and packaging flow there.
`Package.swift` uses that exact local/external path and does not use a remote
URL/checksum binary target. Authenticate the immutable XCFramework ZIP and run an
ordinary SwiftPM Release consumer before claiming installation readiness.
Generated artifacts stay untracked, and the resulting release asset
uses the SemVer in `IrohaSwift/VERSION`; it need not numerically equal the
`norito` Rust crate version. The release binds Rust inputs through the reviewed
commit, source fingerprint, and root lockfile.
The canonical `NoritoBridge.artifacts.json` is embedded in the XCFramework and
records the bridge version plus per-platform SHA-256 hashes.
`dist/NoritoBridge.artifacts.json` is the stable relative symlink to that embedded
manifest; publishing the XCFramework therefore switches both binaries and evidence
through one atomic directory exchange.
`scripts/archive_norito_xcframework.py` is the only supported distribution archive
owner; `make bridge-xcframework` invokes it with `SOURCE_DATE_EPOCH`. Do not create
release ZIPs with `zip` or `ditto` directly. The owner recomputes repository/tool
provenance, authenticates every Mach-O architecture and required/forbidden export,
and publishes normalized ZIP bytes atomically; CI compiles a fresh SwiftPM consumer
from that exact archive.

### NoritoBridge policy and troubleshooting
- Builds require the authenticated `NoritoBridge.xcframework`, selected through
  `MOBILE_SDK_APPLE_ARTIFACT_DIR` or the default `dist/` directory; package resolution
  fails when the artifact is missing or malformed.
- SwiftPM retains the native exports through ordinary C references. Downstream
  packages inherit the required native links without additional linker flags.
- Broken bridge symbols surface `bridgeUnavailable`/`nativeBridgeUnavailable` errors
  that include the expected xcframework location.
- For local macOS tests, `python3.12 scripts/test_swift_local.py` prepares the current
  native dependency and runs the complete suite. Direct
  `swift test --package-path IrohaSwift --disable-automatic-resolution` requires the
  matching bridge artifact and reviewed `Package.resolved` to be materialized first.

## SwiftUI demo and CI

A SwiftUI wallet example (`examples/ios/NoritoDemoXcode`) showcases token balances,
Torii WebSocket subscriptions, and IRH transfers. The Xcode project, Swift sources, and
configuration templates are checked into the repository. Launch the demo by
supplying the Norito bridge XCFramework and populating the `.env` file (keys
such as `TORII_NODE_URL`, `CONNECT_TOKEN_APP`,
`CONNECT_TOKEN_WALLET`, `CONNECT_TOKEN_RELAY`, and `CONNECT_NETWORK_ID` are read on startup). Validation
hooks for local and CI use live in `scripts/ci/verify_norito_demo.sh`.

For contributor setup and Torii mock ledger instructions, refer to
[`docs/norito_demo_contributor.md`](../docs/norito_demo_contributor.md).

## Musubi V1 registry reads

`MusubiToriiClientV1` is an exact-network authenticated client for the twelve typed
`/v1/musubi/queries/*` POST routes. Construction requires a `ToriiLocalSigningContext`, and every
method requires canonical account signing material. Each exact raw body/path is signed with that
context's `NetworkId`; requests use fresh one-shot authentication and never follow redirects. Its
first-release-only models preserve
structural package identities, immutable namespace bindings, canonical
structured SemVer requirements, exact unsigned JSON integers, finalized cursors,
one exact genesis-derived `NetworkId`, and the authoritative archive commitment. Decoding
rejects unknown fields, unsupported
ABI/edition versions, noncanonical names, and duplicate parent-local dependency
aliases instead of accepting legacy or ambiguous forms. Response bodies are
streamed into a 32 MiB bounded collector; declared oversize and the first
undeclared excess byte cancel the request before unbounded allocation.

Swift, Kotlin, and Java exercise the Rust-owned contract in
[`fixtures/musubi/sdk_v1.json`](../fixtures/musubi/sdk_v1.json). Authentication headers are built
only from each method's explicit canonical-auth value; caller-injected canonical or witness
headers fail before dispatch.

`search(_:canonicalAuth:)` posts to `/v1/musubi/queries/search` and returns a bounded,
structurally ordered page with a search-specific finalized projection cursor;
the discovery projection is never a resolver input.

`findArchiveRetention(_:canonicalAuth:)` accepts a sorted, distinct, non-zero archive batch
and verifies the response identity order plus the optional finalized-snapshot
binding before returning cache-prune classifications.

`MusubiInstructionV1` also provides fixture-backed field-to-Norito construction
for namespace registration; maintainer invitation, acceptance, revocation,
role replacement, and removal; permanent alias registration; exact release-
digest assertion; archive registration, location addition or renewal, and
location retirement; release publication and reversible yank state; package
metadata replacement; and Parliament-enacted package ownership recovery,
permanent-alias retargeting, artifact takedown, and registry-policy replacement.
Call
`transactionInstructionFrame()` for the dynamic pair consumed by transaction
builders, or
`standaloneInstructionBoxFrame()` only when an API explicitly requires a
standalone framed box. Both forms are checked against the Rust-owned
[`fixtures/musubi/instructions_v1.json`](../fixtures/musubi/instructions_v1.json);
one real signed-batch regression also extracts and compares all nineteen inline
pairs, including the compact `ChainId` and `TransactionSignature` wrappers.

## Development commands

- From the repository root on macOS, build the matching native bridge and run
  the package tests.

  ```bash
  python3.12 scripts/test_swift_local.py
  ```

- Render/validate the parity + CI dashboards (uses sample feeds by default):

  ```bash
  make swift-dashboards
  ```

  Use `SWIFT_PARITY_FEED` / `SWIFT_CI_FEED` environment variables to point at
  exporter output when available.

- Sync the Norito fixtures used for Swift parity/dashboards:

  ```bash
  cargo run --locked -p xtask --features dev-tools --bin xtask -- \
    norito-rpc-fixtures --output-root /path/to/first-new-norito-rpc-publication
  cargo run --locked -p xtask --features dev-tools --bin xtask -- \
    norito-rpc-fixtures --output-root /path/to/second-new-norito-rpc-publication
  ```

  Compare the exact path sets, entry types, modes, completion manifests, and
  every file byte before applying the reviewed identity-relative tracked patch;
  then run `norito-rpc-verify` and `make swift-fixtures-check`.

## Documentation & Integration Guides

- SDK overview and APIs: [`specs/sdk/swift/index.md`](../specs/sdk/swift/index.md)
- Public Swift SDK and Connect tutorial: [docs.iroha.tech](https://docs.iroha.tech/guide/tutorials/swift.html)
- Executable Connect examples: [`examples/ios/NoritoDemo`](../examples/ios/NoritoDemo/README.md) and [`examples/ios/NoritoDemoXcode`](../examples/ios/NoritoDemoXcode/README.md)
- SwiftUI demo contributor guide (local Torii setup, acceleration toggles): [`docs/norito_demo_contributor.md`](../docs/norito_demo_contributor.md)


## Kaigi V1

`KaigiInstructionsV1.swift` owns all nine native Kaigi instruction builders.
Private create requires the complete commitment, nullifier, roster root and
proof bundle; private join, leave and end use the same bundle. Usage takes a
separate scalar commitment and supplied proof. The node binds these artifacts
to the current call, original account, action and participation sequence.

`KaigiAuthorizationScalarV1` preserves all 32 little-endian Pasta Fp bytes below
the modulus, including zero. Commitment and nullifier wrappers each contain
one scalar field. They have no hash marker, alias tag or issuance timestamp.
The roster root remains a separate marked Iroha hash.

Kaigi uses the same [account addresses](#account-addresses) as other instructions.
Swift parses the 50-byte commitment from I105 text and rejects surrounding
whitespace. Building an address from a key or policy requires native key
admission. `MultisigPolicyBuilder` checks the V1 policy, 1–65,535 members,
positive weights and a positive, reachable threshold. It sorts members by
algorithm name and public-key bytes and rejects duplicate keys.

`KaigiPrivacyStateV1.decodeCanonicalRecordJSON` reads the full retained record,
including original host and retained original participant accounts. It checks
strict scalar/integer JSON, duplicate and unknown fields, effective participant
limits, lifecycle, roster ownership and reserved leave/end history capacity.
Arbitrary metadata keeps its own JSON values. Account comparisons use the
domainless ID bytes, independent of the I105 display prefix.
The redacted Torii application view cannot supply this record. This projection
does not authenticate a response, recompute the roster root, check canonical
account ordering, establish rekey authority or verify an authorization proof.

`KaigiPrivateCallsV1` builds each private action from certified call state. The
native bridge derives the public outputs, proves the action and verifies the
proof before the builder returns. Proving blocks, so call it away from the main
thread.

```swift
let blinding = try KaigiBlindingV1.generate()
defer { blinding.close() }
try savePrivately(blinding.exportCopy()) // leaving needs the same opening
let participation = try await torii.getKaigiCallParticipation(
    callID: callID, canonicalAuth: canonicalAuth)
let join = try KaigiPrivateCallsV1.join(
    participation.callState(hostID: hostID), blinding: blinding)
```

`torii` is a `ToriiClient`. Its read is signed by the account and returns only that
account's standing. A missing call fails with `ToriiClientError.api` status 404 and
a refused signature with 401 or 403. An account that was rekeyed also passes the
identity it was created with. Without it the read is refused, and the error carries
the account that the answer named as `namedAccountID`: the call knows this member as
that account; pass it as the original account if it is a former ID of yours.

`create`, `leave`, `end` and `recordUsage` work the same way; only a first join
needs the `hostID` from the invitation. When `KaigiStaleStateV1.fromRejection`
recognizes a rejection, the call changed after the proof was made: read the
participation again and build a new instruction. Every refusal of the native bridge
is a `KaigiProofErrorV1` with a stable `KaigiProofErrorCodeV1`.

`KaigiSessionCallsV1` builds the instructions that typed calls add: `setMediaKey`,
`withdrawMediaKey`, `setTariff`, `fundUsage`, `topUpUsage`, `claimUsage`,
`refundUsage` and `prune`. A member pays by opening a deposit and signing vouchers
for the service it received; the host claims with the newest voucher. A closed call
stays readable for its members for seven days; the ledger refuses `prune` until then.

A member pays from what Torii answers: read the call, show its tariff to the person,
open a deposit with exactly that tariff and instance, then read the serial number that
the vouchers name.

```swift
let view = try await torii.getKaigiCall(callID: callID)
guard let tariff = view.tariff else { return } // nil until the host has set it
try await confirmPrice(tariff) // the person agrees to exactly this tariff
let call = try view.callInstance()
let key = try KaigiVoucherKeyV1.generate()
defer { key.close() }
try savePrivately(key.exportCopy()) // every voucher of this deposit needs the same key
try await submit(KaigiSessionCallsV1.fundUsage(
    call, tariff: tariff, voucherKey: key, amount: "12.5"))

let paying = try await torii.getKaigiCallParticipation(
    callID: callID, canonicalAuth: canonicalAuth)
guard let deposit = paying.deposit else { return }
let voucher = try key.sign(
    KaigiUsageVoucherBodyV1(
        call: call, payer: paying.originalAccountID, serial: deposit.serial,
        cumulativeMs: servedMs))
sendToHost(voucher.frame)
```

A lying node gains nothing, because the ledger refuses a deposit whose tariff or
instance differs from the stored one. A voucher with a wrong serial or instance pays
nothing. `callInstance()` refuses a call that is not typed.
`KaigiMediaKeyIdV1.of(publicKey:)` identifies the media key that `setMediaKey` names.
This SDK does not carry encrypted media: it has no handshakes, rooms or certified
roster reads.

`KaigiFinalWireFixturesV1.swift` pins all nine transparent instruction forms,
all five private actions and a complex private create to Rust-owned model
bytes. Its synthetic proofs are wire fixtures. `KaigiPrivateCallsV1Tests` proves
and verifies every private action over `fixtures/kaigi/private_proofs_v1.json`.
`KaigiSessionCallsV1Tests` does the same for typed-call instructions and vouchers
over `fixtures/kaigi/session_instructions_v1.json`.
Four-validator execution requires separate evidence. The canonical Swift package
always requires the real exact-ABI NoritoBridge artifact.

`ValidatorStakingNoritoV1` decodes first-release authority generations, epoch
authorizations, signed all-edge beacon DKG records, committee transitions,
typed registration, bond, withdrawal and slash plans, bounded reward claims with
one mandatory exact funded XOR payment, and peer rebinding. Its Rust-authored fixture is
`fixtures/validator_staking/norito_v1.tsv`, with generations and authorizations of
BLS-normal and ML-DSA-65 committees; the consumer tests refuse its `refused_*` rows
and also reject truncated records, malformed peer bindings, empty or all-zero signatures,
invalid withdrawal hash widths or markers,
retired reward-plan layouts, malformed beneficiary account IDs, invalid fee custody
and noncanonical quantity decimals. Monetary plans require a positive activation
height and a slash amount no greater than the declared exposure. This structural codec
does not verify signatures, custody, or committee activation.

The enrollment handle's explicit `abandon` action permanently closes an unused enrollment
before runtime handoff and returns `KagemushaWalletEnrollmentAbandonmentV1`: `localAbandoned`
when no enrollment marker existed (nothing to submit; the slot is terminal and no key is ever
generated or adopted under it), or `abandonment(frame)` with the exact retained signed frame,
which the holder's account submits until its finalized inclusion is authenticated. A fresh
enrollment with a new challenge, slot and key may start as soon as `abandon` returns. Native
refuses once Bootstrap is selected. Closing the handle only releases ownership. Abandon output is published
before an immutable digest selection, and nothing is returned until both are durable; a missing
selected original is refused. Recovery may complete a missing selection for a present valid
original. This local mechanism does not establish protection against complete filesystem rollback.
