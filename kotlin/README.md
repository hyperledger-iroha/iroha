# Iroha Kotlin SDK

The canonical JVM/Android SDK for Kotlin and Java applications using Iroha 3.

Java-source runtime consumer tests live in `core-jvm/src/test/java` and exercise
this implementation directly. Both Kotlin and Java compilation enforce JDK 8
APIs using the JDK 21 toolchain. Run the Norito consumer suite with:

```sh
./gradlew :core-jvm:test --tests 'org.hyperledger.iroha.sdk.norito.*' --console=plain
```

Account and public-key admission requires the ABI-34 `connect_norito_bridge`
native library. `nativeValidateAccountAddressCanonical` checks the exact 50-byte
account ID. A single-key ID may name any nonzero curve byte because its digest
is opaque. Construction from a controller checks the policy and admits each
key through `nativeAdmitAccountPublicKey` before deriving the ID.
Parsing an ID alone establishes no control over the account. Missing native
admission returns `ERR_NATIVE_BRIDGE_UNAVAILABLE`; account literals must be exact
I105 strings without surrounding whitespace. For host tests, set
`IROHA_NATIVE_LIBRARY_PATH` to the absolute directory containing the freshly
built bridge. Android packages the bridge through the generated native artifact
pipeline described in `CLAUDE.md`.

`ParliamentApiV1.Proposal.fromJson` validates all 18 SCCP action bodies and the
exact ordered subject-revision set. It checks numeric and network bounds,
duplicate registration destinations and the joint parameter constraints before
a proposal can be drafted. `release_stranded` uses the native account codec for
its recipient. The node still authenticates live network identity, authority,
committee/bootstrap evidence and committed state at admission and enactment.

`HttpClientTransport.draftAnonymousParliamentInstructionV1` takes a
`ParliamentApiV1.AnonymousDraft` kind, public instruction JSON, the corresponding
compact Norito frame from the wallet (for enrollment, `registration.nrt`) and
canonical account authentication. The SDK checks the wire ID and the exact
bytes before returning a draft. Runtime upgrades use their own signed creator.
Keep voter secrets local. Choices and tallies are public, and the network
origin may be visible.

`AnonymousBallotToriiClientV1` (from `HttpClientTransport.newAnonymousBallotToriiClientV1(ballotExecutor)`)
covers the three anonymous Parliament routes
(`specs/parliament_private_ballot_design.md` sections 6 and 12.3).
`submitAnonymousBallot` posts a wallet-produced canonical envelope frame
(at most 262,144 bytes) to `/v1/gov/anonymous-ballots` over HTTPS with
`Content-Type: application/x-norito`. It omits all configured headers and
canonical authentication and bypasses account observers and telemetry.
An empty `202` means the node handled the ballot. Check the public board
for inclusion. `getAnonymousBallotBoard` (64-byte scope,
1 MiB bound) and `getAnonymousParliamentAttempt` (32-byte id, 16 MiB bound) are
public reads returning raw canonical Norito bytes. Both use the Norito
media type in `Accept` and omit all configured headers. All three requests
set `Accept-Encoding: identity`. Development HTTP requires explicit opt-in
and exact `localhost`, a loopback literal or an RFC 1918 IPv4 literal.
The factory rejects the account executor and shared OkHttp connection pools.
Use `AnonymousBallotToriiClientV1.builder()` for a client with its own default
executor. An injected executor must use a separate connection pool and
omit cookies, credentials and identifying telemetry. A borrowed OkHttp
client must also have no cookie jar or cache. Executors must honor the
65,536-byte `maximumErrorResponseBytes` cap. An unreadable or oversized
refusal keeps its status and any valid `Retry-After` with no code. Only
intact UTF-8 JSON served as `application/json` or a valid Norito error
envelope can supply a stable code to `AnonymousBallotToriiExceptionV1`.

`HttpClientTransport` signs seven economic reads and returns each record as the
exact Norito bytes Torii sent: `getEconomicFacilityWireV1`,
`getEconomicMandateWireV1`, `getEconomicOrderWireV1`,
`getEconomicReceiptWireV1`, `getEconomicPetitionWireV1` (facility, then case),
`getEconomicParticipationWireV1` and `getOwnEconomicParticipationWireV1`. Each
ID is 64 lowercase hexadecimal digits and a response is at most 32 KiB. Before
completing, the client checks the record type, checksum, network and requested
IDs, and the signing account for the facility read and the own participation
read. Keep these two records private. The facility record says how much income
the facility holds for that account. Absence and withholding are part of the
[record](../crates/iroha_data_model/src/governance/economics/reads.rs). The
reads do not follow redirects or retry, and a successful read establishes no
financial authority.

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
height and a slash amount no greater than the declared exposure. Decoding preserves exact
Norito bytes but does not verify signatures, custody, or committee activation.
Unsigned 64-bit fields retain their complete wire bits in `Long`, including
staking-plan expiry heights; compare them as unsigned values. Collection and
byte-array access returns copies, preserving the original decoded record.

`UpdatePlainConvictionInstruction` exposes the public standalone ballot's
choice-free conviction update to Kotlin and Java callers. It emits the registered
`iroha.instruction.v1::governance::UpdatePlainConviction` Norito frame with exactly
`referendum_id`, `owner`, `amount`, and `duration_blocks`. Construction and
transaction encoding reject direction fields, noncanonical selectors, account
addresses, quantities, durations, and malformed frames. The focused
`UpdatePlainConviction*` Kotlin/Java-source tests compiled on 2026-09-24, but
execution still requires a same-source ABI-34 native bridge for account
admission. This SDK slice does not establish Rust fixture parity or complete
private standalone elections.

## Quickstart: Torii collections and event filters

Every Torii collection (`specs/torii/collection_queries.md`) is read with one
query language and returns one page envelope. `HttpClientTransport` exposes the
collections: `domains`, `accounts`, `assetDefinitions`, `nfts`, `rwas`,
`subscriptionPlans`, `subscriptions`, `contractActivity`, `contractEvents`,
`repoAgreements`, `accountAssets(accountId)`, `accountPermissions(accountId)`, `accountHistory(accountId)`, `uaidManifests(uaid)`, `assetHolders(definitionId)`,
`transactions` and `accountTransactions(accountId)`. Each one has `page(query)` (one page),
`iterate(query)` (a lazy iterator that follows `next_cursor`; `close()` cancels
the request in flight), `pages(query)` and `fetchAll(query)` (every page,
asynchronously; cancelling the future stops paging). Requests use
`POST <collection>/query`.

```kotlin
import java.net.URI
import java.util.concurrent.CompletionException
import org.hyperledger.iroha.sdk.client.ClientConfig
import org.hyperledger.iroha.sdk.client.HttpClientTransport
import org.hyperledger.iroha.sdk.client.ToriiApiException
import org.hyperledger.iroha.sdk.client.stream.EventFields
import org.hyperledger.iroha.sdk.client.stream.ToriiEvent
import org.hyperledger.iroha.sdk.client.stream.ToriiEventListener
import org.hyperledger.iroha.sdk.client.stream.TransactionEventStatus
import org.hyperledger.iroha.sdk.query.field
import org.hyperledger.iroha.sdk.query.listQuery

val client = HttpClientTransport.createDefault(
    ClientConfig.builder().setBaseUri(URI("https://taira.sora.org")).build(),
)

// One page: filter, sort and page size.
val query = listQuery {
    filter((field("owned_by") eq alice) and (field("alias_binding.bound_at_ms") gt 0))
    sort("-alias_binding.bound_at_ms,id")
    limit(50)
}
val page = client.assetDefinitions.page(query).join()
page.items.forEach { println("${it.id} ${it.alias}") }

// Everything, following next_cursor; quantities are exact BigDecimal values.
client.accountAssets(alice).iterate().use { balances ->
    for (balance in balances) println("${balance.asset} ${balance.quantity}")
}

// Errors carry Torii's envelope: status, code, message and details.
try {
    client.nfts.page(listQuery { filter("owned_by == \"x\" && quantity > 1") }).join()
} catch (failure: CompletionException) {
    val error = failure.cause as ToriiApiException
    println("${error.status} ${error.code} ${error.message} field=${error.field} hint=${error.hint}")
}

// Event streams use the same grammar over event fields; payloads decode to typed events.
client.newEventStreamClient().subscribe(
    (EventFields.TX_HASH eq txHash) and EventFields.TX_STATUS.isIn("Approved", "Rejected"),
    object : ToriiEventListener {
        override fun onEvent(event: ToriiEvent) {
            if (event is ToriiEvent.Transaction && event.status == TransactionEventStatus.REJECTED) {
                println("${event.hash} ${event.rejectionCode} ${event.rejectionReason}")
            }
        }
    },
)
```

Java uses the same API: `Filter.field("owned_by").eq(alice).and(...)`,
`ListQuery.builder().filter(filter).sort("-quantity,id").limit(50).build()`,
`client.domains().page(query)`, and try-with-resources around
`client.domains().iterate(query)`.

Explorer feeds also use the shared collection contract through `explorerAccounts`,
`explorerDomains`, `explorerAssetDefinitions`, `explorerAssets`, `explorerNfts`,
`explorerRwas`, `explorerBlocks`, `explorerTransactions`, `explorerLatestTransactions`,
`explorerInstructions`, and `explorerLatestInstructions`. Rows are `JsonObject` values.
All eleven feeds follow opaque cursors in fixed bounded order; they reject sort,
aggregate, and exact-total controls. Empty pages can still carry `nextCursor`.

- `toString()` of a `Filter` is the canonical text (`owned_by = "alice" and
  quantity >= "10.5"`) and `toJson()` the JSON form; `Filter.parse(text)`
  validates text locally and reports the line and column like Torii. A string
  passed to `filter(...)` is sent unchanged.
- Literals are exact: integers that fit `u64`/`i64` are numbers, `BigDecimal`
  and wider `BigInteger` values become decimal strings. There are no `double`
  overloads.
- Typed rows keep the complete JSON in `row.json`; only the identity fields
  (`id`; `account_id`, `asset`, `scope` and `quantity` for balances) are
  non-null. Use `collection.json()` for `select` projections and aggregates
  (`AggregateSpec`), whose items are plain JSON objects. Torii executes each
  collection query once over the caller-visible global state. For collections
  that support totals and `POST` aggregates, visible rows contribute exactly once
  even when they span several dataspace routes.
- Object and array literals (only valid against `metadata.<key>`) exist only
  in the JSON form. `POST` bodies always carry tree filters as JSON; GET
  parameters (`toQueryPairs()`) and event-stream filters reject them.
- Failures complete the futures (or throw from the iterator) with
  `ToriiApiException`; query errors use `invalid_filter`, `invalid_sort`,
  `invalid_select`, `invalid_aggregate`, `invalid_limit`, `invalid_cursor`,
  `invalid_include_total` and `invalid_query`. Malformed responses raise
  `ToriiProtocolException` (`invalid_response`). Client-side validation raises
  `ListQueryException` with the same `code` before anything is sent.
- Transaction history (`transactions`, `accountTransactions(id)`) is read
  newest first by (`block_height`, `block_index`) and rejects `sort`,
  `include_total` and `aggregate` (`invalid_sort`, `invalid_include_total`,
  `invalid_aggregate`). Each page scans a bounded slice of history, so a page
  can hold fewer than `limit` rows, or none, and still have a `next_cursor`;
  `iterate` and `fetchAll` keep following it until it is `null`. Bounds on
  `block_height` in the filter's top-level `and` also bound the scan
  (`(field("block_height") gte 1200) and (field("result_ok") eq true)` reads
  only that range). `asset_ids` and `asset_definition_ids` are lists matched
  element-wise: `=`/`in` match when any element matches, `!=`/`not in` when
  none does.
- Collection reads are public. Set `ClientConfig.Builder.setCanonicalAuth(...)`
  (with a `LocalSigningContext`) to sign them, which widens visibility into
  restricted dataspaces, or sign one collection with `signedBy(auth)`.
  Signed requests need HTTPS; for a local devnet,
  `setAllowLocalDevelopmentHttp(true)` admits plain `http` to localhost, loopback IPs,
  and private IPv4 addresses at the configured origin.

## Local confidential proofs

`ConfidentialProver` owns the spend key in native Core and selects the canonical
transfer/full-redemption/change relation and key automatically. Supply typed
`NetworkId`, a canonical asset-definition address, one or two actual input
notes, and an authenticated tree root. `ConfidentialTreeEvidence.Paths` needs
one 16-level path per actual input; a one-note spend needs no dummy path even
when the tree is full. `ConfidentialNoteCommitment.derive(asset, amount, rho,
ownerTag)` derives a commitment without retaining a spend-key opening.

Run proving on your application's background executor; the methods block:

```kotlin
ConfidentialProver.create(networkId, assetDefinitionId, spendKey).use { prover ->
    val proof = prover.proveUnshield(
        ConfidentialTreeEvidence.Paths(root, listOf(inputPath)),
        listOf(ConfidentialInputNote(amount, rho, diversifier, leafIndex)),
        publicAmount = amount,
    )
    // Public local proof material; choose an implemented protocol admission path separately.
}
```

Proving consumes and closes the note/tree owners on success and failure.
`close()` rejects future jobs; work already accepted by the native owner can
finish. Caller-owned arrays, immutable amounts and other JVM copies remain the
application's responsibility. The proof does not submit a transaction, authorize
value movement, or establish network activation.

Persist the private change opening securely before proving consumes its
`ConfidentialChangeNote` owner. Once the change commitment has an authenticated
leaf index, reconstruct the saved opening and convert it to a later input:

```kotlin
val input = ConfidentialChangeNote(savedAmount, savedRho).use { restoredChange ->
    restoredChange.toInput(authenticatedLeafIndex)
}
// Supply input with authenticated tree evidence to a later proving operation,
// which consumes it; close input yourself if you abandon that operation.
```

Conversion uses Core's default change diversifier, which may differ from the
original input note's diversifier. It copies the opening into an independent
owner; closing the restored change leaves the new input intact. Conversion does
not authenticate the supplied index or establish membership. Do not use a
placeholder leaf index before the commitment has been located and authenticated.

With a same-source rebuilt bridge in `IROHA_NATIVE_LIBRARY_PATH`, run
`./gradlew :core-jvm:confidentialRedemptionExample --console=plain` for a disposable
wallet using operating-system randomness. Native JNI checks are
`./gradlew :core-jvm:test --tests '*ConfidentialProverNativeTests' --console=plain`;
missing exports fail. JVM host evidence does not qualify an Android device or
replace the native AAR packaging/provenance checks below.

## Private Kaigi calls

`KaigiPrivateCallsV1` builds each private action from certified call state. The
native bridge derives the public outputs, proves the action and verifies the proof
before the builder returns. Proving blocks, so run it on a background executor.

```kotlin
KaigiBlindingV1.generate().use { blinding ->
    savePrivately(blinding.exportCopy()) // leaving needs the same opening
    val participation = torii.getKaigiCallParticipation(callId, canonicalAuth).join()
    val join = KaigiPrivateCallsV1.join(participation.callState(hostId), blinding)
}
```

`torii` is an `HttpClientTransport`. Its read is signed by the account and returns only
that account's standing. A missing call fails with `ToriiApiException` status 404 and a
refused signature with 401 or 403. An account that was rekeyed also passes the identity
it was created with. Without it the read is refused, and the exception carries the
account that the answer named as `namedAccountId`: the call knows this member as that
account; pass it as the original account if it is a former ID of yours.

`create`, `leave`, `end` and `recordUsage` work the same way; only a first join needs the
`hostId` from the invitation. When `KaigiStaleStateV1.fromRejection` recognizes a
rejection, the call changed after the proof was made: read the participation again
and build a new instruction. Every other refusal is a `KaigiProofExceptionV1` with a
stable `KaigiProofErrorCodeV1`.

## Typed Kaigi calls

`KaigiSessionCallsV1` builds the instructions that typed calls add: `setMediaKey`,
`withdrawMediaKey`, `setTariff`, `fundUsage`, `topUpUsage`, `claimUsage`, `refundUsage`
and `prune`. A member pays by opening a deposit and signing vouchers for the service it
received; the host claims with the newest voucher. A closed call stays readable for its
members for seven days; the ledger refuses `prune` until then.

A member pays from what Torii answers: read the call, show its tariff to the person, open a
deposit with exactly that tariff and instance, then read the serial number that the vouchers
name.

```kotlin
val view = torii.getKaigiCall(callId).join()
val tariff = requireNotNull(view.tariff) // null until the host has set it
confirmPrice(tariff) // the person agrees to exactly this tariff
val call = view.callInstance()
KaigiVoucherKeyV1.generate().use { key ->
    savePrivately(key.exportCopy()) // every voucher of this deposit needs the same key
    submit(KaigiSessionCallsV1.fundUsage(call, tariff, key, "12.5"))

    val paying = torii.getKaigiCallParticipation(callId, canonicalAuth).join()
    val serial = requireNotNull(paying.deposit).serial
    val voucher = key.sign(KaigiUsageVoucherBodyV1(call, paying.originalAccountId, serial, servedMs))
    sendToHost(voucher.frame())
}
```

A lying node gains nothing, because the ledger refuses a deposit whose tariff or instance
differs from the stored one. A voucher with a wrong serial or instance pays nothing.
`callInstance()` refuses a call that is not typed. `setMediaKey(callId,
KaigiMediaKeyIdV1.of(mediaPublicKey))` names a member's media key. This SDK does not carry
encrypted media: it has no handshakes, rooms or certified roster reads.

## Artifacts

Not published to Maven Central yet. Build locally and consume via `mavenLocal()`.

| Artifact | Type | Description |
|----------|------|-------------|
| `org.hyperledger.iroha.sdk:core-jvm` | JAR | Pure Kotlin/JVM models, codecs, cryptography, clients and peer carriers |
| `org.hyperledger.iroha.sdk:client-android` | AAR | Android keystore, device telemetry, IrohaKeyManager, shared JNI bridge for ML-DSA-65 signing |
| `org.hyperledger.iroha.sdk:kagemusha-wallet-android` | AAR | KAGEMUSHA wallet Android platform handle (payment-key Keystore adapter and custody backup rules) built on `client-android` |

### Consumer usage

```kotlin
// build.gradle.kts (consumer project)
repositories {
    mavenLocal()
}

// Pure JVM — business logic modules, JUnit tests, server-side
implementation("org.hyperledger.iroha.sdk:core-jvm:0.1.0")

// Android client
implementation("org.hyperledger.iroha.sdk:client-android:0.1.0")

// Android KAGEMUSHA wallet platform handle
implementation("org.hyperledger.iroha.sdk:kagemusha-wallet-android:0.1.0")
```

### Wallet custody backup obligations

`kagemusha-wallet-android` merges `android:allowBackup="false"` and exclude-only
`android:dataExtractionRules` / `android:fullBackupContent` resources into the host
application. A full-data restore that reaches an app without its own backup agent
clears its data, including `no_backup` custody files, and its Keystore keys, so the
wallet's backup and device-transfer set must stay empty. A host that declares
`allowBackup="true"` gets a manifest-merger conflict. Host apps must not override
these attributes (`tools:replace` / `tools:remove`), must not ship resources named
`kagemusha_wallet_v1_data_extraction_rules` or `kagemusha_wallet_v1_full_backup_content`,
and must not declare a backup agent. `KagemushaWalletAndroidPlatformV1.create(context)`
refuses below API 26, with backup allowed, with a backup agent, with non-exclude-only
rule resources, or with a device-protected context. On API 26–30 a null key lookup stays
unknown and initial generation needs Native's one-shot fresh-slot grant. It cannot detect
a replaced rules attribute. The handle's only public operation, `enrollmentEvidence`,
exports the E5 chain of the native-selected payment key with the adapter's own pre-E5
check; only the Rust provider's role-checked signers reach the payment key through it.

The Android storage adapter retains an immutable 32-byte `KGMROOT1` witness for
the custody root in the Context-owned credential-encrypted `no_backup` namespace.
Reopening requires its exact shape, magic, root inode and UID/GID. The recorded
initial mount device is an observation because stock Android can renumber mount
devices across restarts or OS updates; reopening never rewrites that witness.
All device/inode comparisons between live paths and open descriptors, private
ownership and single-link checks remain required. This local fence is not an
independent rollback anchor and does not replace Native key, custody, proof or
replay validation. This follows the normal-update durability and stock-OS scope
in [the single design, §1.2–2.1](../specs/kagemusha_single_design_proposal.md#12-scope-of-durability).

### Android Keystore existence decisions

`KeyStore.containsAlias`, `getEntry`, `aliases`, `isKeyEntry` and `getCertificate*`
report every Keystore error as an absent alias (AOSP `AndroidKeyStoreSpi`), and
generating under an occupied alias replaces its key (keystore2 `rebind_alias`;
keystore1 deletes the alias first). `client-android` therefore decides existence
only through `KeyStore.getKey(alias, null)`: a key is present, null is absent and
any throw stops the call. Only keystore2 (API 31+) makes that null definitive, so
`SystemAndroidKeystoreBackend` refuses below API 31. There `KeystoreKeyProvider.maybeCreate`
returns null, so `IrohaKeyManager.withDefaultProviders` keeps only its software provider. On API 31+
`IrohaKeyManager.generateOrLoad` stops instead of generating when the Keystore cannot
answer. No key is deleted or regenerated in response to a Keystore error.

### Attestation command

The `tools` application verifies collected Android key evidence using the pure
`core-jvm` attestation verifier. `client-android` owns device/key provisioning.
Run `./gradlew :tools:test :tools:installDist --console=plain`, then
`tools/build/install/iroha-attestation/bin/iroha-attestation --help`.
The repository launcher `scripts/android_keystore_attestation.sh` builds and
invokes that same command. Trust roots, challenge, alias SPKI, snapshot hash and
evaluation time are explicit command inputs. Bundle metadata supplies no trust.
The tool emits a verified JSON record; shared fixture tests are host evidence,
not physical StrongBox qualification.

### Automatic native acceleration

`org.hyperledger.iroha.sdk.gpu.Accelerators` is shared by Kotlin and Java
callers. Construct it with an explicit `Backend`, `disabled()`, or
`loadNative(absoluteLibraryPath)`. Its five batch operations validate dimensions
and canonical BN254 limbs and own their inputs and outputs. The native bridge
selects qualified acceleration automatically and recomputes through the CPU path
when the device declines or fails. `status` describes CUDA availability; it does
not determine whether an ordinary operation succeeds. A disabled or injected
backend may return null when it declines a batch. Native resource errors remain
visible. See the [native bridge contract](../specs/sdk/android/gpu_operator_guide.md)
for artifact and qualification requirements. Ordinary native parity tests do not
qualify CUDA hardware; the JNI completion-receipt gate remains open.

### JNI declaration and export checks

Run `scripts/check_kotlin_jni.py` from the repository root after compiling all
three SDK modules and rebuilding `connect_norito_bridge`. Supply every main
class output with `--classes MODULE=DIR`, where MODULE is `core-jvm`,
`client-android`, or `kagemusha-wallet-android`, and supply the library with
`--library PATH`. `--report PATH` writes the inspected class/library hashes and
method descriptors after a successful check. `--help` describes the arguments.

For Android release inputs, add `--platform android --android-abi arm64-v8a`
(or `armeabi-v7a` or `x86_64`), `--symbol-tool PATH`, `--symbol-tool-sha256 SHA256`,
`--symbol-tool-size-bytes SIZE`, and `--inspection-output NEW_DIRECTORY`.
The tool path must be the canonical absolute reviewed NDK `llvm-nm` executable;
the checker verifies its exact hash, size and file identity around the fixed
dynamic-export inspection. The library must match the selected ABI: ARMv7 uses
ELF32/machine40; ARM64 and x86_64 use their corresponding ELF64 identities.
The fresh output directory retains the actual argv, clean
environment, stdout, stderr and result before file-drift checks, including
failed attempts. Host mode discovers platform tooling and reports that
inspection as unpinned. Neither mode executes native code.

The check reads class files without reflection or class loading. It requires
JDK 8 bytecode and Kotlin-owned native declarations, checks explicit signing
context and the closed privacy surface, and rejects missing or undeclared JNI
exports, including duplicate implementation namespaces. JNI names follow the
[JVM native lookup rules](https://docs.oracle.com/en/java/javase/21/docs/specs/jni/design.html#resolving-native-method-names).
Matching export names does not prove argument types, receiver semantics, source
build provenance, native execution, or device behavior. Those remain separate
release checks. The bridge no longer exports duplicate `org.hyperledger.iroha.android`
implementations; the Java SDK declares no JNI methods and delegates its native calls
to these Kotlin owners. This strict export check is not yet a passing release gate.

Android managed consumers run with
`./gradlew :client-android:testDebugUnitTest :kagemusha-wallet-android:testDebugUnitTest`.
The `:client-android:testDebugHostNative` task separately executes all tagged
Kotlin and Java consumers against the rebuilt host library in the
required, absolute `IROHA_NATIVE_LIBRARY_PATH` directory. Missing libraries
fail before execution; a missing native capability fails the test. Its results
are never reused from Gradle's test cache. This host JNI task does not qualify
Android native artifacts, StrongBox, or physical devices.
It covers the software key manager, explicit chain-context codecs, and shared
SoraFS reference validators through the current canonical Kotlin/native API.

The wallet module has separate managed platform, payment-key and backup-rule tests
and `:kagemusha-wallet-android:testDebugHostNative`, using the same explicit host
library requirement. Its native checks cover malformed intake, closed handles,
exact failure results and refusal to open without authenticated proof artifacts.
They also verify ML-DSA-65 exchanges end to end: genuine issuer authorizations,
requests and payments are accepted for the enrolled role, and a wrong signer,
policy, role, length or preceding request is refused. They do not establish a
working monetary provider, successful wallet operation, Android native artifact or
physical-device qualification.

Trusted embedding-app native startup calls the Rust bridge's `start_native_wallet`
with independently provisioned installation pins, authenticated genesis, the signed
complete producer graph and exclusive provider/original store. Kotlin receives an
opaque `KagemushaWalletRuntimeV1` handle. `begin` carries only original credential,
Enrollment CertificateSet, AccountId and asset-scope frames and the account's 32-byte
Ed25519 key, which Native checks against the account before it retains or uses it; the
existing Ed25519 account signs its fresh native challenge. `finish` takes the same key and
the signature and admits the shared wallet owner. A refused key or signature keeps the
same pending challenge and runtime custody, and a repeated begin returns that challenge;
closing the pending challenge cancels it. `cancelPendingOpen` handles an
interrupted begin response, and `retryOpenCompletion` recovers the same live
admitted handle after interrupted finish delivery without reauthorization. Foreign callers provide no trust
pins, proof verdicts or payment-key replacement.

Native artifact builds select their application release authority with the paired
public inputs `MOBILE_SDK_WALLET_RUNTIME_AUTHORITY` and
`MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX`. The authority is exactly
`boi-taira-v1`, `boi-taira-v2`, `cbsi-release-v1` or `application-release-v1`.
Android encodes the BOI v2 authority with tag 5 and retains the v1 manifest signature domain.
Only the selected public key is used at installation. The key is the independently selected,
nonzero lowercase Ed25519 public-key hex. Provenance retains
`wallet_runtime_authority` and `wallet_runtime_trust_ed25519_hex`, and the embedding
app verifies its exact product selection. Every task that compiles the Android native
bridge requires both, for example `:client-android:buildNativeLibs` and
`:client-android:assembleRelease`. Without them Gradle stops before compiling because
`walletRuntimeAuthority` and `walletRuntimeTrustPublicKeyHex` have no configured value.
Supplying one alone, or an empty or unknown value, fails at configuration. Managed unit tests need
neither input. A host bridge built directly with Cargo may omit both; Native original
installation is then unavailable in that library.
This build selection supplies no runtime or monetary authority by itself;
installation still verifies the product's genuine signed originals and complete
proof inventory through the same wallet engine.

Typed setup and lifecycle APIs retain exact native bytes and expose durable status
separately from fold backlog. Request setup bytes are canonical object
frames; peer transports use Envelope frames. Native `envelope`/`original` conversion
checks the expected kind, native scheme and full-frame bound without monetary
admission. `cancelTimeExchange` discards only the
pending native token and does not update an anchor. Native deployment material and
full real-wallet qualification remain prerequisites for monetary use.

### Java transaction metadata

`JsonValue` is one immutable Kotlin-owned type for both JVM languages. Its
`string`, `number`, `bool`, `nullValue`, and `parse` factories are callable from
Java. Parsing normalizes JSON; signed-wire decoding still rejects alternate
lexical forms. `TransactionPayload` copies metadata and exposes an immutable
map. Use `JsonValue.nullValue()` for JSON null; a Java null value is rejected.

### Transaction identity

Every ordinary `TransactionPayload` requires a nominal, immutable `NetworkId` parsed from the
exact canonical checksummed 32-byte genesis-header hash literal. The Norito codec emits it only as
`TransactionDomain::Network`; the genesis-only domain is not constructible through the SDK and is
rejected while decoding. JSON transaction surfaces use
`"domain":{"kind":"network","value":"<canonical NetworkId>"}` and reject the retired `chain`,
`chainId`, and `chain_id` identity fields. Security-sensitive SDK payloads and canonical HTTP
signatures use this exact `NetworkId`; human-readable deployment labels are display-only and are
never accepted as a signing domain.

`SignedTransactionHasher` computes the first-release external transaction ID
from `TransactionEntrypoint::External` plus the canonical signed
`TransactionPayload`. Authorization signatures and multisig proofs remain in
the submitted `SignedTransaction` wire but do not create alternate IDs for the
same intent. `TransactionPayload.attachments` is the immutable `SignedAttachmentsV1` ordered descriptor and inline occurrence model.
`NoritoJavaCodecAdapter.withProofAttachments` constructs and binds transaction proof carriers;
`orderedIntentProjection`, `orderedIntentDigest`, and `bindAttachmentStatements` expose the canonical
proof-free binding flow. The codec checks occurrence hashes, lengths, order, roles, invocation targets,
carrier public inputs, and statement digests before signing. Adding, removing, or replacing an attachment changes the signature preimage
and transaction ID. The shared Rust corpus in `fixtures/zk/signed_attachments_v1/vectors.json`
pins full payload bytes, carrier options and lane witnesses, explicit account/contract bindings,
and normalized digest preimages. `Executable.IvmProved` carries bytecode, the claimed overlay,
and marked event/gas commitments; `withIvmExecutionProof` binds its single execution carrier.
Its intent projection excludes the generated overlay and output commitments. The eleven generic
privacy submission projections use the current Rust model through `PrivacyNativeBridge`. X.509
keeps its proof-free request unchanged in the ordered intent and binds its statement through the
original `ActionStatementV1`. Both routes require the matching native bridge for canonical bounded
decoding; projection and statement materialization grant no privacy construction admission.
Cryptographic proof verification and state admission remain node responsibilities.

### One-shot signed HTTP requests

Signed transactions, signed queries, transaction batches, and every request carrying an Iroha
nonce are dispatched at most once. The default OkHttp transport does not follow 307/308
redirects or retry connection/status failures. Custom `HttpTransportExecutor` implementations must
honor `TransportRequest.replayPolicy`: only unsigned, bodyless `GET`, `HEAD`, and `OPTIONS` requests
are `RETRY_SAFE`; all other requests are `ONE_SHOT`.

Raw `witness_base64` body authentication is not an SDK surface. Multisig writes must use a
canonical signed transaction or a closed typed signed intent.

`prepareContractCall` requires `ToriiCanonicalRequestAuth` for the same authority
and a configured `LocalSigningContext`. It signs the exact prepare request once
and accepts only the exact canonical contract payload. Keep the returned
payload bytes and quoted fee unchanged when signing and submitting through the
transaction API; submission failures are reconciled by transaction hash.

`prepareContractCall` accepts a draft receipt only when `payload_digest_hex` is
the exact lowercase BLAKE3-256 digest of the canonical UTF-8 JSON request
payload. An omitted payload hashes the empty byte sequence; noncanonical hex or
a digest mismatch fails closed before the draft is returned.

The canonical transaction payload has nine fields: domain, authority, creation
time, executable, TTL, nonce, fee payment, metadata, and attachments. Retired
admission fields or extra binary slots are rejected, including with a matching
recomputed payload hash. Sign the verified payload without changing any signed field.

Canonical request builders keep I105 as the semantic SDK identity but emit its lowercase
canonical-hex address in `X-Iroha-Account`, which is safe on strict ASCII HTTP stacks. Active
canonical ASCII aliases are emitted unchanged. Signed JSON `account_id` fields retain the caller's
exact canonical spelling: I105 remains I105, and a canonical body-auth alias remains unchanged.
Alias inputs must already use the exact canonical `label@dataspace` or
`label@domain.dataspace` lowercase-ASCII shape. The signer applies only bounded
structural preflight; Torii remains authoritative for UTS-46, active bindings,
and controller verification.
The first-release signing domain is an exact genesis-derived
`hash:<64 uppercase hex digits>#<4 uppercase CRC-16 digits>` `NetworkId` whose decoded 32-byte
value carries the V1 marker bit. Canonical nonces contain 1--256 visible ASCII bytes. Methods are
non-empty ASCII HTTP tokens of at most 32 bytes, and URI signers require an exact root-relative
ASCII raw path of at most 64 KiB; absolute inputs must be hierarchical HTTP(S) URIs with an
authority and no fragment.

Sora VPN receipt submission returns the native `SettleVpnLease` instruction
with exact status `settlement_pending`. That status remains provisional until
the instruction commits; only a receipt read from committed WSV state uses
`settled`. The parser also retains the exact `disconnected`, `expired`, and
`replaced` lifecycle values.

The active RAM-LFE backend uses HKDF-SHA3-512. The authenticated owner sends a
normalized input and a fresh private 32-byte nonce to Torii. Torii sees that input.
`RamLfeExecuteResponse` carries the opaque output and execution receipt. Both BFV
profiles remain diagnostic only. Reading their metadata does not enable encrypted
evaluation.

Select the active policy independently before calling
`RamLfeExecuteResponse.verifyResolverSignature` or
`IdentifierResolutionReceipt.verifyResolverAttestation`. The latter also requires
the intended network. Both use the native bridge to check a pure ML-DSA-87
signature over the statement domain, a zero byte and the complete compact
Norito payload. They fail closed if the bridge is unavailable. The resolver and
opening keys must both be ML-DSA-87. For `phone#retail` an independent ML-DSA-87
attestor signs `PhoneRetailCanonicalityPayloadV1.attestationMessage()` with an empty
FIPS context and no prehash. Torii and Core check the original opening, phone
attestation and ledger state separately. Resolver verification alone grants no
claim or account authority.

Identifier resolve/claim-receipt and RAM-LFE execute/receipt-verify calls require a per-call
`ToriiCanonicalRequestAuth` and `ClientConfig.localSigningContext`. The auth context accepts a
`RequestSigner` callback; applications retain ownership of software, hardware, or remote keys.
The caller's request signature is separate from the resolver attestation.
Use `RequestSigner.ed25519(privateKey)` for an Ed25519 caller. The SDK builds the exact
canonical message, rejects empty, all-zero or oversized callback signatures, and propagates
signing failures without retrying. Auth contexts do not expose private-key properties.
Every auth context also carries the signer's canonical public-key bytes without an algorithm
tag, which each request sends in `X-Iroha-Public-Key` next to the signature
(`specs/account_id_commitment.md` section 6.3); the key is never derived from the account.
The three-argument `ToriiCanonicalRequestAuth(accountId, signer, publicKey)` generates a
fresh timestamp and nonce for every request. An explicit `timestampMs`/`nonce`
pair is single-use: a second signing attempt fails locally with
`IllegalStateException` instead of sending a replay that Torii would reject.
The transport signs the exact
POST path and body once and rejects caller-supplied canonical headers. The identifier
policy owner authenticates the request. The claim-receipt path identifies the
beneficiary, who can differ from the owner.
For a local development node, call
`ClientConfig.Builder.setAllowLocalDevelopmentHttp(true)` to allow http only when the base URL host is
loopback (`127.0.0.0/8`, `::1`, `localhost`) or a private IPv4 address (`10.0.0.0/8`, `172.16.0.0/12`,
`192.168.0.0/16`), which covers the Android emulator alias `10.0.2.2` and devices on the same local
network; all other http hosts stay refused. The option is off by default and is meant for development
builds only. The request must keep the configured scheme, host and effective port. This opt-in
also applies to Torii routes that normally require HTTPS explicitly, credentialed transaction
submission and status reads, and the RPC, confidential-asset, subscription, DA, private-settlement
and HTTP event-stream clients created from the configuration or transport. These clients' standalone
builders expose the same default-off option. Request signatures, response verification, and
redirect/replay restrictions still apply. WebSockets and SoraFS gateways retain their separate
secure-transport requirements. Android applications must also allow the development destination
in their debug cleartext/network-security configuration; this SDK option does not override it.

Nearby's `IrohaPeerNearbySessionV1` owns the authenticated IPM1 boundary for Kotlin and Java.
`seal` accepts an `IrohaPeerWireMessageV1`; `open` returns a verified message for the session's
profile. Ciphertext authentication and complete IPM1 decoding must succeed before the receive
sequence advances. Encode the encrypted record for the Android radio transport and decode it
before calling `open`. Temporary plaintext buffers are wiped, and closing the session destroys
its owned keys. Radio/device lifecycle qualification is separate from the host protocol tests.

Nexus app requests and results are immutable values. `buildTransferDraft` resolves an omitted
`ttlMs` to 100,000 ms. The returned draft input records the exact creation time and lifetime
used for signing, including automatic defaults. Constructors snapshot keys, payloads,
metadata and scopes; byte accessors return owned copies and collections reject mutation.
`NexusSignableTransaction(payloadBytes, authority, signingPublicKey)` derives `payloadHashHex`
from its exact owned payload. SORA Nexus uses only the canonical `ed25519` algorithm. Create a new
value to change authority or signing context. Transfer receipts snapshot nested JSON status
and bind their hash to the exact signed transaction; admission alone does not establish Applied.

After a Nexus submission attempt, `NexusAppError.transactionHashHex` identifies
the local transaction to reconcile, even when the response was lost or carried
a different hash. Check that identity before signing a replacement. The hash
alone does not prove admission. A delegated client must return HTTP `202`
without a rejection code. When final status is requested, the facade checks
and retains the same global, state-resolved `Applied` observation. Status observers
receive immutable snapshots, even if a delegated client reuses a mutable map for
its final result. The facade ignores retained callbacks after the wait has ended.
The polling budget starts after admission and includes time spent inside the delegated
waiter. The facade cancels a pending future on timeout and discards a late
result if the waiter blocked before returning its future.
An interrupted caller skips dispatch if the interrupt is already set. During
an admission or status wait, interruption stops the local wait and preserves
the thread's interrupt flag. A submission may already have reached Torii.
Reconcile the local hash before deciding whether to submit again.

Cancelling a transaction submission future asks the transport to cancel its
active capabilities check or POST. Cancellation observed before dispatch,
including in a request observer, prevents the POST. After dispatch, cancellation
leaves the outcome uncertain. Retain the local hash for reconciliation.
The capabilities check and all four submission forms reject redirects,
conflicting response URLs and success responses carrying a rejection header.
Pipeline submissions and status reads accept a base URI with a path prefix.
They reject a base query or fragment before dispatch, because either would
prevent the pipeline route from reaching the server as part of the path.
These calls set their own `Accept` header, and submissions also set `Content-Type`.
Omit those headers from the client defaults.

If `submitTransaction` cannot obtain an authoritative admission result, it fails with
`AmbiguousTransactionSubmissionException`. Use its `hashHex` or `reconcileWith(client)` to query
pipeline status. An external binary submission requires HTTP `202` and exactly one each of
`x-iroha-entrypoint-hash` and `x-iroha-signed-transaction-hash`, both equal to the local hash.
Missing or conflicting identities, contradictory rejection codes, redirects, and a reported
final URI that conflicts with the submission URI leave admission ambiguous. This also
applies to HTTP errors from a redirected or different destination and to missing, invalid
or informational HTTP statuses.
This transport returns the receipt body as raw bytes. It does not verify the receipt's
hash fields or authenticate its signer. Other non-ambiguous HTTP responses fail with
`TransactionSubmissionHttpException`, retaining the hash, status, reject code and bounded
response detail. Never resend the same signed bytes. `RetryPolicy` applies only to
caller-managed replay-safe reads, and configured pending queues are explicit local staging:
submission neither fills nor drains them.

If an `HttpClientTransport` failure observer throws, the original error remains
available to the caller and to subsequent observers. Observer failures are
attached as suppressed exceptions. A request or status observer that aborts a
poll completes the wait exceptionally even when its deadline is disabled.

Within one JVM, handles to the same file or directory coordinate enqueues and drains.
Both queues decode the whole batch before removing records, so a read or decode failure
leaves the batch available for recovery. The file queue separates a complete final
record missing its newline before appending. An incomplete tail blocks the append and
leaves the file intact. The directory queue writes to a temporary file and requires
an atomic move in the same directory to publish a complete record. Published names
use `pending-`, exactly 20 ASCII decimal digits and `.bin`. The queue rejects alternate
numeric spellings to keep each sequence unambiguous. Use a single process per backing
path. A crash or an I/O failure can still interrupt removal of multiple files.

Public pipeline status contains only the canonical transaction hash—exactly
`[0-9a-f]{63}[13579bdf]`, including the Iroha `HashOf` marker—closed status kind,
optional positive `u64` block height, read scope, and resolution source. A state-resolved
`Applied` requires a height. Queue and cache observations of `Applied` may omit the height
and remain pending. The parser rejects fractions, exponent notation, and out-of-range heights.
It also rejects diagnostic or rejection text, trigger completions, batch outcomes, unknown
kinds, and noncanonical metadata. Status scope is exactly `local` or `global`. The SDK rejects
`auto`, and `waitForTransactionStatus(...)` always requests `global`. Transaction-hash request values,
status responses, and Torii receipt headers are never trimmed, case-folded, prefix-stripped, or
decoded from byte-shaped values. Status reads reject redirects and conflicting response URIs.
Polling requires one `application/json` content type on HTTP `200` responses
and rejects observations carrying `x-iroha-reject-code` on that status.
An HTTP `404` counts as a pending observation
only for an `application/json` error envelope of at most 4,096 bytes with code
`pipeline_transaction_status_not_found` and matching `hash` and `global` scope in
`details.pipeline_transaction_status_not_found`. If present, the rejection header
must name that same code exactly once. For both `200` and `404`, a supplied
`Content-Length` must match the response bytes and only JSON whitespace
may surround the document. Other responses fail the wait.
Only state-resolved `Applied`, `Rejected` and `Expired` end polling. Queue and cache
observations remain progress.

`PipelineStatusOptions.timeoutMillis` covers the entire wait, including pending requests and
polling intervals. Zero expires before dispatch and `null` disables the deadline. A timeout or
cancellation stops the current read and any scheduled retry. A zero polling interval schedules
each retry immediately so even a synchronously completing transport returns a cancellable wait.
The deadline runs separately so it can expire while a retry or its observer is blocked.
If a wait expires or is cancelled during telemetry, the SDK skips the status callback.
Negative intervals and timeouts are rejected. Detailed transaction reads require an involved
account or operator to send a one-shot canonical signed `FindTransactions` query bound to the
exact genesis-derived `NetworkId`. Kotlin intentionally exposes no details helper until its
generated signed-query surface supports that contract.

### Connect queue journal

`ConnectQueueJournal` reads fixed-width Norito records with flags set to zero.
It rejects corrupt files and unsupported layout flags on read. It counts
the entire Norito envelope against
`JournalConfiguration.maxBytesPerQueue`. An append that exceeds this limit
on its own throws `ConnectJournalException` and leaves the stored queue
unchanged. The journal removes expired entries before evicting older live
entries. An empty `popOldest` also persists any expiry removals.
Handles in one JVM coordinate reads, appends and pops for the same session
and direction. Use a single process per journal.

### DA commitment and pin-intent proofs

`HttpClientTransport.newDaToriiClient()` returns the typed DA client. It covers
the proof-policy, commitment list/prove/verify, and pin-intent
list/prove/verify routes for Kotlin and Java. Each pin proof carries the signed ingest authorization and the signed scope binding the exact storage ticket, manifest, commitment and alias. DA digests use `DaModels.Digest32`; proof counters use
`BigInteger` so the full unsigned 64-bit wire range remains exact.

```kotlin
// The transport ClientConfig supplies its LocalSigningContext and ToriiCanonicalRequestAuth.
val da = transport.newDaToriiClient()
var page = da.listPinIntents(
    DaModels.PinIntentListRequest(limit = BigInteger.valueOf(100)),
).join()
while (page.nextCursor != null) {
    page = da.listPinIntents(
        DaModels.PinIntentListRequest(
            limit = BigInteger.valueOf(100),
            cursor = page.nextCursor,
        ),
    ).join()
}
val proof = da.provePinIntent(
    DaModels.PinIntentQueryRequest(
        storageTicket = DaModels.Digest32.fromHex(ticketHex),
    ),
).join()
if (proof != null) {
    check(da.verifyPinIntent(proof).join().valid)
}
```

A direct `DaToriiClient.builder()` uses `.authenticatedProofs(context, auth)`
to sign each prove and verify request over its exact network, URI, and body.
Listings and proof policies are public.

List routes use immutable, server-issued snapshot cursors and return an explicit
nullable `nextCursor`. Proof routes use separate selector-only request types;
pagination fields are not accepted by proof requests.

Responses are decoded into closed typed models. The client rejects unknown
fields, malformed transparent byte wrappers, invalid checksummed hashes,
contradictory verification responses, and Merkle paths whose direction/length
does not match the advertised bundle location. Requests are capped at 64 KiB
and buffered responses at 8 MiB.

### Native Sumeragi status

`HttpClientTransport.getSumeragiStatus()` signs an operator request for
`GET /v1/sumeragi/status` and decodes the result into
the closed protocol-1 `SumeragiStatus` model. Its current-round, footprint and
same-applied-cut beacon observations do not confer finality authority.

```kotlin
val status = transport.getSumeragiStatus().join()
check(status.protocolVersion == 1)
println("height=${status.height} view=${status.view} leader=${status.leader}")
```

`SumeragiStatusWire` encodes the same model in a complete canonical Norito frame.
Bare payloads and obsolete status layouts are rejected. Kotlin and Java share
the Rust-generated JSON/Norito corpus at `fixtures/sumeragi/native_status_v1.tsv`.
Every JSON `u64` remains lossless as `BigInteger`. Responses are capped at 1 MiB
and require an exact JSON content type, canonical matching `Content-Length`
when supplied, fatal UTF-8 and closed fields and tags.

`getSumeragiLanes()` parses the operator route `GET /v1/sumeragi/lanes`
(`specs/sumeragi_lanes.md` §8) into `SumeragiLaneStatus`. Each record requires
its committed `daLayout` RS16 geometry, including the encoding and resource bounds.
Lane observations do not confer finality.

### KAGEMUSHA wallet peer transports

The experimental [Spartan ML-DSA exchange](../specs/kagemusha_spartan_pq.md)
uses `KagemushaSpartanPqWalletV1` with an installed Spartan owner and
hardware-backed Android endorsement key. Both endpoints must explicitly
select its bounded Norito records. It does not change the ordinary wallet
transport or the cryptographic assumptions of the monetary proof. Every
endorsement and issuer signature is verified by the native
`connect_norito_bridge`, also in a pure JVM issuer service. Without that library
verification throws `IllegalStateException`.

`KagemushaWalletWorkerMetricsV1.snapshot()` exposes an immutable, oldest-first
32-record diagnostic ring with cumulative completion and eviction counts. Its
process-local monotonic microseconds separate permit waiting, worker startup,
closure execution and post-closure join; nested calls execute inline and leave
unentered phases null. `returned`/`threw` describe only closure completion, while
`startFailed` means the closure was never entered. Sampling takes no worker
permit or wallet custody. Records contain only closed lanes, paths, outcomes and
timings; no operation inputs, owner identity or callback are exposed. Observation
failures, including allocation failure after a joined operation, never replace
its primary result or exception. Counter exhaustion refuses diagnostics rather
than reusing ordinals. Consumers must bracket sampling with their own clock and
preserve visible ring loss; nested phases must not be added to enclosing totals.

`KagemushaWalletWireV1` carries the KAGEMUSHA wallet V1 bounds, domain-separated
21 SHA-256 digest roles, including the NEW unsigned app/enrollment policy identities,
15 signing domains, the unsigned ordinary Load receipt, envelope header validation and strict `kgm1:` text,
matching the Rust owner `iroha_data_model::kagemusha::kagemusha_wallet_v1`. Every
signature is ECDSA-P256-SHA256 over its 32-byte Poseidon signing message. Native
computes the Request message from its 19 receiver terms under `kgwrqst2`; the other
signing domains pack the full transcript. The SDK checks the result only as a canonical
σ-field value.
Only `artifactManifestDigest` hashes a signed object with SHA-256. Circuit-visible
object, package, statement, operation and nullifier digests use the canonical
58-domain Poseidon table. Quota usage is a depth-6 array. A signed blacklist is
local-only: `KagemushaWalletExchangeCallV1.installBlacklist` stores it on the phone (a replacement's
version must increase), and Native then refuses to pay a listed receiver or
accept a Payment from a listed payer with `KagemushaWalletExceptionV1.BLOCKED` (-15). No proof,
wallet state or peer message carries it.
Wallet mutations through the bridge require an explicit logical exchange. Call
`wallet.beginExchange()` synchronously before UI or worker enqueue, then
`exchange.admit()` for each accepted task and finish that task after its last
result. Keep the exchange across confirmation and carrier waits. Fence it with
`requestEnd()` before enqueueing an off-UI `end()`; end joins accepted tasks.
Cleanup methods retain the exact review/time origin and remain available after
the end fence. `observeCreditedForSend` retains receipt custody before Native
verification; `verifyNextDeferredCredited` and `drainDeferredArchive` expose
bounded Native maintenance. An explicit drain is not automatic idle progress.

Ledger finality uses the exact retained signed Activate or Unload envelope. Wallet reads
`activationAttemptOutcome` and `unloadAttemptOutcome` return Native's `Awaiting`,
`Rejected` or `Confirmed` outcome; only `Confirmed` establishes success. An admitted
`KagemushaWalletExchangeCallV1` owns attempt retention, finality ingestion and
`confirmLedgerAttempt`, including its bounded epoch synchronization and asynchronous
continuations. No caller transaction hash, separate confirmation call or manual
history walk participates in this contract.

`KagemushaP256Codec` is the P-256 device-key boundary: uncompressed SEC1 public keys
and fixed-width low-S `r || s` signatures. The Android payment key
(`kagemusha-wallet-android`) is a `DIGEST_SHA256` KeyMint key that signs exactly the
32-byte message the Rust signer passes with `SHA256withECDSA`. The QR, NFC, and
Nearby carriers (`IrohaPeer*`) move KAGEMUSHA wallet V1 envelope frames
(`../specs/kagemusha_wallet_wire_v1.md` §6) and test against
`../fixtures/kagemusha/wallet_v1_vectors.json`. Envelope inspection is a structural
transport check: the carried message is not decoded or verified and grants no
monetary authority. Public wire size and verification work are independent of
balance history; no hop, input, origin, ancestry, fan-in, or proof-depth limit is
encoded.

NFC runs canonical ISO/IEC 7816-4 APDUs under one application identifier
(`IrohaPeerNfcApplicationIdentifierV1`, 5–16 bytes) that both phones register; an
application without its own uses `PROTOCOL` (`F0504B45504B524E464301`, the aid-filter of the
`client-android` template `res/xml/iroha_peer_nfc_v1_aids.xml`). The receiver's phone is the
card: an `IrohaPeerAsyncHostApduServiceV1` subclass, whose `applicationIdentifier` matches its
aid-filter, routes commands to an `IrohaPeerNfcCardApduBridgeV1` around
`IrohaPeerNfcCardEndpointV1.direct`, initialized with the receiver's native open Request.
The receiver chooses the amount and calls `KagemushaWalletExchangeCallV1.request(setupId, amount)` (or
`requestWithFeePolicy`) before presenting the Request. The payer reads it with
`IrohaPeerNfcReaderExchangeV1.readRequest`, reviews the exact destination, amount and fee
with `reviewSend`, and approves through hardware confirmation while the same
`IrohaPeerIsoDepTransceiverV1` connection remains active. Send returns the Payment;
`paymentCompanion(payment)` (setup selector 55) obtains the retained Send's historical payer
credential and exact issuer certificate set after verifying ownership of the exact Payment;
recovery remains available after credential renewal. Retain both exact originals before delivery, wrap them with
`IrohaPeerKagemushaWalletAdapterV1.wrap(paymentEnvelope, payerCompanion = companion)`, and
persist `IrohaPeerNfcRequestReadV1.senderCheckpoint(payment).encode()` (`ISC1`). Continue on
the same connection with `IrohaPeerNfcReaderExchangeV1.run` (Payment in, Credited out).
The receiver durably admits the header and calls `receiveWithCompanion(requestId, payment, companion)`
(execute selector 10) at COMMIT, persisting the Credited acknowledgement before exposing it.
Reconnect only to recover interrupted contact; an exact retry never creates another Send.

The wallet V1 profile is bound by reading its messages: the Payment must carry the hosted
Request's completion and Credited must name its scheme. `KAGEMUSHA_SPARTAN_PAYMENT_V3` cannot be
bound that way: its Payment restores its completed Request only inside the installed wallet, and
its folded CreditStatus names no scheme. For it the carrier checks profile, kind, frozen sizes and
exact bytes, and the same commands, chunks and resume carry it, but every binding is the wallet's:
construct `IrohaPeerNfcProfilePolicyV1(profile, exchangeVerifier)` with an
`IrohaPeerNfcExchangeVerifierV1` and use that policy for `readRequest`,
`IrohaPeerNfcRequestReadV1.senderCheckpoint(payment, profilePolicy)`, `run`, the receiver session
and its restored records. The verifier must accept a Request only for the wallet's signed scheme
and asset, an outgoing Payment only as the wallet's exact retained Payment of the Send made for
that Request, a received status only after the wallet verified it cryptographically against that
Payment (`KagemushaSpartanWalletV1.verifyCreditStatus(sendOperationId, request, status)`), and a
card's answered status only as the wallet's status for exactly the Payment it answers
(`KagemushaSpartanWalletV1.receivedCreditStatus(requestId, receiveOperationId, payment)`: Native
compares the complete IPM1 Payment, at most 12,182 bytes, with the one its released Receive
retains, also after later operations moved the head, and refuses another Payment of the same
Request). The two-argument `receivedCreditStatus` names no Payment and only shows a selected
Receive; it is never a receipt handed to a payer. The status is verified once
when its last byte arrives, before it is persisted or confirmed, and again whenever a checkpoint
that carries it is restored. Without the verifier no Spartan checkpoint, card session or
acknowledgement record exists (`CONTINUITY_MISMATCH`); a message of another profile is
`INVALID_PROFILE`. A receiver that hosts the same Request again under a new session is another
peer for a saved checkpoint and receives nothing from it. The payer reads that Request with
`readRequest` and builds the checkpoint for the new session from the same retained Payment; the
verifier admits no other Payment for that Request, so redelivery is a replay and never a new Send.

There are three user-visible codes: receiver Request, payer Payment, receiver Credited.
The Request carrier is `KWRQAC1` (envelope plus canonical destination account original,
maximum 14,146 bytes); the Payment carrier is `KWPYPC1` (envelope plus payer companion,
maximum 12,098 bytes). The envelope bound remains 10,034 bytes. IPM1 hashes bind both
originals and the NFC bounds include its 84-byte header: 14,230 overall and 12,182 for
Payment. `IrohaPeerKagemushaWalletAdapterV1.decode` returns the bare envelope;
`destinationAccountOriginal` and `payerCompanion` return the respective exact companions.
Only Native authenticates monetary and credential bindings.

Nearby authenticates both devices, then its receiver sends Request as the first encrypted
IPM1 record, the payer sends Payment and the receiver sends Credited. A receiver may
advertise with `IrohaPeerNearbyDiscoveryContextV1.freshReceiver` while preparing its Request;
that random discovery context does not authorize payment. The per-direction record budgets
are four on the payer (HELLO, AUTH, Request, Credited) and three on the receiver (HELLO, AUTH,
Payment). Pairing derives a picture with `IrohaPeerNearbyPictureCodeV1.targetIndex` from the
connection's pairing token, which the transport rebuilds from `rawAuthenticationToken` with
`IrohaPeerNearbyPairingTokenV1.fromRawAuthenticationToken` so it matches iOS; never show the
token. The shared picture fixture is
`fixtures/kagemusha/nearby_picture_v1.json`. Retired Offer/Ask/Lineage message kinds and
NFC Offer/Ask commands have no fallback; GET_INTAKE remains the direct card's
REQUEST_READY session record.

`KagemushaWalletAccountOriginalV1` encodes and renders the bounded complete
canonical Norito `AccountId` frame used by `KagemushaWalletExchangeCallV1.reviewSend`.
Supply both the receiver's original Request and destination account frame;
Native authenticates their binding before returning a review. Display the
reviewed account under the application's independently selected network and
bind local confirmation to the whole returned review, including its account
tail. Encoding or rendering account DATA does not authorize a payment.

`KagemushaWalletAccountCheckCodeV1` renders the eight-digit check code (`0006 6051`)
that payer and receiver compare before a Send: `forAccountDigest` for the reviewed
receiver account digest, `forAccountOriginal` or `forAccountId` for the wallet's own
account. Swift wallets render the same text for the same account (wire record §6).

### KAGEMUSHA enrollment transport

`ToriiKagemushaWalletEnrollmentRequestV1` exposes `preKey`, `evidence`, `issue`
and `deliver` factories for the exact native dispatch and evidence originals.
`HttpClientTransport.enrollKagemushaWalletV1` sends one bounded canonical Norito
POST with an explicit `ToriiCanonicalRequestAuth` and current-owner callback.
It checks the direct account controller, response action, deadline and exact
response provenance. `Pending` retains the consumed attempt: persist the request's
`canonicalWire()` and recover it with `decodeCanonical`, then explicitly retry
the same originals with fresh HTTP authentication. There is no automatic retry.
Returned permit and credential originals remain unverified until admitted by the
native enrollment owner. The shared Rust envelope fixture is
`fixtures/kagemusha/enrollment_service_v1_vectors.json`.

### KAGEMUSHA online Load receipt recovery

`HttpClientTransport.getKagemushaWalletLoadIssuanceOriginalV1(selection, canonicalAuth,
requireCurrentOwner)` performs one bounded account-signed GET to the current
`/v1/kagemusha/{scheme}/wallets/{wallet}/loads/{request}` route. It preserves the
existing application `RequestSigner`, exact local `NetworkId`, original nonzero
32-byte selectors and unverified response bytes. The owner check must throw if the
captured actor/account or wallet changes, be safe on the completion thread, and
be checked again by the consumer before Native admission. Closing the HTTP client
or cancelling the returned future cancels its scoped call. The request requires
HTTPS, a positive timeout, fresh canonical authentication and transport-owned
encoding/cache headers; there is no redirect, retry, JSON or legacy route fallback.

`ToriiKagemushaWalletLoadIssuanceOriginalV1` retains unverified response bytes for
an unsigned `KagemushaWalletLoadReceiptV1`, including any nonempty malformed binary
response. Its expected payer, network and selectors do not assert the response's
identity. Before wallet admission, the consumer must decode the canonical receipt,
bind its request/payer/scheme/wallet to the expected owner, and independently
authenticate the original successful transaction, ordinary chain finality and the
complete recursive Load proof. The receipt and HTTP 200 alone never authorize
offline value. This transport adds no monetary codec, finality verifier or Native
wallet admission integration, and exports no account key. Existing canonical request
signing retains its ordinary account-address admission requirements; this fetch adds
no account parser. Receipt recovery uses the original request identity; submitting a
newly signed Load transaction with that identity is rejected.

### Petal Stream optical transport

Petal Stream (`org.hyperledger.iroha.sdk.offline.petal`) is the animated
"streaming QR" used to hand an offline payload such as an `IPM1` peer message
from one screen to a phone camera. Each frame (format 6) is a portrait card of
1024 × 1668 design units: a square with a band of 306 katakana tiles above and
below it. The square shows four sakura-blossom finders, a field of 3,376 petals
on 34 concentric bands cut into four sectors (field lanes `F0`–`F3`, one bit per
petal; petals inside the SORA `天` are drawn light over a faint `天`, the others
pink) and three dotted rings (lane `D`). Each blossom has a pink centre and
five pink stamens. The ring dots and glyphs on dark tiles fade from pink to
ice blue towards the edges of the card. On top of each field lane, the first
360 of its lit petals (in a fixed shuffled order) are turned by 0°, 45°, 90° or
135° about their centres: two more bits each, one turn lane per sector
(`T0`–`T3`) carrying four atoms whose check binds them to their field lane's
header. Up to 64 more lit petals carry extra parity in groups of four. Eight
tiles of each band are pilots. Each of the other 298 shows one bit
in its polarity (light or dark tiles, lanes `P0`, `P1`, one atom each)
and four in its katakana (one of
イロハニヘトワカレムノケアヒスン: lanes `K0`, `K1`, seven atoms each), bound by a
CRC-32C to the stream tag, frame and lane. Each lane is a whitened GF(256)
Reed–Solomon codeword carrying fountain-coded 16-byte atoms.

Every frame carries a checked stream beacon (`0x60`) in the final slot of
one rotating field sector. The four sectors carry 19 atoms in total. Lane
`D` repeats the beacon every fourth frame and adds one atom otherwise. With
turns and both katakana bands, a frame carries up to 52 atoms (832 bytes).
A receiver can join through any one field sector, even in a mirrored capture
with the rings obscured.

The pure JVM implementation in `core-jvm` follows the normative Rust
crate `crates/iroha_petal`. Encoding and rendering are bit-identical to it.

```kotlin
// Sender: frame n of the endless stream, drawn natively or in software.
val encoder = PetalStreamEncoder(payload, kind)
petalStreamView.setStream(encoder)           // client-android View with automatic playback
petalStreamView.start()
val list = PetalDrawList.of(encoder.cells(n)) // vector shapes for other canvases
val rgb = PetalRenderer.render(encoder.cells(n), PetalRenderOptions(1024, 3)) // the card, 1668 px tall

// Receiver: camera luma planes into one session; the payload arrives once.
val session = PetalScanSession()
val outcome = session.pushPlane(
    y.buffer, width, height, y.rowStride, y.pixelStride, SystemClock.elapsedRealtime(),
)
outcome.completed?.let { deliver(it.payload) }
```

`PetalStreamView` shows the first `encoder.systematicFrames` cards at up
to 12 fps. For 12,182 bytes this takes 39 cards and 204 display ticks at
60 Hz (3.4 s). The view then sends fresh cards at up to 10 fps to give
slower cameras time to combine captures. Throughout playback every fourth
card lasts an extra 1/60 s. This helps a camera avoid repeatedly exposing
across card changes. The opening pass runs once, even when the 16-bit
counter wraps.
Assign `framesPerSecond` to select a fixed rate. Call
`useAutomaticPlayback()` to return to automatic pacing. Custom players can
use `encoder.playback.secondsAt(index)` and `encoder.playback.frameAt(seconds)`
to schedule frames against a monotonic clock.

Use `outcome.phase.guidance` for camera feedback and `outcome.progress.rank`
out of `outcome.progress.sourceAtoms` for progress. The scanner searches for
the card, synchronizes on a checked beacon and receives independent atoms.
After 1.5 seconds without rank growth it suggests reframing. Completion
requires a verified payload CRC. A new stream restarts the idle and
absolute timeouts.

`PetalDecoder.decode` locates the finders, tries four rotations and mirrored
front-camera previews ranked by the ring gates, reads lane `D` first and turns
low-confidence bytes into Reed–Solomon erasures; a lane is only reported when
its codeword checks out. Each petal is judged by its brightness against a
two-means threshold of its sector and colour. For unread sectors the decoder
searches the pose for radial lens distortion (`PetalDecodedFrame.pose.distortion`).
It compares two ways to compensate for uneven light and blur. One rescales
each petal using the five darkest and five brightest levels within 32 units.
It keeps these two groups in order and skips sorting the middle values.
The other subtracts estimated light from neighbours within 16 units. Only the more
uniformly separated result gets a second Reed–Solomon search per sector,
including when captures are averaged. The decoder computes four Reed–Solomon
syndromes together and delays ranking field bytes until the first attempt
fails. When a thumb, glare or the frame edge hides one corner blossom, the
other three still locate the code. The decoder infers the fourth corner,
moves it to where the dotted rings line up and reports its canonical index
in `PetalDecodedFrame.inferredCorner`. After decoding a frame, `PetalScanSession`
uses `PetalDecoder.track` to follow the last pose and distortion for up to
500 ms. To find each blossom's centre, the tracker follows the edges of
its circular search area from row to row, testing the boundary pixels
with the original distance calculation. The session counts tracked frames and inferred corners in
`stats().tracked` and `stats().inferred`.
When a capture loses a field lane, the session holds the petal levels of up to
four captures of each of six shown frames and reads the missing lanes from
their mean. Only captures whose decoded lane headers agree on the stream tag and
frame counter share evidence; a recovered lane must name that same shown frame.
`outcome.merged` names newly recovered field lanes, while `stats().merges` and
`stats().mergedLanes` count averaging and its recoveries (`stats().laneD` and
`stats().fieldLanes` count single-capture reads). A frame only gains missing
lanes. Reset and accepted stream metadata replacement drop held evidence;
learning the first beacon preserves pre-beacon captures.
Each decoded field lane lets the session read the turn lane on top of it
(`PetalTurns.readTurns`). The reader samples each carrier petal
in its own outward frame using a cubic correction fitted to the carriers'
centroids. It fits the blur against the carriers and their lit neighbours
and stops when the camera is too soft to show turns. The reader subtracts
neighbours at their latest turns in carrier order. It caches the exact
rotations and the rows and columns each neighbour can affect. The selected
blur reuses initial decisions from the fitting step. Both axes of the cubic
correction share one matrix solve. The reader keeps each window's weighted
energy across blur candidates, then finishes a sector's retries before
reusing its sample buffers for the next sector. Later sectors still use
the corrected turns of earlier neighbours. Correction ends at the last
requested sector.
The session tries a turn lane once per shown frame and remembers the last
24 attempts. When turns are unreadable it skips up to eight captures before
trying again, because reading turns costs a slow phone core several times
a frame's decode. `outcome.turned` names the turn
lanes of a capture by the digits of their field lanes, and `stats().turnTries`
and `stats().turnLanes` count the tries and the lanes read. `PetalTurns.observedTurns` reports the fitted
blur and every carrier's decided turn for diagnostics.
`PetalTurns.carriers` lists the 360 core cells. `PetalTurns.physicalCarriers`
also includes the complete extra parity bytes. `PetalFrameCells.withTurns`
places the core and computes this parity, while `turnWord` returns the
90-byte core. The reader tries the core first. If it fails and extra parity
is available, the reader retries with up to 38 parity bytes, treating any
missing suffix as erasures. If the lane still fails, the reader divides its
sector into four arcs and removes each turn position's mean score per arc
to compensate for directional blur. A final trial uses stronger neighbour
subtraction on that sector's saved samples. If score margins are consistent,
it retries Reed–Solomon once with one low-confidence byte erased per four
available parity bytes. Every attempt requires the field-bound CRC-32C.
The band reader (`PetalKana.readKana`) extends the square's pose to place
every tile. At 5–7.5 camera pixels per glyph it first tries a 6 × 6 grid
with integer weights. Comparing brightness across tiles of the same polarity
retains information about strokes even after blur. The reader can reuse
these samples to estimate local brightness, spill from nearby strokes and
varying blur. The reader uses Reed–Solomon parity to search for likely glyph
changes. When optical scores are close, the reader uses the tile's verified
colour to order alternatives. If no match fits the image, the reader can
recalibrate the scores and correct for contrast across the band. It then
ranks changes using pairs of plausible glyphs that differ by the same bits.
The last ranking estimates light spread from nearby tiles. It tries
alternatives earlier on weak tiles surrounded by the same colour. It also
checks for two nearly tied alternatives when the tiles on both sides are
light. When several combinations of three or four changes fit the remaining
parity bits, the reader uses the image scores to choose among up to 32
matches per ranking. It checks all 33 parity bytes and the frame-bound CRC
on one selected word. The Android reader evaluates two or three signed dot
products per 64-bit multiply and reuses syndrome calculations across
erasure trials.
It allocates the binary solver only when needed. After eliminating 230
pivots, the solver collects extra changes in batches of 32, stopping on a
direct match. It uses a lookup table to compute the remaining 26 parity bits
for each candidate. A shared index lets it check up to four changes outside
the basis without repeating elimination. Each ranking checks a different
range of pairs. The spatial pass uses otherwise empty slots in the index
for pairs farther down the list, keeping its memory limit unchanged.
Both words must verify for the same frame.
Otherwise the reader searches near each pilot and fits an affine correction
to the measured offsets. The pilots also determine the blur of the glyph
templates and the levels that tell light tiles from dark ones. The reader
scores eight katakana templates together, preserving each sum's sample order.
It checks the sample grid's bounds once for tiles entirely inside the
image. Border tiles retain per-sample clamping. The decoder reuses the
trial buffers and ranks bytes only when a trial needs erasures.
Each tile takes the polarity its level shows and the katakana whose template
correlates best. A lane passes when its check matches the square's frame
or an immediately adjacent frame, as a rolling shutter can show a band
from a neighbouring frame. If the pilot threshold fails even
with 13 erasures, the reader fits a new threshold to visible polarity tiles
and retries with 0, 7 or 13 erasures. If the glyph lane fails, a verified
polarity lane selects the light or dark template scores for each tile.
All 16 glyph scores contribute to a confidence estimate. If the four erasure
trials fail, the reader can repeat them using the central 8 × 8 samples.
At the strongest fitted blur it uses a 6 × 6 grid across each tile and
precomputed templates that downweight light from neighbours. For weak bands
it reuses these samples to subtract the light predicted by the four adjacent
tiles' verified polarities. It reuses one band buffer across captures.
The full-grid reader shares template loads across pairs of tiles without
changing the order of additions. An upper bound on confidence skips exponential
calculations only when the full grid cannot pass the uncertainty check.
All glyph retries require the
verified polarity frame's CRC-32C. The session reads each band once per
shown frame, with its own back-off.

After merging, the scanner reads bands first and tries turns whenever no
kana lane reads. Verification ends any remaining auxiliary work. If the
bands succeed, the scanner estimates the extra cost from the last turn read
or twice the work so far on the first attempt. Its baseline budget is
`PetalScanSession.CAPTURE_BUDGET_MILLIS` (33⅓ ms). On a tracked capture,
it can use 90% of the shorter of the last two intervals. Three steady
intervals can raise this to 95% of the shortest of the three minus the
difference between the longest and shortest. Each interval counts for
at most 200 ms and the budget stays capped at 180 ms. A pause over
500 ms or a repeated or reversed timestamp clears the estimate. When
the budget rises, a turn read can use up to 1.5 budgets if the previous
capture skipped turns and two base reads plus the turn read fit two budgets.

The session measures work on a monotonic clock. Tests can pass a
`PetalWorkCost` to substitute modeled costs. `outcome.kana` names the kana lanes of
a capture (`P0K0P1K1` for all four), `stats().kanaTries` and
`stats().kanaLanes` count the tries and the lanes read, `stats().spareTurns`
the captures that had time for the turn lanes too, and `PetalKana.observeBand`
reports every tile's decision. `PetalFrameCells.kanaGlyph`, `isKanaLight` and
`withKana` expose the tiles of a frame.
For the camera budget and simulation methodology, see
`specs/petal_stream.md` §8.

Before the first beacon the assembler stores one copy of each distinct
combination of tag, atom ID and bytes. Beacons bind the lane header, lane
number and metadata with CRC-32C. The tag must match the low payload CRC
byte and all three reserved bytes must be zero. The assembler consumes a
field beacon before its atoms, including after a merge. A stream change
requires consecutive sightings of the new identity on two distinct frames.
The scanner skips repair lanes when it rejects a checked identity, even
if the short stream tags match.
`PetalStreamAssembler` and `PetalScanSession` bound pending atoms, payload
size (64 KiB by default) and stream lifetime (30 s idle, 180 s absolute), and
deliver a payload only after its CRC-32C matches the beacon. `client-android`
adds `PetalStreamView` (the portrait card, as large as the view allows),
`PetalCanvasRenderer` (one path per colour in the square, every lit petal
antialiased, turned and notched) and the dependency-free
`PetalLumaAdapter` (CameraX
`ImageAnalysis`, Camera2 `ImageReader` and Camera1 NV21 previews); they use
API 19 or older platform calls.

Give the sender the largest available area. `PetalStreamView` fits the
whole card inside the padding. In a scrolling layout, a bounded width
determines the wrap-content height and vice versa. With both axes unbounded
the intrinsic card is 1024 × 1668 physical pixels. A 320 px wide card has
only 1.46 px across each katakana stroke. Render directly at display density
and avoid enlarging a thumbnail.

For cards 256–438 physical pixels wide, `PetalRenderer` and the Android
canvas use `PetalKanaRaster` to preserve narrow strokes. It samples the same
rounded tiles and strokes on an 8 × 8 grid per pixel. Keep the canvas
renderer across frames so it can reuse the coverage tables and two bitmap
buffers. Scaled, rotated and perspective canvases use vector glyphs. See
[rendering and qualification](../specs/petal_stream.md#6-rendering) for
the first-frame cost and heavy-blur results.

Use a single background analyzer and keep the same session across captures.
With CameraX select `ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST`. With Camera2
use `acquireLatestImage()`. A slow phone can skip stale frames and still
collect independent atoms from later cards. `pushPlane` copies the Y plane
into reusable storage, saving a 921,600-byte allocation per 720p frame after
the first. It leaves the buffer position unchanged. Close the camera image in
`finally` after the synchronous call. Use `PetalLumaAdapter` when you need an
independently owned image.

When locating the four blossoms, the scanner keeps the vertical sum for
each column and a row of prefix sums. It applies the local brightness
threshold while labelling components. At 1280×720 the two rows occupy
10,244 bytes, saving about 4.4 MiB of scratch space compared with storing
a full integral image and a separate mask. The public `adaptiveBinarize`
method still returns an independent mask.

The tests check every section of `../fixtures/petal/petal_stream_v6.json`
(carrier orders, the katakana tiles and glyphs, turn and kana whitening, atom
ids and both readers' template probes included), decode the golden camera
captures of `../fixtures/petal/petal_captures_v6.json` with exactly the lanes,
turn lanes, kana lanes, inferred corners, poses and Reed–Solomon corrections the
reference reads, track its golden frame pairs, recover the missing lanes of its
noisy merge set, and refuse lanes from mixed-frame captures:

```bash
./gradlew :core-jvm:test --tests '*Petal*' --console=plain
```

To check Android drawing, layout and decoding on a connected device, run

```bash
./gradlew :client-android:connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.package=org.hyperledger.iroha.sdk.offline.petal
```

`PetalStreamViewTest` checks bounded and scrolling layouts with padding.
`PetalCanvasRendererTest` decodes both bands from Android bitmap canvases
at two densities and pixel offsets. It checks fractional placement, palette
changes, scaled canvases and a separate 8 KiB transfer
with only the 160 × 160 px central square visible at five captures per second.

`PetalScanReplayTest` feeds changing, rotated cards through a padded
camera Y plane at simulated capture times of 10 fps at 720p and 5 fps at
480p. It checks the recovered 8,192 bytes and requires both glyph lanes
on attempted bands. A second untimed pass checks each reported lane's
header and bytes. The `PetalReplay` logcat tag lists `P0`, `K0`, `P1` and
`K1` counts separately alongside first-push and subsequent p50 and p95
CPU and elapsed times in microseconds. Rendering is outside the timed region.
These clean images measure decoder work. Optical resolution tests and
physical camera qualification are described
in [Petal Stream §8](../specs/petal_stream.md#8-qualification).

### Fee quotes and sponsorship

Every transaction payload requires a typed `FeePaymentIntent`. Select the
authority directly, or bind sponsorship to one exact on-chain program and
immutable revision:

```kotlin
import org.hyperledger.iroha.sdk.core.model.FeePaymentIntent
import org.hyperledger.iroha.sdk.core.model.FeeSponsorProgramId

val authorityPaid = FeePaymentIntent.authority(emptyList())
val sponsored = FeePaymentIntent.sponsor(
    FeeSponsorProgramId(sponsorAccountId, "wallet_payments"),
    3,
    emptyList(),
)
```

The empty charge-limit list is only the initial quote draft. Freeze the complete
unsigned payload, include `fee_payment = requested.toJsonMap()`, and call
`HttpClientTransport.quoteFees(unsignedPayload, authorityWitness, canonicalAuth)`.
Pass the transaction controller as a Kotlin `AuthorityWitness` bound to `unsignedPayload.authority`.
The HTTP signer can use a separate off-chain key. Verify that the
response preserved the payer, exact program/revision, and gas bound; replace
only `fee_payment` with `FeeQuoteResponse.intent`, then sign and submit that same
payload. Use `getFeeSponsorProgram(programId, canonicalAuth)` to inspect one
exact lifecycle record before selecting its revision. Contract/IVM drafts must
include a positive gas bound in the intent.

Fee quotes share one deadline across signing, HTTP, response processing and
capacity retries. The budget is the configured request timeout capped at 15
seconds, with 15 seconds for a zero timeout. A signer or observer can block
its own thread. The transport receives only the time left after signing and
request observers. The client checks the deadline again before accepting the
quote. The client checks for redirects and conflicting response URIs on fee
quotes and sponsor program lookups, including errors, before considering any
retry. Successful responses on either route cannot carry `x-iroha-reject-code`.
Only HTTP 429 permits a retry, with fresh authentication and at most
four attempts. A blocked retry leaves both quote and transaction status deadlines active.
When the quote expires during a retry, the client reports the last HTTP 429.
Explicit timestamp and nonce pairs allow one attempt.

The metadata keys `fee_sponsor`, `gas_asset_id`, and `gas_limit` are retired and
rejected. A sponsor rejection never falls back to charging the authority.

### Asset transfer batches

Use `TransferWirePayloadEncoder.encodeAssetTransferBatch(mode, entries)` for
one `iroha.transfer_batch` instruction. Each `BatchLeg` takes a unique unpadded
leg ID, source and destination I105 accounts, a Base58 asset definition ID
and a positive canonical quantity. A scoped balance literal cannot stand in
for a definition ID. Use a single asset transfer to specify a balance scope.

`BatchMode.ATOMIC` rolls back every leg on failure. With
`BatchMode.INDEPENDENT`, a leg can fail while others settle. Both modes
preserve the order and receipt IDs. Governed SBD payment batches require
atomic settlement. Decode the frame with
`decodeAssetTransferBatchPayload(bytes, chainDiscriminant)`. Detached
transaction review uses the same mode and leg types. Check execution receipts
before treating any leg as settled.

### Atomic mixed executable batches

Use `Executable.batchBuilder()` when one transaction must interleave native
instructions and deployed-contract calls:

```kotlin
val executable = Executable.batchBuilder()
    .addInstruction(registerInstruction)
    .addContractCall(
        ContractInvocation(contractAddress, expectedCodeHash, "apply", argumentRecord),
    )
    .addInstruction(transferInstruction)
    .build()
```

The item order is canonical and the node applies the whole batch atomically.
Empty batches are rejected. Contract addresses must be canonical lowercase V1
Bech32m literals, and any batch containing a contract call needs one positive,
signature-bound gas limit in its `FeePaymentIntent`; these constraints are
checked before the payload can be encoded or signed.

### Native asset-lock cancellation

`CancelAssetLockInstruction` implements the V1 compare-and-cancel contract.
Supply the exact application lock ID and the positive canonical Quantity read
from finalized ledger state:

```kotlin
import org.hyperledger.iroha.sdk.core.model.instructions.CancelAssetLockInstruction

val cancel = CancelAssetLockInstruction(
    lockId = "appeal:case-42",
    expectedRemainingAmount = "20",
)
val instructionBox = cancel.toInstructionBox()
```

The typed constructor derives the native `EscrowId` with Blake2b-256 and emits
only `escrow_id` plus `expected_remaining_amount`. The instruction pair uses
the canonical `iroha.instruction.v1::escrow::CancelAssetLock` wire ID; its
payload frame retains the concrete `iroha_data_model::isi::escrow::CancelAssetLock`
Norito schema name. The lock-ID
preimage must be nonempty exact text without surrounding whitespace or a BOM
and is bounded by `CancelAssetLockInstruction.MAX_LOCK_ID_UTF8_BYTES_V1`
(4,096 UTF-8 bytes, not characters); the on-wire `EscrowId` remains 32 bytes.
The retired one-field shape, aliases, extra fields, zero, and alternate numeric
spellings are rejected; stale expected amounts are rejected atomically by the
ledger.

### Torii server-sent events

`HttpClientTransport.newEventStreamClient()` signs with the client-wide
`ClientConfig.canonicalAuth()` when one is configured; otherwise its requests
remain anonymous and public-only. It inherits the HTTP client's base URI,
default headers, and observers. Use `newEventStreamClient(canonicalAuth)` with
a configured `LocalSigningContext` for a specific account identity.
`subscribe(filter, ToriiEventListener)` reads `/v1/events/sse` with a filter in
the collection-query text grammar over event fields (`EventFields.TX_HASH`,
`TX_STATUS`, `BLOCK_HEIGHT`, `PROOF_BACKEND`, ...) and decodes each payload into
a `ToriiEvent`: `Transaction` (`TransactionEventStatus` plus
`TransactionRejectionCode` and the public `rejectionReason` when rejected),
`Block` (`BlockEventStatus`, block `rejectionCode`), `Warning`, `Witness`,
`ProofVerified`/`ProofRejected`/`ProofPruned`, `DataChange` (`DataEventKind`
plus a diagnostic `summary`) and `Other`. Rejections with `ivm_fault` and
`anonymous_ballot` are transaction events with codes `IVM_FAULT` and
`ANONYMOUS_BALLOT`. Payloads with an unknown `event` or
status arrive as `ToriiEvent.Unknown` and never fail the stream; a terminal
`stream_error` frame reaches `onStreamError`. `openEventStream(filter,
listener)` delivers the raw `ServerSentEvent`s instead
(`ServerSentEvent.toriiEvent()` decodes one), and text filters can also be
passed with `ToriiEventStreamOptions.Builder.setFilter(String)`. The client
generates all four canonical headers after path resolution and option-query
assembly, so the signature is bound to the exact final URI;
precomputed or partial canonical headers are rejected before dispatch. Frames
follow the SSE specification: an event cut off by the end of the stream is
discarded and lines are bounded. `ToriiEventStreamOptions.timeout` bounds the
idle time between bytes (default 45 seconds, above Torii's 15-second heartbeat);
a stream has no total lifetime. The
canonical `/v1/events/sse`, `/v1/contracts/events/sse` and
`/v1/accounts/{account_id}/history/sse` feeds are live-only and have no replay
log. `ToriiEventStreamClient` therefore rejects every case variant of
`Last-Event-ID` before dispatch for exactly those paths; custom streams that
provide replay may still receive the header through `ToriiEventStreamOptions`.

Raw listeners receive terminal `event: stream_error` frames. Call
`ServerSentEvent.terminalStreamError()` before application-event projection to
obtain a strict `ToriiStreamException` containing the stable code, server
message, optional unsigned dropped-message count, replay flag, and raw JSON.
Malformed or schema-expanded terminal envelopes fail closed as
`ToriiStreamProtocolException`; they must not be filtered as unrelated events.
A reconnect to `/v1/events/sse` or `/v1/contracts/events/sse` starts a new
live subscription and can have a gap.

`streamAccountHistory(accountId, filter, listener)` follows one account's
history: every account-history row of each height published after the stream
opens arrives oldest first as an `AccountHistoryRow`, and the history
collection `filter` (for example `Filter.field("direction").eq("incoming")`)
narrows them. The stream starts at the first height after admission, so reading
the first history page in `AccountHistoryStreamListener.onOpen` and
deduplicating by row id is gap-free. `accountHistorySubscription(...)` returns a
reconnecting `ToriiEventStreamSubscription.Builder` that calls `onOpen` for
every connection.

### Payment requests by QR

For account sharing, encode the complete I105 address as UTF-8. For an unsigned
payment request, use `org.hyperledger.iroha.sdk.client.PaymentQrV1` in
`core-jvm`. Pass the returned ASCII digits directly to the QR library in
numeric mode at error correction level M. Keep a four-module quiet zone.
Use the smallest version that fits starting at version 10. See the
[payment QR format](../specs/payment_qr.md).

```kotlin
val digits = PaymentQrV1.encode(
    networkId, chainDiscriminant, recipientI105,
    amount = "12.5", assetDefinitionId = tokenDefinition, description = "Coffee",
)
val request = PaymentQrV1.decode(scannedDigits, networkId, chainDiscriminant)
```

Supply both network settings from the wallet configuration. An amount must
be a positive canonical decimal string and requires a Base58 asset definition.
Descriptions accept up to 128 UTF-8 bytes. The complete frame is capped at
512 bytes. The checksum detects accidental edits. Before signing, check the
asset precision and show the network, recipient, asset, amount and fees to the
payer for approval. Decoding alone never signs or submits a payment.

### Native payment workflow

Kotlin and Java consumers use `NativePaymentSession` with the same-source
ABI-34 JNI bridge and a caller-supplied executor for blocking waits. Supply
independently pinned signed genesis, a runtime software signing key and a separate
32-byte finality key. Keep that finality key outside configuration and journals.
Recovery requires the same key, journal and checkpoint directories, intent and
fee terms. Callers retain responsibility for their own secret copies.

```kotlin
NativePaymentSession.open(
    config, genesis, trustedPinsJson, signingKey, bearerToken, checkpointKey, executor,
).use { session ->
    session.payment(intentJson, feeJson).use { payment ->
        payment.submit(NativePaymentRunOptions()).get().use { outcome ->
            outcome.receipt()?.use { receipt ->
                inbox.credit(receipt, customer, destinationAsset)
            }
        }
    }
}
```

Pass the complete SettleAtomic intent and fee policy as Norito JSON bytes.
Use try-with-resources in Java. When cancellation wins, the future requests
native observation cancellation once before running dependent callbacks.
The executor retains accepted work until native teardown. A payment may already
have reached the ledger, so check the original identity with `recover`. `resume` keeps
the existing transaction identity and `recover` only observes it. Only `submit`
with `retryRejectedStep` can authorize a replacement after authenticated rejection.
Each submit can sign at most one new transaction. The payment retains up to
eight transaction identities including the original.
The allocation budget covers bridge input snapshots and retained output bytes.
The in-memory verifier window is independent of the three encrypted checkpoints
for each payment.

`NativePaymentReceiver` verifies consecutive proofs and execution evidence
against independent pins and expected terms. `NativePaymentInbox` accepts only
an opaque verified receipt for credit. Deliver `pendingNotification` before
calling `acknowledge`. For a full return, pass the original receipt, an unsigned
decimal expiry and explicit fees to `session.fullReturn`. Obtain the verified
link through `outcome.linkedReturn()` or `NativePaymentVerifiedReturn.verify`.
The original settlement remains successful.

### Native privacy bridge

`PrivacyNativeBridge` exposes local build metadata and canonical request-binding helpers.
`compiledProfileCatalogV1()` returns this binary's canonical typed
`PrivacyCompiledProfileCatalogV1` Norito archive, and
`protocolsV1()` exposes the closed `ProtocolIdV1` enum in exact wire order. The
generic proof request/build/verify ABI and free-form algorithm selectors are
absent; proofs must use protocol-specific typed APIs. The local catalog never
establishes activation or readiness; proof submission requires a fresh
committed `/v1/privacy/capabilities` manifest from live Torii.
`HttpClientTransport.getPrivacyCapabilities(canonicalAuth)` performs a one-shot
authenticated HTTPS fetch (or explicitly opted-in local HTTP) for `ClientConfig`'s immutable local
network, verifies
the exact response URL and bounded Norito body, and native-validates the canonical
manifest and its digest. Both native and managed admission require the manifest's
authoritative top-level `network_id` to equal that network, including when every
protocol is unavailable, before privately binding its origin. Public archive decoding
is inspection-only and cannot mint admission. Native construction validates the
selected activation and limits; the transaction encoder also requires the token's
network to equal the enclosing transaction network. Java consumers use this same
Kotlin-owned boundary.

The runtime manifest carries `version`, `network_id`, `committed_height`,
`consensus_policy`, the twelve canonical `protocols` rows, and `manifest_digest`.
A supported compiled profile with active committed policy is `available`; an
unsupported or inactive protocol is `unavailable` for its exact closed reason.
Documentary release and deployment qualification are separate diagnostics and do
not grant runtime admission. Availability is per protocol; it retains the current
network, compiled tuple, policy, cryptographic, permission, replay and resource
checks without requiring all twelve protocols to be available.

X.509 remains unavailable with `joint-security-reduction-incomplete` because its
joint Fiat–Shamir security reduction is incomplete. Its request-binding helpers
remain inspectable, but the current catalog cannot authorize X.509 submission.

X.509 uses `SubmitPrivacyZkX509CertificateV1.fromStatementV1` with the independent
statement and attachment action ordinal. Its context retains the separate privacy ordinal and
zero derived intent. Supply the explicit `plannedProofOccurrenceV1` descriptor before
`materializeStatementV1` derives the original payload binding; replace that occurrence with
the raw proof, preserve its index and kind, and bind the final attachment statements before
signing. `toInstructionBoxV1` requires current capability admission. The request contains no
proof bytes; the signed `Proof`/`ActionProof` occurrence owns the proof.

`ci/check_privacy_jvm_sdk.sh` selects both the Kotlin X.509 producer tests and the Java
consumer tests alongside canonical transaction, attachment, signer, hash and fixture controls
and its existing suites. Their native execution requires a matching bridge and authentically
regenerated Exact12 and signed-attachment fixtures.

Genesis `confidential_features` and `zk_policy_hash` values are opaque consensus
fingerprints, never client-side proof or backend selectors.
`ClientConfigManifestLoader` rejects those keys (and their camel-case aliases)
at any depth. Proof construction must use Torii's committed
`/v1/privacy/capabilities` response and the on-chain verifying-key registry.

`PrivacyExact12FixtureCodecV1` decodes the first-release
`PrivacyExact12FixtureBundleV1` entirely in Kotlin; it does not load the native
bridge. Pass one canonical standard-Base64 line (without the fixture file's
final LF), or decode raw Norito bytes directly:

```kotlin
val bundle = PrivacyExact12FixtureCodecV1.decodeCanonicalBase64(fixtureLine)
val canonicalArchive = PrivacyExact12FixtureCodecV1.encodeCanonical(bundle)
PrivacyExact12FixtureCodecV1.requireCanonicalArchive(receivedArchive, canonicalArchive)
```

The codec requires the exact schema, version, twelve-row order, uncompressed
`COMPACT_LEN` layout, and configured field/aggregate limits. It rejects
alternate Base64, truncation, trailing or unknown data, and reordered rows.
Use `requireCanonicalArchive` with an independently trusted fixture when exact
cross-row and cross-field identity matters.

The registry has exactly twelve IDs: `zk-ace-pq-authorization-v1`,
`anonymous-pgc-k-out-of-n-v1`, `verange-transparent-range-v1`,
`iroha-zk-ams-v1`, `vega-existing-credential-zk-v1`,
`iroha-zk-x509-stark-p256-v1`,
`iroha-jindo-polynomial-commitment-v1`,
`iroha-bootle-lantern-anoncred-v1`, `orchard-halo2-actions-v1`,
`monero-fcmp-plus-plus-v1`, `iroha-ivm-private-note-stark-v1`, and
`pq-masp-stark-v1`. Parsing is exact: aliases, retired IDs, case changes, and
whitespace normalization fail closed.

### Norito layouts

The Norito codec (`org.hyperledger.iroha.sdk.norito`) implements both V1 payload
layouts of `../norito.md`: the current layout (header minor `0`, flags `0x00` or
`0x02`) and the dense layout (header minor `1`, flags `0x00`, no alignment
padding). `WireLayout` names them: `FIXED`, `COMPACT` (the default) and `DENSE`.

A layout is never inferred from payload bytes:

- A frame declares it in the header. `NoritoCodec.decode(bytes, adapter, schema)`
  and `NoritoHeader.decode` read the current layout and refuse a minor-1 frame.
  `NoritoCodec.decode(bytes, adapter, schema, layout)` requires the header to
  declare exactly `layout`, and `NoritoHeader.decodeDeclared` reports the declared
  layout as `header.layout`. An unknown minor version, any flag with minor `1`,
  and padding or trailing bytes in a dense frame are refused.
- The owner of a headerless payload names it:
  `NoritoCodec.encodeBare(value, adapter, layout)` and
  `NoritoCodec.decodeBare(bytes, adapter, layout)`.
- Encoders write the compact layout unless the caller passes `WireLayout.DENSE`,
  as in `NoritoCodec.encode(value, schema, adapter, WireLayout.DENSE)`.

An adapter works in every layout when it uses the shared primitives:
`NoritoAdapters.sequence` and `map` for counts, `byteVecAdapter` and
`rawByteVecAdapter` for byte sequences, `u8Array(n)` for a `[u8; N]` outside a
record field, and `enumTag()` for enum discriminants. Hand-written adapters use
`NoritoEncoder.writeCount`/`writeEnumTag` and `NoritoDecoder.readCount`/`readEnumTag`.
A fixed-width `writeLength(_, false)` or `readLength(false)` throws in the dense
layout, so an adapter that was not converted fails instead of writing another form.

Transactions take the layout as a parameter of the existing typed codec.
`NoritoJavaCodecAdapter(chainDiscriminant, schemaName, WireLayout.DENSE)` encodes
and decodes dense payloads. `TransactionBuilder` signs the hash of the bytes that
adapter produced, so a dense payload is signed over its dense hash.
`SignedTransactionEncoder.encode(transaction, layout)` and `decode(bytes, layout)`
carry the bare signed transaction. Bytes of one layout are refused by the other.

The builder checks the signing algorithm and public key against the payload authority
before requesting a signature. Both layouts require the exact
[authority witness](../specs/account_id_commitment.md#52-transactions) as field four.
The payload carries a 50-byte account commitment. Before emitting an envelope,
the encoder checks that the supplied witness builds that account. Decoding checks
the record structure, strictly increasing multisig member indexes and agreement
between the first bundle signature and the primary signature. The decoded witness
is untrusted until `AuthorityWitness.binds` succeeds. The ledger verifies signatures
and enforces the threshold. The transaction identifier covers the external payload alone.

Instructions keep one typed form in both layouts: the framed `WirePayload` that
the typed builders produce. A dense envelope carries the instruction's bare dense
payload, which the native bridge (`connect_norito_transcode_instruction_v1`)
transcodes from and to that frame by wire ID, so the dense codec needs
`IROHA_NATIVE_LIBRARY_PATH` like every other native-backed test. The SDK's typed
checks (privacy admission, Kaigi and plain-conviction canonical frames) read the
frame in either layout. Only a wire ID the bridge does not register stays an
opaque `DenseWirePayload` (`InstructionBox.fromDenseWirePayload`), which encodes
only into the dense transaction it came from.

No ledger definition selects the dense layout yet (`TODO(dense-activation)` in
`../norito.md`), so nodes accept compact transactions only. Until one does, the
dense transaction codec has these limits:

- Signed attachments are refused in a dense payload.
- `encodeVersioned` and `decodeVersioned` stay compact: no version byte names the
  dense layout.

`NoritoDenseLayoutTest` and `DenseTransactionWireTest` check
`../fixtures/norito_dense/vectors.json` and
`../fixtures/norito_rpc/transaction_fixtures.dense.json` without the native
bridge. `TransactionDenseFixtureParityTest` runs the typed transaction codec on
the same transactions and needs the bridge, like `TransactionFixtureParityTest`.

### Shared Java transaction fixtures

Kotlin/JVM and the mirrored Java Android SDK validate the same Rust-owned
transaction corpus. The authority is `../fixtures/norito_rpc`: Kotlin's
`AndroidFixtureSupport` resolves the descriptors and all 27 canonical
`.norito` payloads there, while the owner publication also writes the identical
descriptor-and-blob set into `../java/iroha_android/src/test/resources` for
Java's classpath-based tests. There is no Kotlin-local fixture copy and the
generated Java resource directory is never a regeneration input. Rotate both
consumers only through the two-root `norito-rpc-fixtures` owner workflow and
finish with `norito-rpc-verify`.

---

## Build Instructions

The full `:core-jvm:test` suite needs both a same-source ABI-34 host bridge
and the Rust `kotlin-fixture-gen` executable. Gradle does not build these
inputs. From the repository root, using Cargo's default host target directory
on macOS or Linux, run

```bash
cargo build -p connect_norito_bridge --lib --no-default-features --features privacy-production-enabled
cargo build -p kotlin-fixture-gen --features dev-tools
export IROHA_NATIVE_LIBRARY_PATH="$PWD/target/debug"
export IROHA_KOTLIN_FIXTURE_GEN_BIN="$PWD/target/debug/kotlin-fixture-gen"
cd kotlin
./gradlew :core-jvm:test --console=plain
```

If your target directory differs, use the directory containing the host
library and the path to the executable from that build. The fixture runner
resolves relative paths from the repository root and rejects a missing or
non-executable file. Run subsequent Gradle commands from `kotlin/`.

### Prerequisites

| Tool | Version | Required For |
|------|---------|-------------|
| JDK | 21 | All modules |
| Android SDK | compileSdk 37 | `client-android` and `kagemusha-wallet-android` |
| Rust | exactly 1.99.1 | Host test inputs and Android native libraries |
| Python | 3.12 | Android native build and source checks |
| Android NDK | exactly 30.0.16248370 (r30) | Native `.so` build |
| `cargo-ndk` | exactly 4.1.2 | Native `.so` build |

### Step 1: Build core-jvm

Use `:core-jvm:assemble` to compile and package the JVM library without running
tests. Both `:core-jvm:build` and `:core-jvm:test` need the host inputs above.

```bash
# Package the JVM library
./gradlew :core-jvm:assemble --quiet

# Build and run checks, including the JVM tests
./gradlew :core-jvm:build --quiet
```

For the Kotodama installed JAR check, keep the matching host bridge configured
as above. Use a fresh local Maven directory for the current build. From
`kotlin/`, run

```sh
repo="$(mktemp -d)"
./gradlew -PirohaSdkRepoDir="$repo" :core-jvm:publishReleasePublicationToMobileSdkRepository
./gradlew -PirohaSdkRepoDir="$repo" :core-jvm:verifyKotodamaJar
```

The test compares the installed JAR with this build and runs Kotlin and Java
manifest, call-table, argument-record and signed attachment tests with only
the installed JAR providing the SDK. It also checks ordinary test input
tracking for the shared JSON fixtures and Rust instruction registry. This
JVM check does not qualify an Android package or a device.

### Step 2: Build native libraries (for `client-android`)

`client-android` builds `libconnect_norito_bridge.so` from
`crates/connect_norito_bridge`. The default Iroha root is the parent of the
Gradle root (`kotlin/..`). Override it with `iroha.dir` in `kotlin/local.properties`
if needed. Generated libraries stay outside version control.

**One-time setup:**

```bash
# Install Rust Android targets
rustup target add --toolchain 1.99.1 aarch64-linux-android armv7-linux-androideabi x86_64-linux-android

# Install cargo-ndk
cargo install cargo-ndk --version 4.1.2 --locked

# Select the authenticated Android NDK and an external artifact root
export ANDROID_NDK_HOME=/absolute/path/to/android-ndk/30.0.16248370
export MOBILE_SDK_ANDROID_ARTIFACT_DIR=/absolute/non-symlink/path/to/android-artifacts
mkdir -p "$MOBILE_SDK_ANDROID_ARTIFACT_DIR"

# Select the product's wallet runtime authority and its public signer key. Both are
# required: boi-taira-v1, boi-taira-v2, cbsi-release-v1 or application-release-v1, and
# 64 lowercase hex digits of the nonzero Ed25519 public key.
export MOBILE_SDK_WALLET_RUNTIME_AUTHORITY="<authority>"
export MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX="<public-key-hex>"
```

**Build the .so files:**

```bash
# Build and strip the native bridge for all three Android ABIs.
./gradlew :client-android:buildNativeLibs
```

For an authenticated source capture, also pass an external `--project-cache-dir`
to the root Gradle invocation. With `MOBILE_SDK_ANDROID_ARTIFACT_DIR` selected,
the shared settings script routes Kotlin persistent state below
`gradle-build/iroha_kotlin_sdk/kotlin-persistent` in that artifact directory,
including when the SDK is included in an application composite build. This
Kotlin path takes precedence over caller properties; normal developer builds
without the artifact directory retain their existing Kotlin cache selection.

This Gradle task (and every `client-android` release assembly):
1. Resolves the repository root using the optional `iroha.dir` override
2. Captures the exact Android-target dependency-closure source seal, then runs
   locked `cargo ndk` separately for `arm64-v8a`, `armeabi-v7a` and `x86_64`, checking that
   seal after every ABI build. Each cargo-ndk destination is transient because
   Cargo can copy unrelated workspace `cdylib` outputs there; only the exact
   `libconnect_norito_bridge.so` name is promoted into the authoritative raw
   directory under the external
   `$MOBILE_SDK_ANDROID_ARTIFACT_DIR/gradle-build/iroha_kotlin_sdk/client-android/native/cargo-ndk/<mode>/`.
   Compiler state remains isolated in its sibling
   `native/cargo-target/<mode>/` through a mode-specific `CARGO_TARGET_DIR`.
   Every raw and stripped/provenance
   promotion re-authenticates the saved source commit and selected dependency-
   closure fingerprint immediately before and after the promotion; the source
   sampler itself rejects commit or fingerprint drift during authentication.
3. Copies the raw libraries to a distinct generated directory, then canonically
   strips only those copies with the selected Android NDK's
   `llvm-strip --strip-unneeded`
4. Writes the authoritative libraries under the external
   `client-android/generated/jniLibs/<mode>/` subtree
5. Generates the external
   `client-android/generated/nativeProvenance/<mode>/iroha/native-build-provenance-v1.json`
   with the ABI, feature state, source commit/scoped dirty bit, dependency-
   closure `source_fingerprint_sha256`, toolchain identity, and raw/stripped
   sizes and hashes

The isolated Python helpers use `-B` to prevent bytecode cache writes from
changing the authenticated source inventory during configuration and validation.

AGP 9.4.1 registers both generated directories through
`addGeneratedSourceDirectory`, so the release AAR preserves those exact bytes
and embeds the provenance at
`assets/iroha/native-build-provenance-v1.json`. `src/main/jniLibs` is excluded;
ignored or hand-copied source-tree `.so` files cannot enter an AAR. The mobile
artifact checker rejects an unstripped library, stale source fingerprint,
malformed provenance, extra native file (including another Rust `cdylib`), or
any size/hash difference among raw cargo-ndk output, generated stripped output,
provenance, and the AAR.

Every app and instrumentation variant includes the sealed native bridge and its
provenance. Ordinary JVM unit-test compilation uses its compiler task graph and
does not launch Cargo or the Android NDK. The `irohaDebugNativeBridge` selector
has been removed; native packaging has no opt-out.

The Taira Android SDK qualification runner requires the exact
`org.hyperledger.iroha.sdk.release.TairaOriginalJUnitListener` and both test
methods from either `TairaManagedNativeDeviceTest` or `TairaNativeLedgerWireTest`.
Use the selectors in [TairaQualificationArguments](client-android/src/androidTest/java/org/hyperledger/iroha/sdk/release/TairaQualificationArguments.kt)
with `#` between each class and method. Supply `irohaEvidenceRunId` (64 lowercase
hex digits, nonzero), `irohaExpectedBridgeAbiVersion` and
`irohaExpectedNativeSignerContractRevision` from the reviewed build. Only the
read-only ledger tests accept and require `irohaLiveWire=1`. The listener emits
`irohaSdkProcessObservationV1` with schema
`iroha.taira-android-sdk-process-observation.v1` and retains `run.json` with
schema `iroha.taira-android-sdk-original-run.v1`. Evidence collectors must use
these exact names.

For local device integration inside this checkout, create the ignored
`dist/norito-bridge-android-local` directory with mode `0700` and set
`MOBILE_SDK_ANDROID_ARTIFACT_DIR` to that exact absolute canonical path. Set
`MOBILE_SDK_PYTHON_BINARY` to a canonical Python 3.12 executable and add
`-PirohaAndroidLocalIntegration=true` to the same normal Gradle command. This
developer routing keeps the regular locked three-ABI native build, source seal,
stripping, export and byte checks. It requires an owned directory with no tracked
files and never falls back to source-tree JNI copies. Its embedded provenance
has `artifact_scope: local-integration`; publication and release packaging reject
that scope, including when the source is clean. It supplies local test evidence,
not release or physical-device qualification by itself. Ordinary release output
continues to require the external artifact root.

This also applies to an Android app consuming the SDK as a composite build.
An unchanged raw build is reusable only while its saved source seal still
matches the live checkout; packaging re-runs stripping, provenance generation
and the final seal check.

Every native build includes privacy support. The fixed
`privacy-production-enabled` Cargo feature records the sole build recipe; it is
an empty provenance marker and grants no provider, proving, hardware or release
qualification. The `privacyProductionEnabled` property has been removed.

For every ABI, Gradle resolves canonical `cargo`, `rustc`, and `rustdoc`
executables from exact Rust 1.99.1. It requires one job, incremental compilation
off and offline dependency resolution, then invokes stock Cargo through
cargo-ndk with the authenticated root manifest and lock:

```text
build --locked --offline --jobs 1 \
  --manifest-path <canonical-iroha-root>/Cargo.toml
```

The original root `Cargo.lock` is authenticated before and after execution.
Bootstrap, alternate locks, and compiler or profile configuration overrides
are rejected.

The first build takes ~5-10 minutes because it compiles all Rust dependencies.
The isolated target can reuse dependency artifacts, but compiler incremental
state remains disabled.

**Output:**

| ABI | File |
|-----|------|
| arm64-v8a | `$MOBILE_SDK_ANDROID_ARTIFACT_DIR/gradle-build/iroha_kotlin_sdk/client-android/generated/jniLibs/<mode>/arm64-v8a/libconnect_norito_bridge.so` |
| armeabi-v7a | `$MOBILE_SDK_ANDROID_ARTIFACT_DIR/gradle-build/iroha_kotlin_sdk/client-android/generated/jniLibs/<mode>/armeabi-v7a/libconnect_norito_bridge.so` |
| x86_64 | `$MOBILE_SDK_ANDROID_ARTIFACT_DIR/gradle-build/iroha_kotlin_sdk/client-android/generated/jniLibs/<mode>/x86_64/libconnect_norito_bridge.so` |

`<mode>` is always `production`. There is no disabled native profile.

The production source contract requires all three ABIs, including 32-bit
`armeabi-v7a`. The local ARMv7 diagnostic checks its dedicated build and ELF
contract; it does not qualify a production artifact or device. Canonical
32/64-bit runtime parity, ELF/page alignment and physical firmware qualification
remain required for every supported target.

### Step 3: Publish to local Maven

```bash
# Publish all three artifacts to ~/.m2/repository/
./gradlew publishToMavenLocal
```

This makes the artifacts available to any project on the same machine via `mavenLocal()`.

**Verify:**

```bash
ls ~/.m2/repository/org/hyperledger/iroha/sdk/core-jvm/0.1.0/
ls ~/.m2/repository/org/hyperledger/iroha/sdk/client-android/0.1.0/
ls ~/.m2/repository/org/hyperledger/iroha/sdk/kagemusha-wallet-android/0.1.0/
```

### Quick reference

```bash
# Full build from scratch (after local.properties is configured):
./gradlew :client-android:buildNativeLibs          # ~5-10 min first time
./gradlew publishToMavenLocal                       # ~30 sec

# Rebuild only core-jvm (no native deps):
./gradlew :core-jvm:publishToMavenLocal

# Rebuild after Rust source changes:
./gradlew :client-android:buildNativeLibs
./gradlew :client-android:publishToMavenLocal
```

## Push Device Registration

`core-jvm` includes thin Torii helpers for `/v1/notify/devices`. Android apps still obtain FCM tokens from their app layer; the SDK only encodes the signed Torii request:

```kotlin
val request = PushDeviceRequest(accountId, "FCM", fcmToken, listOf("activity"))
transport.registerPushDevice(request, canonicalAuth).join()
transport.unregisterPushDevice(request, canonicalAuth).join()
```

## Verifying Key Registry

Binding-only IVM verifier labels are retired and rejected. Production proof-backed IVM invocation remains closed until the complete native execution relation and finalized State authority are implemented and qualified.

`core-jvm` exposes Torii helpers for `/v1/zk/vk/register` and
`/v1/zk/vk/update`. They validate production verifier backends, required
registry fields, height ranges, and inline verifier-key commitments before
sending the request. Neither request accepts or transmits a private key. Torii
returns HTTP 200 with an unsigned transaction draft. SDK `Signer`
implementations apply Iroha's prehash themselves, so pass
`transactionPayloadBytes()` to `Signer.sign`; use `signingMessageBytes()` only
with an external primitive that signs an already-prehashed message. Attach the
signature to the transaction payload and use the standard transaction ingress.
The `ClientConfig` used by the transport must include an immutable
`LocalSigningContext`; read-only clients may omit it, but draft-producing
mutation routes fail before network I/O when it is absent. The draft parser
binds the exact canonical genesis-derived `NetworkId` and rejects
non-canonical Norito, another network or authority, extra/substituted
instructions, any mismatch in the complete verifying-key record, and signing
messages that do not match the payload prehash.

Use `vkBytes` and `publicInputsSchemaHashHex` from the compiled
confidential-transfer relation. Registration and withdrawal are separate
examples. Request withdrawal only for an existing registration.

```kotlin
val networkId = NetworkId.parse("<canonical_network_id_hash_literal>")
val config = ClientConfig.builder()
    .setLocalSigningContext(LocalSigningContext(networkId))
    // Configure the Torii endpoint and other client policy here.
    .build()
val transport = HttpClientTransport(executor, config)

val registerDraft = transport.registerVerifyingKey(
    VerifyingKeyRegisterRequest(
        authority = "<authority_i105>",
        backend = "pipa-r/pasta",
        name = "vk_main",
        version = 1,
        circuitId = "pipa-r/pasta/confidential-transfer-v1",
        publicInputsSchemaHashHex = publicInputsSchemaHashHex,
        gasScheduleId = "native_pipa_r_default",
        curve = "vesta",
        verifyingKeyBytes = vkBytes,
        status = "Active",
    )
).join()

val updateDraft = transport.updateVerifyingKey(
    VerifyingKeyUpdateRequest(
        authority = "<authority_i105>",
        backend = "pipa-r/pasta",
        name = "vk_main",
        version = 2,
        circuitId = "pipa-r/pasta/confidential-transfer-v1",
        publicInputsSchemaHashHex = publicInputsSchemaHashHex,
        gasScheduleId = "native_pipa_r_default",
        curve = "vesta",
        verifyingKeyBytes = vkBytes,
        status = "Withdrawn",
    )
).join()

check(!registerDraft.submitted)
val registerPayload = registerDraft.transactionPayloadBytes()
val registerSigningMessage = registerDraft.signingMessageBytes()
val registerSignature = signer.sign(registerPayload)
```

## Signing Algorithm Selection

Android apps can now choose the transaction signing
algorithm explicitly:

```kotlin
import org.hyperledger.iroha.sdk.IrohaKeyManager
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.crypto.keystore.KeyGenParameters

val mlDsaManager = IrohaKeyManager.withSoftwareProvider()
val ed25519Manager = IrohaKeyManager.withSoftwareProvider(SigningAlgorithm.ED25519)
val gostManager = IrohaKeyManager.withSoftwareProvider(SigningAlgorithm.GOST_2012_256_A)

val tunedManager = IrohaKeyManager.withDefaultProviders(
    KeyGenParameters.Builder()
        .setSigningAlgorithm(SigningAlgorithm.ML_DSA)
        .build()
)
```

App-level signing defaults to ML-DSA-65. Use `KeySecurityPreference.SOFTWARE_ONLY`
with this suite. Explicit Android Keystore requests through `KeyGenParameters`
default to Ed25519 for hardware-backed keys. `SECP256K1`, `BLS_NORMAL`, `BLS_SMALL`,
`ML_DSA`, the five `GOST_2012_*` variants, and `SM2` use the shared native
bridge and are software-only in this SDK pass, so hardware/StrongBox
preferences fail fast instead of silently downgrading.

For Android Keystore Ed25519 aliases, required hardware preferences are checked
against the selected key's `KeyInfo`, not only provider capability or the
generation request. Unknown provenance fails closed; preferred policies may
downgrade and expose the measured route. Custom `KeyProvider` implementations
must override `outcomeFor(...)` to prove a hardware route, and a preference set
through `KeystoreKeyProvider.withPreference(...)` remains effective for plain
`generate(...)` calls. Deterministic Ed25519 export/import in
`core-jvm` also derives the public key from the private seed at both boundaries,
rejecting substituted public keys and inconsistent input pairs without changing
the v4 bundle layout.

## Resolving Account Aliases

`HttpClientTransport.resolveAccountAlias` posts to Torii's `/v1/aliases/resolve`
endpoint and returns the mapped account id. `AccountAliasResolution.index` is
optional and may be absent for backends that do not expose a deterministic
alias index. Unknown aliases surface as `Optional.empty()` without throwing:

```kotlin
HttpClientTransport.createDefault(config).use { client ->
    val resolved = client.resolveAccountAlias("some_alias@universal").join()
    if (resolved.isPresent) {
        val record = resolved.get()
        println("account_id=${record.accountId} source=${record.source}")
    } else {
        println("alias not found")
    }
}
```

HTTP and SSE use `OkHttpTransportExecutor` on JVM and Android. Client `close()`
cancels that client's calls, open streams and transaction-status polls. Default
clients own their backend; injected backends remain application-owned and can
serve other clients. Closing a client rejects subsequent network operations.

`ToriiEventStreamClient` also owns its stream readers. Closing a handle or client
disposes the response and completes caller cancellation without `onError` or
`onClosed` callbacks. Blocking SSE reads run on the client's own reader executor;
`Builder.setReaderExecutor(...)` explicitly borrows an application executor.
Listeners may close the client from `onOpen`. The client owns the response
before invoking listeners. Stream completion and error notification are
separate signals. Code that needs the listener's result must wait for
`onError` as well as exceptional completion.

Each reconnecting subscription owns its default scheduler. A scheduler passed
to `setExecutor` remains caller-owned. Closing the subscription cancels retries
and closes any stream that finishes opening later. A synchronous opening
failure follows the same retry policy as a later stream failure.

WebSockets use `NettyWebSocketConnector`, injected through
`ToriiWebSocketClient.builder().setWebSocketConnector(connector)`.
`NettyWebSocketConnector.create()` owns its NIO event loop. The constructor
`NettyWebSocketConnector(eventLoopGroup, sslContext)` borrows application
resources; closing it cancels its sessions and pending handshakes without
shutting down the borrowed group. TLS always verifies the hostname.
The connection deadline covers DNS, TCP, TLS and the single HTTP upgrade.
Redirects and failed upgrades are never replayed.

`sendText` and `sendBinary` send complete messages; binary buffers are copied
before a send returns. A successful send future means queue acceptance.
The engine bounds individual frames, aggregate messages, queued bytes and queued
message count, and handles wire ping/pong internally. Callbacks must not block;
they may close their session or connector. Close a subscription to cancel both
its pending handshake and any scheduled reconnect.

Android attestation verification requires an explicit non-empty challenge.
Construct the verifier with `AttestationVerifier.builder(revocationPolicy,
evaluationTimeEpochMillis)` and independently trusted roots. A different policy
or evaluation time requires a new verifier context.

For application TLS, pool or dispatcher configuration, construct an
`OkHttpClient` without application/network interceptors and pass it to
`OkHttpTransportExecutor(client)`. The adapter borrows those resources while
owning its calls. `OkHttpTransportExecutor.create(...)` creates an owned adapter;
its optional scheduling executor remains borrowed, allowing Android applications
to tag their worker threads explicitly. Close the adapter separately when it was
injected into SDK clients. Java consumers use the same types with try-with-resources.

The adapter disables redirects and authentication follow-ups. Signed/mutating
requests dispatch once, including connection loss and `Retry-After: 0`; transport
failures never imply that a submitted transaction was rejected. Buffered bounds
apply after decompression. Close each streaming response/body when finished.

## Reading Kotodama Manifests

`HttpClientTransport.getContractManifest(artifactId, canonicalAuth)` reads
`/v1/contracts/artifacts/{dataspace_id}/{code_hash}` using canonical account authentication and verifies the configured network and exact full-width artifact identity before returning the complete Kotodama V1 manifest model.
The decoder preserves `seiyaku_name`, branded `kotoage`/`hajimari`/`kaizen`
kinds, exact flat-preorder argument and return schemas, access completeness,
triggers, state, error-code, `kotoba`, and provenance metadata. A `List` node
contains only `capacity` and its element subtree immediately follows it. The
decoder rejects unknown fields, legacy nested `element` metadata, incomplete or
trailing tapes, over-depth schemas, noncanonical Norito hash literals,
inconsistent convenience hashes, and drifted interface schemas before returning
the record.

## Musubi V1 registry reads

`MusubiToriiClientV1` is the exact-network authenticated client for the twelve typed
`/v1/musubi/queries/*` POST routes. Its builder requires `LocalSigningContext`, and every method
requires `ToriiCanonicalRequestAuth`. Each exact raw body/path is signed with the configured
`NetworkId` and dispatched with one-shot replay policy. The `sdk.musubi` models preserve structural
package IDs, immutable namespace bindings, canonical structured SemVer
requirements, exact unsigned integers, finalized cursors, archive commitments,
and one exact genesis-derived `NetworkId` without legacy aliases or compatibility decoding.
Unknown fields, unsupported ABI/edition versions, and noncanonical names or
requirements are rejected. Each manifest, verification-lock parent, and
resolver row must use a distinct parent-local alias for every dependency.

The canonical cross-SDK JSON contract is
[`fixtures/musubi/sdk_v1.json`](../fixtures/musubi/sdk_v1.json), owned by the Rust
`iroha_data_model::musubi` surface. Canonical or witness headers cannot be injected through
default transport headers; the client derives them only from the explicit signing values.

The `/v1/musubi/queries/search` route exposes bounded exact-token
description and keyword discovery with a search-specific finalized projection
cursor. It is intentionally independent of dependency resolution.

`findArchiveRetention` submits a sorted, bounded exact archive batch and binds
the response to the requested identities and optional finalized snapshot before
returning any prune classification.

`MusubiInstructionsV1` provides typed Norito builders for registry mutations.
They cover namespace and alias registration, maintainer invitations and roles,
package metadata, archive locations, provider bundle attestations, and signed
pin-outbox inventory updates and checks. Release builders support publication,
yanking, unyanking, and exact digest assertions. Parliament can enact ownership
recovery, permanent alias retargeting, artifact takedown, and policy replacement.

Each builder extends `MusubiInstructionsV1.Mutation` and supplies its own
`barePayload()`. The shared `concreteFrame()` and `toInstructionBox()` methods
use the builder's schema name and wire ID. Transaction encoding preserves the
dynamic pair inline, while standalone boxes use Rust's exact tuple schema.
The fixture tests check each case at all four wire layers against
[`fixtures/musubi/instructions_v1.json`](../fixtures/musubi/instructions_v1.json).

## Motivation

`core-jvm` now ships typed builders for the first dedicated RWA instruction
slice alongside the existing NFT helpers: `RegisterRwaInstruction`,
`TransferRwaInstruction`, `MergeRwasInstruction`, `RedeemRwaInstruction`,
`FreezeRwaInstruction`, `UnfreezeRwaInstruction`, `HoldRwaInstruction`,
`ReleaseRwaInstruction`, `ForceTransferRwaInstruction`,
`SetRwaControlsInstruction`, and RWA-aware `SetKeyValueInstruction` /
`RemoveKeyValueInstruction` targets.

### Kotlin as the standard

Kotlin is the default language for Android development. Migrating from Java makes the SDK consistent with the Android ecosystem and eliminates the friction of Java/Kotlin interop at the call site.

### Java 8 bytecode safety

Android libraries must target Java 8 bytecode. Java 11+ API calls (`String.isBlank()`, `List.of()`, `Files.readString()`) crash at runtime on older Android devices. All modules enforce JDK 8 API compatibility at compile time via `-Xjdk-release=8` — using JDK 9+ APIs is a compilation error, not a silent runtime failure. Kotlin's standard library provides equivalent functions that are safe across all API levels.

### Reflection-free

The original Java SDK used reflection in multiple places (Android API discovery, BouncyCastle loading, keystore operations). Kotlin production sources are reflection-free across `core-jvm`, `client-android`, and `kagemusha-wallet-android`; `scripts/check_kotlin_no_reflection.sh` enforces that contract. BouncyCastle is linked directly, Android keystore APIs are guarded by platform-version checks, and WebSocket clients require callers to inject a connector with `setWebSocketConnector(...)` instead of discovering one at runtime.

### Modular architecture

The original SDK shipped as a single monolith. This rewrite splits it into three artifacts with clear boundaries:

- **`core-jvm`** — pure JVM, no Android framework dependency. Usable in Kotlin Multiplatform modules, JUnit tests without Robolectric, server-side tools, and admin panels. Contains all protocol logic: Norito codec, transaction building, client transport, connect protocol.

- **`client-android`** — Android keystore integration, hardware-backed key generation, device telemetry, and the shared JNI bridge used for ML-DSA-65 signing. Depends on `core-jvm` via `api()` — consumers get all core types transitively.

### Null safety

The Java SDK required defensive null checks at every Kotlin call site (`!!`, `?:`, `?.let {}`). Kotlin's type system makes nullability explicit — parameters that accept null are declared `T?`, everything else is guaranteed non-null by the compiler. This removes most `NullPointerException` risks from consumer apps. Some risk remains at Java interop boundaries (BouncyCastle, JCA) where platform types (`T!`) may hide nullability.

### Testability without Android

`core-jvm` runs on any JVM. Consumers can unit-test transaction building, address encoding, signing, and Norito serialization with plain JUnit — no Android instrumentation, no Robolectric, no emulator.

## Side Dependencies

| Dependency | Version | Used By | Risk |
|-----------|---------|---------|------|
| `org.bouncycastle:bcprov-jdk18on` | 1.86 | `core-jvm` crypto, connect, and deterministic key export | **Binary compatibility** — BouncyCastle releases are not always backward-compatible. Consumer apps that force a different BC version may hit linkage errors at runtime. The SDK links the pinned provider directly and fails clearly when the mandatory implementation is broken; it never probes BouncyCastle through reflection. |
| `com.github.luben:zstd-jni` | 1.5.7-25 | `core-jvm` (Norito compression) | **Native library** — zstd-jni bundles platform-specific `.so`/`.dylib`. On Android, the JNI natives may conflict with other zstd consumers. Compression requires the native library to be available. |


`KagemushaWalletEnrollmentV1` is the thin Android E2–E6 handle registered by trusted
native startup. `KagemushaWalletEnrollmentSessionOriginalsV1(accessToken, dpopProof)`
carries no attestation root: the KeyMint chain carries its own root, pinned by SPKI in
the enrollment policy. `begin` retains the retry identity and returns native-selected
issuer dispatch DATA; `acceptPermit` verifies the rooted signed pre-key permit before
returning the existing-account challenge. Native rechecks the process-bound,
suspend-inclusive elapsed deadline at hardware generation. Restart discards live
authorization while preserving the original server attempt for a fresh signed permit.

The payment key has one hardware plan (design §2.2): StrongBox where the phone declares
it, otherwise the TEE. There is no policy-driven selector, StrongBox-only profile or
refusal plan, so a TEE-only phone enrolls in its TEE. A StrongBox failure before key
creation spends that slot (its alias is never generated again, on API 26–30 and API 31+
alike); the app abandons the attempt, and only an in-memory hardware-choice hint carries
into a fresh slot under a new challenge, which generates in the TEE.

`KagemushaWalletAndroidPlatformV1.enrollmentEvidence(target, policy)` exports the original
leaf-first DER of the exact native-selected payment key and applies the adapter's own
pre-E5 check (design §2.4) right after generation. `policy` is
`AndroidAttestationE1PolicyV1.fromPolicyOriginals(app, enrollment)`, decoded from the exact
canonical E1 policy originals (`KagemushaWalletAppPolicyV1`,
`KagemushaWalletEnrollmentPolicyV1`, checked against `fixtures/kagemusha/wallet_enrollment_policy_v1_vectors.json`).
The check follows the enrollment policy's Android admission order: chain shape, pinned
root and path, key description placement and the documented attestation/KeyMint version
pairs, secure hardware, key properties, the app identity (`attestationApplicationId` in
either list, the package, every signer in the signer set, the version floor) and the
locked, Verified RootOfTrust. It returns `Eligible(certificates)` or `Ineligible(refusal)`
with the closed `KagemushaWalletEnrollmentRefusalV1` reason; attestation version 1
(Keymaster 2) is `ATTESTATION_WITHOUT_APP_IDENTITY`. Revocation and trusted-time validity
stay with the issuer, which remains authoritative. `prepareRequest(certificates)` sends
that chain and nothing else: there is no Play Integrity token, vendor verdict or second
attested key. Native creates/selects the hardware slot, binds existing-account
authorization to exact E5 originals, and retains E5/E6 before returning bytes.
`loadInstalledRuntime()` transfers that same Native owner, including the sources qualified
at installation and its platform custody, into `openEnrolledResult()` for a fresh account
challenge. The lower-level `loadRuntime()` likewise transfers once; neither repeats source
qualification. Closing the transferred enrollment cannot close the new owner. This does not
establish issuer-service, ledger activation or phone qualification. `activation()`
returns exact retained Activate bytes for ledger submission after Bootstrap.

Issuer refusals carry one closed `u16` code (design §2.4), relayed unchanged:
`KagemushaWalletEnrollmentRefusalV1.relayed(code, android = true)` names it and its holder
class (Phone, App, Attempt, Account); zero and unknown codes are protocol errors. The
host-native test pins this table to Native's `enrollmentRefusal` export.
`KagemushaWalletEnrollmentOutcomeV1.fromHeaders` reads an Iroha enrollment service
response and keeps a terminal `Refused` outcome distinct from `DeliveryWithheld` (codes
11/12 at E6 delivery: keep the slot, marker and retained E5 and retry delivery) and
`OutcomeUnknown` (recover; never restart as fresh).

The enrollment handle's explicit `abandon` action permanently closes an unused enrollment
before runtime handoff (design §3.2) and returns an explicit result: `LocalAbandoned` when
no marker exists (the slot is abandoned on the phone and nothing is submitted) or
`Abandonment(frame)` with the exact retained signed frame, byte for byte on every retry,
which the account submits until finalized inclusion is authenticated. A fresh enrollment
may start as soon as either returns. Native refuses once Bootstrap is selected. Closing the
handle only releases ownership. The marker frame is published before an immutable digest
selection, and nothing is returned until both are durable; a missing selected original is
refused. Recovery may complete a missing selection for a present valid original. This local
mechanism does not establish protection against complete filesystem rollback.

### X.509 ownership signing

`ZkX509SigningPreparationV1.prepareOwnershipSigningV1` delegates canonical
Norito X.509 statement preparation to the existing native privacy bridge. Its
`message` is for a P-256 `SHA256withECDSA` signer; `digest` is for a prehash signer.
The application keeps its certificate subject key and normalizes the returned
signature to low-s fixed 64-byte `r || s` before witness construction. Java callers
use the same static Kotlin factory and defensive `getMessage()`/`getDigest()`
accessors. Native unavailability is an explicit error. This API does not acquire
authoritative State, prove credentials, pair hosts, submit, or establish readiness.

## Multisig registration

Build `MultisigSpec(policy, transactionTtlMs)` with a version 1 `MultisigPolicyPayload`.
Each `MultisigMemberPayload(curveId, weight, publicKey)` takes a positive unsigned 16-bit
weight and the canonical public-key bytes. The SDK orders the members by algorithm and
key. Use `spec.accountAddress.toI105(chainDiscriminant)` as the account in
`MultisigRegisterInstruction(accountId, spec)`. The local argument map indexes
`spec.policy.members` in that order. The executor JSON is available through `spec.toJson()`.
