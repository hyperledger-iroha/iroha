package org.hyperledger.iroha.android.client;

import static org.hyperledger.iroha.android.client.CanonicalRequestSigningTestSupport.VERIFYING_KEY_NETWORK_ID;
import static org.hyperledger.iroha.android.client.CanonicalRequestSigningTestSupport.assertCanonicalSignature;
import static org.hyperledger.iroha.android.client.CanonicalRequestSigningTestSupport.signedClientConfig;
import static org.hyperledger.iroha.android.client.HttpClientTransportSubmissionContractTests.compatibleCapabilitiesResponse;
import static org.hyperledger.iroha.android.client.HttpClientTransportSubmissionContractTests.isCapabilitiesRequest;

import java.net.URI;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.Signature;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import java.util.concurrent.atomic.AtomicInteger;
import org.hyperledger.iroha.android.alias.AccountAliasName;
import org.hyperledger.iroha.android.alias.AliasQuoteGuardV1;
import org.hyperledger.iroha.android.alias.AliasSetupModels;
import org.hyperledger.iroha.android.alias.AliasSetupPlanRequestV1;
import org.hyperledger.iroha.android.alias.AliasTransactionPlanV1;
import org.hyperledger.iroha.android.alias.EnsureAlias;
import org.hyperledger.iroha.android.alias.ResolvedAccountAliasV1;
import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.android.crypto.IrohaHash;
import org.hyperledger.iroha.android.model.ContractInvocation;
import org.hyperledger.iroha.android.model.Executable;
import org.hyperledger.iroha.android.model.FeeChargeKind;
import org.hyperledger.iroha.android.model.FeeChargeLimit;
import org.hyperledger.iroha.android.model.FeePaymentIntent;
import org.hyperledger.iroha.android.model.FeeSponsorProgramId;
import org.hyperledger.iroha.android.model.InstructionBox;
import org.hyperledger.iroha.android.model.JsonValue;
import org.hyperledger.iroha.android.model.NetworkId;
import org.hyperledger.iroha.android.model.TransactionPayload;
import org.hyperledger.iroha.android.norito.NoritoJavaCodecAdapter;
import org.hyperledger.iroha.android.norito.MultisigDraftTestFixtures;
import org.hyperledger.iroha.android.model.instructions.TransferWirePayloadEncoder;
import org.hyperledger.iroha.sdk.tx.norito.SignedTransactionEncoder;
import org.hyperledger.iroha.android.nexus.UaidBindingsQuery;
import org.hyperledger.iroha.android.nexus.UaidBindingsResponse;
import org.hyperledger.iroha.android.testing.TestAccountIds;
import org.hyperledger.iroha.android.testing.TestEd25519Keys;
import org.hyperledger.iroha.android.testing.TestNetworkIds;
import org.hyperledger.iroha.android.nexus.UaidPortfolioQuery;
import org.hyperledger.iroha.android.nexus.UaidPortfolioResponse;
import org.hyperledger.iroha.android.testing.TestAssetDefinitionIds;
import org.hyperledger.iroha.sdk.tx.AuthorityWitness;
import org.hyperledger.iroha.sdk.tx.SignedTransaction;
import org.hyperledger.iroha.sdk.tx.SignedTransactionHasher;
import org.hyperledger.iroha.android.sorafs.AnonymityPolicy;
import org.hyperledger.iroha.android.sorafs.GatewayFetchOptions;
import org.hyperledger.iroha.android.sorafs.GatewayFetchRequest;
import org.hyperledger.iroha.android.sorafs.GatewayProvider;
import org.hyperledger.iroha.android.sorafs.TransportPolicy;
import org.hyperledger.iroha.android.sorafs.WriteModeHint;
import org.hyperledger.iroha.android.telemetry.DeviceProfile;
import org.hyperledger.iroha.android.telemetry.DeviceProfileProvider;
import org.hyperledger.iroha.android.telemetry.NetworkContext;
import org.hyperledger.iroha.android.telemetry.NetworkContextProvider;
import org.hyperledger.iroha.android.telemetry.TelemetryOptions;
import org.hyperledger.iroha.android.telemetry.TelemetrySink;
import org.hyperledger.iroha.android.telemetry.TelemetryRecord;
import org.hyperledger.iroha.android.client.transport.TransportRequest;
import org.hyperledger.iroha.android.client.transport.TransportResponse;

public final class HttpClientTransportTests {
  private static final String VPN_HELPER_TICKET_HEX = "5356504e48543100" + "00".repeat(781);
  private static final String VALID_ED25519_PUBLIC_KEY_HEX = TestEd25519Keys.publicKeyHex(0x22);
  private static final String VALID_MLDSA65_PUBLIC_KEY_HEX = "ab".repeat(1_952);
  private static final String ED25519_IDENTITY_KEY_HEX = "01" + "00".repeat(31);
  private static final NetworkId OTHER_NETWORK_ID =
      NetworkId.parse(
          "hash:0E5751C026E543B2E8AB2EB06099DAA1D1E5DF47778F7787FAAB45CDF12FE3A9#6A22");
  private static final String CONTRACT_BUYER_PAYLOAD_DIGEST_HEX =
      "1a2bca00c0768c41d68cf221ca3bdad238de9009a821cf8c9d9c2cd767f5893b";
  private static final String CONTRACT_INPUT_PAYLOAD_DIGEST_HEX =
      "1de11ee478ddf0a3c7d27838af5e8bf430fa8d91ae945f9b2b312b25bff621dc";

  private static FeePaymentIntent feePayment(final Long gasLimit) {
    return FeePaymentIntent.authority(Collections.emptyList(), gasLimit);
  }

  private HttpClientTransportTests() {}
  public static void main(final String[] args) throws Exception {
    submitBuildsToriiRequest();
    submitPropagatesExecutorFailure();
    submitSkipsRetryWhenNetworkRetriesDisabled();
    retryPolicyRecognizesRetryableStatus();
    HttpClientTransportExactReadTests.main(args);
    ledgerExecutedBlockWireIsExactBoundedAndFailClosed();
    privacyCapabilitiesAreTypedAndExact();
    sorafsGatewayFetchUsesConfig();
    submitEmitsNetworkContextTelemetry();
    submitEmitsDeviceProfileTelemetry();
    waitForTransactionStatusEmitsTelemetrySignals();
    pipelineStatusRedactionFailureUsesSignalId();
    uaidPortfolioRequestParsesResponse();
    uaidPortfolioRequestSupportsQuery();
    uaidPortfolioQueryRejectsPaddedSelectorsBeforeDispatch();
    uaidPathLiteralRejectsNoncanonicalInputBeforeDispatch();
    uaidRequestsRespectBasePath();
    uaidBindingsRequestParsesResponse();
    HttpClientTransportApplicationPostAuthTests.runAll();
    HttpClientTransportVpnParserTests.runAll();
    vpnQuoteRequestSignsCanonicalBodyAndParsesOpenLeaseInstruction();
    vpnSessionIdNormalizerAccepts16BytesAndRejects32Bytes();
    ed25519KeyRoutesRejectSmallOrderIdentityPoint();
    feeQuoteRequestSignsExactUnsignedPayloadAndPreservesPayer();
    feeQuoteUsesControllerIdentityAndAllowsCanonicalAliasAuth();
    feeQuoteEnforcesExact64KiBActualResponseLimit();
    feePaymentJsonRequiresExplicitNullableGasLimit();
    feeQuoteRejectsLegacyFlatTransactionIdentityKeys();
    feeQuoteRejectsPayerRevisionAndGasSubstitution();
    feeQuoteValidationBindsComponentsDecisionAndAggregateSponsorCapacity();
    feeSponsorProgramRequestSignsExactSelectorAndParsesLifecycle();
    feeSponsorProgramEnforcesExactJsonAnd64KiBActualResponseLimit();
    feeSponsorProgramRejectsZeroActivationHeight();
    feeSponsorProgramRejectsExplicitNullOptionalFields();
    feeSponsorProgramRejectsSubstitutedResponseId();
    vpnSessionAndReceiptRequestsUseNativeLeaseDtos();
    verifierKeyRegisterAndUpdateReturnUnsignedDrafts();
    verifierKeyRequestsRejectMalformedInputsBeforeRequest();
    verifierKeyDraftCanonicalInstructionUsesU32StatusDiscriminant();
    verifierKeyDraftParserRejectsNonExactOrTamperedResponses();
    verifyingKeyDraftRejectsGenesisTransactionDomain();
    verifierKeyDraftRejectsSemanticSubstitutionBeforeSigning();
    verifierKeyDraftRequiresLocalSigningContextBeforeRequest();
    callContractRequestParsesResponse();
    contractCallUnsignedDraftRejectsRehashedSubstitution();
    contractCallBoundaryConsumesSharedRustArgumentRecordFixture();
    contractCallPreservesUnitAndNestedOptionTags();
    callContractRejectsInvalidEntrypointOrGas();
    callContractResponseRequiresOperationReceipt();
    contractAndMultisigTransactionHashesRequireIrohaHashOfMarker();
    multisigResponseParserRejectsMalformedFields();
    multisigResponseParserBindsAbi22DraftFields();
    callContractRejectsAmbiguousTarget();
    governanceContractRequestParsesResponse();
    resolveAccountAliasRequestParsesResponse();
    resolveRestrictedAccountAliasUsesCanonicalAuthentication();
    aliasSetupPlanningIsCanonicalSignedReadOnlyAndParsesTypedPlan();
    resolveAccountAliasRequestParsesResponseWithoutIndex();
    resolveAccountAliasAllowsNotFound();
    resolveAccountAliasRejectsNonIntegerIndex();
    accountAliasParserRejectsNonExactResponseFields();
    resolveAccountAliasFailsOnMalformedJson();
    invalidateAndCancelDelegatesToExecutor();
    System.out.println("[IrohaAndroid] HTTP client transport tests passed.");
  }

  private static void submitBuildsToriiRequest() throws Exception {
    final CapturingExecutor executor = new CapturingExecutor();
    final RecordingObserver observer = new RecordingObserver();
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://127.0.0.1:8080"))
            .setRequestTimeout(Duration.ofSeconds(15))
            .putDefaultHeader("Authorization", "Bearer token")
            .addObserver(observer)
            .build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);

    final SignedTransaction transaction = transactionWithPayload((byte) 0x01);

    final ClientResponse response = transport.submitTransaction(transaction).join();
    assert response.statusCode() == 202 : "Expected stub executor to return 202";
    assert "accepted".equals(response.message()) : "Executor message should propagate";
    final String expectedHash =
        SignedTransactionHasher.hashHex(transaction);
    final String actualHash = response.hashHex().orElse(null);
    assert actualHash != null : "ClientResponse must expose canonical hash";
    assert expectedHash.equals(actualHash)
        : "Canonical hash must match SignedTransactionHasher output";

    final TransportRequest request = executor.lastRequest;
    assert "POST".equals(request.method()) : "Submit must use POST";
    assert request.timeout() != null && request.timeout().equals(config.requestTimeout())
        : "Request timeout must match config";
    final List<String> contentTypes = request.headers().get("Content-Type");
    assert contentTypes != null && contentTypes.contains("application/x-norito")
        : "Content-Type header must be Norito";
    final List<String> acceptHeaders = request.headers().get("Accept");
    assert acceptHeaders != null
        && acceptHeaders.contains(WireFormatPreference.NORITO_PREFERRED.acceptHeader())
        : "Accept header must include Norito";
    assert request.uri().toString().equals("https://127.0.0.1:8080/v1/pipeline/transactions")
        : "Submit endpoint must target Torii pipeline route";
    final List<String> authHeaders = request.headers().get("Authorization");
    assert authHeaders != null && authHeaders.contains("Bearer token")
        : "Custom headers from config must be applied";

    final byte[] body = request.body();
    final byte[] expected = SignedTransactionEncoder.encodeVersioned(transaction);
    assert java.util.Arrays.equals(body, expected)
        : "Body must include Norito-encoded signed transaction";

    assert observer.requestCount.get() == 2
        : "Observer must see capability GET and submit POST";
    assert observer.responseCount.get() == 2
        : "Observer must see capability and submit responses";
    assert observer.failureCount.get() == 0 : "Observer must not see failure";
  }

  private static void submitPropagatesExecutorFailure() {
    final RuntimeException transportError = new RuntimeException("network down");
    final FailingExecutor executor = new FailingExecutor(transportError);
    final RecordingObserver observer = new RecordingObserver();
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder()
                .setBaseUri(URI.create("https://localhost:8080"))
                .addObserver(observer)
                .build());

    final SignedTransaction transaction = transactionWithPayload((byte) 0x02);

    boolean threw = false;
    try {
      transport.submitTransaction(transaction).join();
    } catch (final RuntimeException ex) {
      threw = true;
      Throwable cause = ex;
      while (cause != transportError && cause.getCause() != null) {
        cause = cause.getCause();
      }
      assert cause == transportError
          : "Capability probe failure must retain the original transport error";
    }
    assert threw : "Expected submit to rethrow executor error";
    assert observer.requestCount.get() == 1 : "Observer must see request";
    assert observer.responseCount.get() == 0 : "No response should be recorded";
    assert observer.failureCount.get() == 1 : "Observer must see failure";
  }

  private static void submitSkipsRetryWhenNetworkRetriesDisabled() {
    final CountingFailingExecutor executor =
        new CountingFailingExecutor(new RuntimeException("network down"));
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://localhost:8080"))
            .setRetryPolicy(
                RetryPolicy.builder()
                    .setMaxAttempts(3)
                    .setBaseDelay(Duration.ZERO)
                    .setRetryOnNetworkError(false)
                    .build())
            .build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);

    final SignedTransaction transaction = transactionWithPayload((byte) 0x03);

    boolean threw = false;
    try {
      transport.submitTransaction(transaction).join();
    } catch (final RuntimeException ex) {
      threw = true;
    }
    assert threw : "Submission should fail when network retries are disabled";
    assert executor.callCount == 1 : "Transport must not retry on network failures when disabled";
  }

  private static void retryPolicyRecognizesRetryableStatus() {
    final RetryPolicy defaultPolicy = RetryPolicy.builder().setMaxAttempts(1).build();
    assert defaultPolicy.isRetryableStatus(503) : "Server errors should be retryable by default";
    assert defaultPolicy.isRetryableStatus(429) : "Too many requests should be retryable by default";
    assert !defaultPolicy.isRetryableStatus(400) : "Client errors should not be retryable";

    final RetryPolicy custom =
        RetryPolicy.builder()
            .setMaxAttempts(1)
            .setRetryOnServerError(false)
            .setRetryOnTooManyRequests(false)
            .addRetryStatusCode(418)
            .build();
    assert !custom.isRetryableStatus(503) : "Server errors must be disabled by policy";
    assert !custom.isRetryableStatus(429) : "429 must be disabled by policy";
    assert custom.isRetryableStatus(418) : "Custom retry codes must be honored";
  }

  private static void ledgerExecutedBlockWireIsExactBoundedAndFailClosed() {
    final byte[] canonical = new byte[] {0x4e, 0x52, 0x54, 0x30};
    final OneResponseExecutor success =
        new OneResponseExecutor(
            new TransportResponse(
                200,
                canonical,
                "ok",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of(Integer.toString(canonical.length))),
                null,
                false));
    final HttpClientTransport client =
        HttpClientTransport.withExecutor(
            success,
            ClientConfig.builder()
                .setBaseUri(URI.create("https://torii.example"))
                .build());
    final byte[] received =
        client
            .getLedgerExecutedBlockWire(new BigInteger("18446744073709551615"))
            .join();
    assert Arrays.equals(canonical, received);
    assert success.requestCount == 1;
    assert "GET".equals(success.lastRequest.method());
    assert "/v1/ledger/block/18446744073709551615".equals(success.lastRequest.uri().getRawPath());
    assert List.of("application/x-norito").equals(success.lastRequest.headers().get("Accept"));
    assert Long.valueOf(32L * 1024L * 1024L).equals(success.lastRequest.maximumResponseBytes());

    for (final BigInteger height :
        List.of(BigInteger.ZERO, BigInteger.valueOf(-1L), BigInteger.ONE.shiftLeft(64))) {
      boolean rejected = false;
      try {
        client.getLedgerExecutedBlockWire(height);
      } catch (final IllegalArgumentException expected) {
        rejected = true;
      }
      assert rejected : "invalid ledger height must fail before dispatch";
    }
    assert success.requestCount == 1 : "invalid heights must not dispatch";

    final List<TransportResponse> hostile =
        List.of(
            new TransportResponse(
                201, canonical, "", Map.of("Content-Type", List.of("application/x-norito")),
                null,
                false),
            new TransportResponse(
                200,
                canonical,
                "",
                Map.of("Content-Type", List.of("application/x-norito; charset=binary")),
                null,
                false),
            new TransportResponse(
                200,
                canonical,
                "",
                Map.of("Content-Type", List.of("application/x-norito", "application/x-norito")),
                null,
                false),
            new TransportResponse(
                200,
                canonical,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of("04")),
                null,
                false),
            new TransportResponse(
                200,
                canonical,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of("5")),
                null,
                false),
            new TransportResponse(
                200,
                new byte[0],
                "",
                Map.of("Content-Type", List.of("application/x-norito")),
                null,
                false));
    for (final TransportResponse response : hostile) {
      boolean rejected = false;
      try {
        HttpClientTransport.withExecutor(
                new OneResponseExecutor(response),
                ClientConfig.builder()
                    .setBaseUri(URI.create("https://torii.example"))
                    .build())
            .getLedgerExecutedBlockWire(1L)
            .join();
      } catch (final CompletionException expected) {
        rejected = true;
      }
      assert rejected : "hostile executed-block response must fail closed";
    }

    final byte[] oversized = new byte[32 * 1024 * 1024 + 1];
    boolean oversizedRejected = false;
    try {
      HttpClientTransport.withExecutor(
              new OneResponseExecutor(
                  new TransportResponse(
                      200,
                      oversized,
                      "",
                      Map.of("Content-Type", List.of("application/x-norito")),
                      null,
                      false)),
              ClientConfig.builder()
                  .setBaseUri(URI.create("https://torii.example"))
                  .build())
          .getLedgerExecutedBlockWire(1L)
          .join();
    } catch (final CompletionException expected) {
      oversizedRejected = true;
    }
    assert oversizedRejected : "oversized executed-block wire must fail closed";
  }

  private static void privacyCapabilitiesAreTypedAndExact() throws Exception {
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final byte[] body =
        HttpClientTransportTestFixtures.privacyCapabilitySnapshotJson()
            .getBytes(StandardCharsets.UTF_8);
    final OneResponseExecutor executor =
        new OneResponseExecutor(
            new TransportResponse(
                200,
                body,
                "ok",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of(Integer.toString(body.length))),
                null,
                false));
    final HttpClientTransport client =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example"));
    boolean legacySnapshotRejected = false;
    try {
      client
          .getPrivacyCapabilities(canonicalAuth("alice@universal", keyPair, 1_700_000_000_000L, "privacy-1"))
          .join();
    } catch (final CompletionException expected) {
      legacySnapshotRejected = true;
    }
    assert legacySnapshotRejected
        : "the retired JSON capability snapshot must not authorize Exact12";
    assert "GET".equals(executor.lastRequest.method());
    assert "/v1/privacy/capabilities".equals(executor.lastRequest.uri().getRawPath());
    final List<String> requestAccepts = new ArrayList<>();
    for (final Map.Entry<String, List<String>> entry :
        executor.lastRequest.headers().entrySet()) {
      if (entry.getKey().equalsIgnoreCase("Accept")) {
        requestAccepts.addAll(entry.getValue());
      }
    }
    assert List.of("application/x-norito").equals(requestAccepts)
        : "privacy capability request must contain exactly one canonical Accept value";
    assert Long.valueOf(256L * 1024L).equals(executor.lastRequest.maximumResponseBytes());

    for (final String defaultAcceptName : List.of("Accept", "aCcEpT")) {
      final OneResponseExecutor blockedExecutor =
          new OneResponseExecutor(
              new TransportResponse(
                  200,
                  body,
                  "ok",
                  Map.of("Content-Type", List.of("application/x-norito")),
                  null,
                  false));
      boolean overrideRejected = false;
      try {
        HttpClientTransport.withExecutor(
                blockedExecutor,
                signedClientConfig("https://torii.example")
                    .toBuilder()
                    .putDefaultHeader(defaultAcceptName, "application/x-norito")
                    .build())
            .getPrivacyCapabilities(
                canonicalAuth("alice@universal", keyPair, 1_700_000_000_000L, "privacy-2"));
      } catch (final IllegalArgumentException expected) {
        overrideRejected = true;
      }
      assert overrideRejected : "default Accept must be rejected case-insensitively";
      assert blockedExecutor.requestCount == 0 : "invalid default Accept must not dispatch";
    }

    final String bodyLength = Integer.toString(body.length);
    final Map<String, List<String>> caseFoldedDuplicateContentType = new LinkedHashMap<>();
    caseFoldedDuplicateContentType.put("Content-Type", List.of("application/x-norito"));
    caseFoldedDuplicateContentType.put("content-type", List.of("application/x-norito"));
    final Map<String, List<String>> caseFoldedDuplicateContentLength = new LinkedHashMap<>();
    caseFoldedDuplicateContentLength.put("Content-Type", List.of("application/x-norito"));
    caseFoldedDuplicateContentLength.put("Content-Length", List.of(bodyLength));
    caseFoldedDuplicateContentLength.put("content-length", List.of(bodyLength));
    final List<TransportResponse> hostileResponses =
        List.of(
            new TransportResponse(
                201, body, "", Map.of("Content-Type", List.of("application/x-norito")),
                null,
                false),
            new TransportResponse(200, body, "", Map.of(), null, false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of("Content-Type", List.of("application/x-norito; charset=binary")),
                null,
                false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of("Content-Type", List.of("Application/X-Norito")),
                null,
                false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of(
                    "Content-Type",
                    List.of("application/x-norito", "application/x-norito")),
                null,
                false),
            new TransportResponse(200, body, "", caseFoldedDuplicateContentType, null, false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of(bodyLength, bodyLength)),
                null,
                false),
            new TransportResponse(200, body, "", caseFoldedDuplicateContentLength, null, false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of("0")),
                null,
                false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of("0" + bodyLength)),
                null,
                false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of("+" + bodyLength)),
                null,
                false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of(bodyLength + " ")),
                null,
                false),
            new TransportResponse(
                200,
                body,
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of("9".repeat(4096))),
                null,
                false),
            new TransportResponse(
                200,
                new byte[0],
                "",
                Map.of(
                    "Content-Type", List.of("application/x-norito"),
                    "Content-Length", List.of("0")),
                null,
                false));
    for (final TransportResponse hostileResponse : hostileResponses) {
      assertPrivacyCapabilitiesResponseRejected(hostileResponse, keyPair);
    }

    assertPrivacyCapabilitiesResponseRejected(
        new TransportResponse(
            200,
            new byte[256 * 1024 + 1],
            "",
            Map.of("Content-Type", List.of("application/x-norito")),
            null,
            false),
        keyPair);
  }

  private static void assertPrivacyCapabilitiesResponseRejected(
      final TransportResponse response, final KeyPair keyPair) {
    boolean rejected = false;
    try {
      HttpClientTransport.withExecutor(
              new OneResponseExecutor(response),
              signedClientConfig("https://torii.example"))
          .getPrivacyCapabilities(
              canonicalAuth("alice@universal", keyPair, 1_700_000_000_000L, "privacy-hostile"))
          .join();
    } catch (final CompletionException expected) {
      rejected = true;
    }
    assert rejected : "hostile privacy capability response must fail closed";
  }

  private static void submitEmitsNetworkContextTelemetry() throws Exception {
    final RecordingTelemetrySink telemetrySink = new RecordingTelemetrySink();
    final TelemetryOptions telemetryOptions =
        TelemetryOptions.builder()
            .setTelemetryRedaction(
                TelemetryOptions.Redaction.builder()
                    .setSaltHex("0a0b0c0d")
                    .setSaltVersion("2026Q1")
                    .build())
            .build();
    final NetworkContextProvider provider =
        () -> Optional.of(NetworkContext.of("wifi", false));

    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            new CapturingExecutor(),
            ClientConfig.builder()
                .setBaseUri(URI.create("https://localhost:8080"))
                .setTelemetryOptions(telemetryOptions)
                .setTelemetrySink(telemetrySink)
                .setNetworkContextProvider(provider)
                .build());

    final SignedTransaction transaction = transactionWithPayload((byte) 0x44);
    final ClientResponse response = transport.submitTransaction(transaction).join();
    assert response.statusCode() == 202 : "Executor should accept submission";

    final RecordingTelemetrySink.GaugeEvent event =
        telemetrySink.lastEvent("android.telemetry.network_context");
    assert event != null : "Telemetry sink should capture network context emission";
    assert "android.telemetry.network_context".equals(event.signalId())
        : "Signal id must match android.telemetry.network_context";
    assert "wifi".equals(event.fields().get("network_type"))
        : "Network type should reflect provider snapshot";
    assert Boolean.FALSE.equals(event.fields().get("roaming"))
        : "Roaming flag should be forwarded as-is";
  }

  private static void submitEmitsDeviceProfileTelemetry() throws Exception {
    final RecordingTelemetrySink telemetrySink = new RecordingTelemetrySink();
    final TelemetryOptions telemetryOptions =
        TelemetryOptions.builder()
            .setTelemetryRedaction(
                TelemetryOptions.Redaction.builder()
                    .setSaltHex("0d0c0b0a")
                    .setSaltVersion("2026Q1")
                    .build())
            .build();
    final DeviceProfileProvider provider = () -> Optional.of(DeviceProfile.of("enterprise"));

    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            new CapturingExecutor(),
            ClientConfig.builder()
                .setBaseUri(URI.create("https://localhost:8080"))
                .setTelemetryOptions(telemetryOptions)
                .setTelemetrySink(telemetrySink)
                .setDeviceProfileProvider(provider)
                .build());

    final SignedTransaction transaction = transactionWithPayload((byte) 0x66);
    final ClientResponse response = transport.submitTransaction(transaction).join();
    assert response.statusCode() == 202 : "Executor should accept submission";

    final RecordingTelemetrySink.GaugeEvent event =
        telemetrySink.lastEvent("android.telemetry.device_profile");
    assert event != null : "Telemetry sink should capture device profile emission";
    assert "enterprise".equals(event.fields().get("profile_bucket"))
        : "Profile bucket should match provider snapshot";
  }

  private static void waitForTransactionStatusEmitsTelemetrySignals() {
    final RecordingTelemetrySink telemetrySink = new RecordingTelemetrySink();
    final TelemetryOptions telemetryOptions =
        TelemetryOptions.builder()
            .setTelemetryRedaction(
                TelemetryOptions.Redaction.builder()
                    .setSaltHex("0a0b0c0d")
                    .setSaltVersion("2026Q2")
                    .build())
            .build();
    final String hashHex =
        "deadbeefcafefeeddeadbeefcafefeeddeadbeefcafefeeddeadbeefcafefeed";
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            new ScriptedExecutor(
                new TransportResponse(
                    200, statusPayload(hashHex, "Queued"), "", Map.of(), null, false),
                new TransportResponse(
                    200, statusPayload(hashHex, "Applied"), "", Map.of(), null, false)),
            ClientConfig.builder()
                .setBaseUri(URI.create("https://status-telemetry.test:8080"))
                .setTelemetryOptions(telemetryOptions)
                .setTelemetrySink(telemetrySink)
                .build());

    final Map<String, Object> payload =
        transport
            .waitForTransactionStatus(
                hashHex, PipelineStatusOptions.builder().intervalMillis(0L).build())
            .join();
    assert "Applied".equals(PipelineStatusExtractor.extractStatusKind(payload).orElse(null))
        : "Expected authoritative applied status";

    final List<Map<String, Object>> signals =
        telemetrySink.eventsBySignal("android.torii.pipeline.status");
    assert signals.size() == 2 : "Expected pending and success telemetry events";
    final Map<String, Object> pending = signals.get(0);
    final Map<String, Object> success = signals.get(1);
    final String expectedAuthorityHash =
        telemetryOptions
            .redaction()
            .hashAuthority("status-telemetry.test:8080")
            .orElseThrow(() -> new IllegalStateException("authority hash missing"));

    assert expectedAuthorityHash.equals(pending.get("authority_hash"))
        : "Pending signal must carry hashed authority";
    assert hashHex.equals(pending.get("tx_hash"))
        : "Pending signal must carry transaction hash";
    assert "Queued".equals(pending.get("status_kind"))
        : "Pending signal must record the canonical queued status kind";
    assert "pending".equals(pending.get("outcome"))
        : "Pending signal must use pending outcome";
    assert ((Number) pending.get("attempts")).intValue() == 1
        : "Pending signal must record first attempt";

    assert expectedAuthorityHash.equals(success.get("authority_hash"))
        : "Success signal must carry hashed authority";
    assert hashHex.equals(success.get("tx_hash"))
        : "Success signal must carry transaction hash";
    assert "Applied".equals(success.get("status_kind"))
        : "Success signal must record applied status";
    assert "success".equals(success.get("outcome"))
        : "Success signal must use success outcome";
    assert ((Number) success.get("attempts")).intValue() == 2
        : "Success signal must reflect attempt count";
  }

  private static void pipelineStatusRedactionFailureUsesSignalId() {
    final RecordingTelemetrySink telemetrySink = new RecordingTelemetrySink();
    final TelemetryOptions telemetryOptions =
        TelemetryOptions.builder()
            .setTelemetryRedaction(
                TelemetryOptions.Redaction.builder()
                    .setSaltHex("0e0f1011")
                    .setSaltVersion("2026Q3")
                    .build())
            .build();
    final String hashHex =
        "beadfeedbeadfeedbeadfeedbeadfeedbeadfeedbeadfeedbeadfeedbeadfeed";
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            new ScriptedExecutor(
                new TransportResponse(
                    200, statusPayload(hashHex, "Applied"), "", Map.of(), null, false)),
            ClientConfig.builder()
                .setBaseUri(URI.create("http:/")) // No authority -> redaction failure path.
                .setTelemetryOptions(telemetryOptions)
                .setTelemetrySink(telemetrySink)
                .build());

    transport
        .waitForTransactionStatus(
            hashHex, PipelineStatusOptions.builder().intervalMillis(0L).build())
        .join();

    final List<Map<String, Object>> failures =
        telemetrySink.eventsBySignal("android.telemetry.redaction.failure");
    boolean found = false;
    for (final Map<String, Object> fields : failures) {
      if ("android.torii.pipeline.status".equals(fields.get("signal_id"))) {
        assert "blank_authority".equals(fields.get("reason"))
            : "Redaction failure must report the blank authority reason";
        found = true;
        break;
      }
    }
    assert found : "Pipeline status redaction failures must reference the pipeline status signal";
  }

  private static void sorafsGatewayFetchUsesConfig() throws Exception {
    final CapturingExecutor executor = new CapturingExecutor();
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://torii.example:8080"))
            .setSorafsGatewayUri(URI.create("https://gateway.example/"))
            .setRequestTimeout(Duration.ofSeconds(12))
            .putDefaultHeader("X-Trace", "android-client")
            .build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);

    final GatewayProvider provider =
        GatewayProvider.builder()
            .setName("primary")
            .setProviderIdHex("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff")
            .setGatewayPublicKeyHex(VALID_ED25519_PUBLIC_KEY_HEX)
            .setBaseUrl("https://storage.example/")
            .setStreamTokenBase64("dG9rZW4=")
            .build();

    final GatewayFetchRequest request =
        GatewayFetchRequest.builder()
            .setManifestIdHex("deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef")
            .setChunkerHandle("sorafs.sf1@1.0.0")
            .setOptions(
                GatewayFetchOptions.builder()
                    .setTelemetryRegion("us-east-1")
                    .setTransportPolicy(TransportPolicy.DIRECT_ONLY)
                    .setAnonymityPolicy(AnonymityPolicy.ANON_STRICT_PQ)
                    .setWriteModeHint(WriteModeHint.READ_ONLY)
                    .build())
            .addProvider(provider)
            .build();

    final ClientResponse response = transport.sorafsGatewayFetch(request).join();
    assert response.statusCode() == 202 : "Gateway fetch should surface executor status";

    final TransportRequest requestSent = executor.lastRequest;
    assert requestSent != null : "Executor should capture request";
    assert requestSent.uri().toString().equals(
            "https://gateway.example/v1/sorafs/gateway/fetch")
        : "Gateway URI must use the canonical origin and fixed fetch endpoint";
    assert requestSent.headers().getOrDefault("Content-Type", List.of()).contains("application/json")
        : "Gateway fetch must set JSON content type";
    assert requestSent.headers().getOrDefault("X-Trace", List.of()).contains("android-client")
        : "Custom headers should propagate";

    final String body = readBody(requestSent);
    assert body.equals(request.toJsonString()) : "Request body must serialise fetch payload";
  }

  private static void uaidPortfolioRequestParsesResponse() {
    final String hex =
        "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    final String assetDefinitionId = TestAssetDefinitionIds.TERTIARY;
    final String json =
        ("{"
            + "\"uaid\":\"uaid:"
            + hex
            + "\","
            + "\"totals\":{\"accounts\":2,\"positions\":3},"
            + "\"dataspaces\":[{"
            + "\"dataspace_id\":42,"
            + "\"dataspace_alias\":\"sandbox\","
            + "\"accounts\":[{"
            + "\"account_id\":\"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ\","
            + "\"label\":\"Primary\","
            + "\"assets\":[{"
            + "\"asset_id\":\""
            + assetDefinitionId
            + "#soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"
            + "\",\"asset_definition_id\":\""
            + assetDefinitionId
            + "\",\"quantity\":\"42\""
            + "}]"
            + "}]"
            + "}]"
            + "}");
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://torii.example"))
            .putDefaultHeader("X-Test", "uaid")
            .build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);

    final UaidPortfolioResponse response =
        transport.getUaidPortfolio("uaid:" + hex).join();
    assert response.uaid().equals("uaid:" + hex)
        : "UAID literal must be preserved";
    assert response.totals().accounts() == 2 : "Accounts total should parse";
    assert response.totals().positions() == 3 : "Positions total should parse";
    assert response.dataspaces().size() == 1 : "Expected one dataspace entry";
    final UaidPortfolioResponse.UaidPortfolioDataspace dataspace = response.dataspaces().get(0);
    assert dataspace.dataspaceId() == 42 : "Dataspace ID mismatch";
    assert "sandbox".equals(dataspace.dataspaceAlias())
        : "Dataspace alias mismatch";
    assert dataspace.accounts().size() == 1 : "Expected single account entry";
    final UaidPortfolioResponse.UaidPortfolioAccount account =
        dataspace.accounts().get(0);
    assert "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ".equals(account.accountId())
        : "Account ID mismatch";
    assert "Primary".equals(account.label()) : "Account label mismatch";
    assert account.assets().size() == 1 : "Expected single asset entry";
    final UaidPortfolioResponse.UaidPortfolioAsset asset = account.assets().get(0);
    assert (assetDefinitionId + "#soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ").equals(asset.assetId())
        : "Asset ID mismatch";
    assert assetDefinitionId.equals(asset.assetDefinitionId()) : "Asset definition mismatch";
    assert "42".equals(asset.quantity()) : "Asset quantity mismatch";

    final TransportRequest request = executor.lastRequest();
    assert request != null : "UAID request must be captured";
    assert "GET".equals(request.method()) : "UAID portfolio must use GET";
    assert request.headers().getOrDefault("Accept", List.of()).contains("application/json")
        : "Accept header must request JSON";
    assert request.headers().getOrDefault("X-Test", List.of()).contains("uaid")
        : "Custom headers must propagate";
    assert request.uri()
        .toString()
        .equals("https://torii.example/v1/accounts/uaid%3A" + hex + "/portfolio")
        : "Request URI must percent-encode UAID literal";
  }

  private static void uaidPortfolioRequestSupportsQuery() {
    final String hex =
        "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff0102030405060708090a0b0c0d0e0f11";
    final String assetDefinitionId = TestAssetDefinitionIds.TERTIARY;
    final String json =
        "{"
            + "\"uaid\":\"uaid:"
            + hex
            + "\","
            + "\"totals\":{\"accounts\":0,\"positions\":0},"
            + "\"dataspaces\":[]"
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://torii.example"))
            .build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);

    final UaidPortfolioQuery query =
        UaidPortfolioQuery.builder().setAssetId(assetDefinitionId).build();
    transport.getUaidPortfolio("uaid:" + hex, query).join();

    final TransportRequest request = executor.lastRequest();
    assert request != null : "UAID request must be captured";
    assert request
        .uri()
        .toString()
        .equals(
            "https://torii.example/v1/accounts/uaid%3A"
                + hex
                + "/portfolio?asset_id="
                + assetDefinitionId)
        : "UAID portfolio query must include the exact asset_id filter";
  }

  private static void uaidPortfolioQueryRejectsPaddedSelectorsBeforeDispatch() {
    final String hex =
        "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff0102030405060708090a0b0c0d0e0f11";
    final String assetDefinitionId = TestAssetDefinitionIds.TERTIARY;
    final String json =
        "{"
            + "\"uaid\":\"uaid:"
            + hex
            + "\","
            + "\"totals\":{\"accounts\":0,\"positions\":0},"
            + "\"dataspaces\":[]"
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example")).build());

    transport
        .getUaidPortfolio(
            "uaid:" + hex,
            UaidPortfolioQuery.builder().setAssetId(assetDefinitionId).build())
        .join();
    final TransportRequest before = executor.lastRequest();

    expectIllegalArgument(
        () ->
            transport.getUaidPortfolio(
                "uaid:" + hex,
                UaidPortfolioQuery.builder().setAssetId(" " + assetDefinitionId).build()),
        "UAID portfolio asset selector must reject leading whitespace");
    assert executor.lastRequest() == before
        : "Padded asset selector must fail before sending an HTTP request";

    expectIllegalArgument(
        () ->
            transport.getUaidPortfolio(
                "uaid:" + hex,
                UaidPortfolioQuery.builder().setAssetId(assetDefinitionId + " ").build()),
        "UAID portfolio asset selector must reject trailing whitespace");
    assert executor.lastRequest() == before
        : "Padded asset selector must fail before sending an HTTP request";
  }

  private static void uaidPathLiteralRejectsNoncanonicalInputBeforeDispatch() {
    final String hex =
        "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff0102030405060708090a0b0c0d0e0f11";
    final String json =
        "{"
            + "\"uaid\":\"uaid:"
            + hex
            + "\","
            + "\"totals\":{\"accounts\":0,\"positions\":0},"
            + "\"dataspaces\":[]"
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example")).build());

    transport.getUaidPortfolio("uaid:" + hex).join();
    final TransportRequest before = executor.lastRequest();
    assert before != null : "UAID positive request must be captured";

    for (final String uaid :
        new String[] {
          hex,
          "UAID:" + hex,
          "uaid:" + hex.toUpperCase(),
          " uaid:" + hex,
          "uaid:" + hex + " ",
          "uaid: " + hex
        }) {
      expectIllegalArgument(
          () -> transport.getUaidPortfolio(uaid),
          "UAID path literal must reject noncanonical spelling before dispatch");
      assert executor.lastRequest() == before
          : "Noncanonical UAID path literal must fail before sending an HTTP request";
    }
  }

  private static void uaidRequestsRespectBasePath() {
    final String hex =
        "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    final String json =
        "{\"uaid\":\"uaid:"
            + hex
            + "\",\"totals\":{\"accounts\":0,\"positions\":0},\"dataspaces\":[]}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://torii.example/api"))
            .build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);

    transport.getUaidPortfolio("uaid:" + hex).join();

    final TransportRequest request = executor.lastRequest();
    assert request != null : "UAID request should be captured";
    assert request
        .uri()
        .toString()
        .equals("https://torii.example/api/v1/accounts/uaid%3A" + hex + "/portfolio")
        : "UAID endpoints must preserve baseUri path segments";
  }

  private static void uaidBindingsRequestParsesResponse() {
    final String hex =
        "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    final String json =
        "{"
            + "\"uaid\":\"uaid:"
            + hex
            + "\","
            + "\"dataspaces\":[{"
            + "\"dataspace_id\":7,"
            + "\"dataspace_alias\":null,"
            + "\"accounts\":[\"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ\",\"soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8\"]"
            + "}]"
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final ClientConfig config =
        ClientConfig.builder().setBaseUri(URI.create("https://torii.example")).build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);

    final UaidBindingsQuery query = UaidBindingsQuery.builder().build();
    final UaidBindingsResponse response =
        transport.getUaidBindings("uaid:" + hex, query).join();
    assert response.dataspaces().size() == 1 : "Expected bindings entry";
    final UaidBindingsResponse.UaidBindingsDataspace dataspace = response.dataspaces().get(0);
    assert dataspace.dataspaceId() == 7 : "Dataspace ID mismatch";
    assert dataspace.accounts().size() == 2 : "Account bindings mismatch";

    final TransportRequest request = executor.lastRequest();
    assert request.uri()
        .toString()
        .equals(
            "https://torii.example/v1/space-directory/uaids/uaid%3A" + hex)
        : "Bindings URI must encode UAID literal and query";
  }

  private static void assertParseFails(final String label, final Runnable parse) {
    try {
      parse.run();
      assert false : "expected non-exact " + label + " to fail";
    } catch (final RuntimeException expected) {
      assert expected.getMessage() == null || expected.getMessage().contains(label)
          : label + " failure should mention field, got " + expected;
    }
  }

  private static void vpnQuoteRequestSignsCanonicalBodyAndParsesOpenLeaseInstruction()
      throws Exception {
    final String quoteId = "11".repeat(32);
    final String meteringKey = VALID_ED25519_PUBLIC_KEY_HEX;
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            201, vpnQuoteJson(quoteId, meteringKey).getBytes(StandardCharsets.UTF_8));
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth("alice@universal", keyPair, 1_700_000_000_000L, "vpn-nonce-1");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example/api"));

    final VpnQuote quote =
        transport.createVpnQuote(new VpnQuoteCreateRequest("low-latency", "0x" + meteringKey), auth)
            .join();

    assert quoteId.equals(quote.quoteId()) : "VPN quote id mismatch";
    assert quoteId.equals(quote.leaseIdHex()) : "VPN lease id mismatch";
    assert meteringKey.equals(quote.meteringPublicKeyHex()) : "VPN metering key mismatch";
    assert quote.openLeaseInstruction() != null : "VPN quote must include open lease instruction";
    assert "iroha.instruction.v1::vpn::OpenVpnLeaseEscrow"
        .equals(quote.openLeaseInstruction().wireId()) : "Open lease wire id mismatch";

    final TransportRequest request = executor.lastRequest();
    assert "POST".equals(request.method()) : "VPN quote must use POST";
    assert request.uri().toString().equals("https://torii.example/api/v1/vpn/quotes")
        : "VPN quote URI mismatch";
    assert readBody(request)
        .equals("{\"exit_class\":\"low-latency\",\"metering_public_key_hex\":\"" + meteringKey + "\"}")
        : "VPN quote body mismatch";
    assert "alice@universal".equals(request.headers().get(CanonicalRequestSigner.HEADER_ACCOUNT).get(0))
        : "VPN quote account header mismatch";
    assert "1700000000000"
        .equals(request.headers().get(CanonicalRequestSigner.HEADER_TIMESTAMP_MS).get(0))
        : "VPN quote timestamp header mismatch";
    assert "vpn-nonce-1".equals(request.headers().get(CanonicalRequestSigner.HEADER_NONCE).get(0))
        : "VPN quote nonce header mismatch";
    assertCanonicalSignature(request, keyPair.getPublic(), 1_700_000_000_000L, "vpn-nonce-1");
  }

  private static void vpnSessionIdNormalizerAccepts16BytesAndRejects32Bytes() {
    final String sessionId = "ab".repeat(16);
    assert sessionId.equals(
            HttpClientTransport.normalizeHex16(
                "0X" + sessionId.toUpperCase(Locale.ROOT), "sessionId"))
        : "VPN session ids must normalize as 16-byte hex";
    try {
      HttpClientTransport.normalizeHex16("ab".repeat(32), "sessionId");
      assert false : "VPN session ids must reject 32-byte values";
    } catch (final IllegalArgumentException expected) {
      // Expected.
    }
  }

  private static void ed25519KeyRoutesRejectSmallOrderIdentityPoint() {
    expectIllegalArgument(
        () ->
            HttpClientTransport.buildVpnQuoteCreatePayload(
                "standard", ED25519_IDENTITY_KEY_HEX),
        "VPN quote creation must reject a small-order Ed25519 metering key");
    expectIllegalArgument(
        () ->
            HttpClientTransport.buildVpnSessionCreatePayload(
                "standard", "11".repeat(32), "22".repeat(32), ED25519_IDENTITY_KEY_HEX),
        "VPN session creation must reject a small-order Ed25519 metering key");
    expectRuntimeException(
        () ->
            VpnJsonParser.parseQuote(
                vpnQuoteJson("11".repeat(32), ED25519_IDENTITY_KEY_HEX)
                    .getBytes(StandardCharsets.UTF_8)),
        "VPN quote parsing must reject a small-order Ed25519 metering key");

  }

  private static AuthorityWitness quoteWitness(final int seed) {
    return TestAccountIds.ed25519Witness(seed);
  }

  private static void feeQuoteRequestSignsExactUnsignedPayloadAndPreservesPayer()
      throws Exception {
    final String authority = TestAccountIds.ed25519Authority(0x18);
    final String responseBody =
        "{\"intent\":{\"payer\":\"authority\",\"value\":{\"charge_limits\":[],"
            + "\"gas_limit\":9000}},\"observation\":{\"ledger_time_ms\":42,"
            + "\"next_block_height\":7,\"route_dataspace_id\":0},"
            + "\"components\":[],\"capacities\":[],\"decision\":{\"status\":\"accepted\","
            + "\"value\":{\"debit_source\":{\"kind\":\"account\",\"value\":\""
            + authority
            + "\"},\"program_revision\":null}}}";
    final StubResponseExecutor executor =
        feeQuoteResponseExecutor(
            200, responseBody.getBytes(StandardCharsets.UTF_8), "application/json");
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth(authority, keyPair, 1_700_000_000_020L, "fee-quote-1");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example/api"));
    final Map<String, Object> unsignedPayload = new LinkedHashMap<>();
    unsignedPayload.put(
        "domain",
        Map.of("kind", "network", "value", VERIFYING_KEY_NETWORK_ID.literal()));
    unsignedPayload.put("authority", authority);
    unsignedPayload.put("fee_payment", feePayment(9_000L).toJsonMap());

    final FeeQuoteResponse quote = transport.quoteFees(unsignedPayload, quoteWitness(0x18), auth).join();

    assert quote.intent() instanceof FeePaymentIntent.Authority
        : "fee quote payer must remain authority";
    assert Long.valueOf(9_000L).equals(quote.intent().gasLimit())
        : "fee quote gas bound mismatch";
    assert ((Number) quote.observation().get("next_block_height")).longValue() == 7L
        : "fee quote observation mismatch";
    final TransportRequest request = executor.lastRequest();
    assert "POST".equals(request.method()) : "fee quote must use POST";
    assert "https://torii.example/api/v1/fees/quote".equals(request.uri().toString())
        : "fee quote URI mismatch";
    assert Long.valueOf(64L * 1024L).equals(request.maximumResponseBytes())
        : "fee quote response limit mismatch";
    @SuppressWarnings("unchecked")
    final Map<String, Object> requestBody =
        (Map<String, Object>) JsonParser.parse(readBody(request));
    assert unsignedPayload.equals(requestBody.get("payload")) : "unsigned payload changed";
    assert quoteWitness(0x18).boundJson(authority).equals(requestBody.get("authority_witness"))
        : "transaction witness changed";
    expectIllegalArgument(
        () -> transport.quoteFees(unsignedPayload, quoteWitness(0x19), auth),
        "fee quote must reject an unrelated transaction key");
    assertCanonicalSignature(request, keyPair.getPublic(), 1_700_000_000_020L, "fee-quote-1");

    expectIllegalArgument(
        () ->
            transport.quoteFees(
                unsignedPayload, quoteWitness(0x18),
                canonicalAuth(TestAccountIds.ed25519Authority(0x19), keyPair, null, null)),
        "fee quote must reject an auth payer mismatch");
    assert executor.lastRequest() == request : "payer mismatch must fail before dispatch";
  }

  private static byte[] authorityFeeQuoteResponse(final String debitAccount) {
    return ("{\"intent\":{\"payer\":\"authority\",\"value\":{\"charge_limits\":[],"
            + "\"gas_limit\":9000}},\"observation\":{\"ledger_time_ms\":42,"
            + "\"next_block_height\":7,\"route_dataspace_id\":0},\"components\":[],"
            + "\"capacities\":[],\"decision\":{\"status\":\"accepted\",\"value\":{"
            + "\"debit_source\":{\"kind\":\"account\",\"value\":\""
            + debitAccount
            + "\"},\"program_revision\":null}}}")
        .getBytes(StandardCharsets.UTF_8);
  }

  private static StubResponseExecutor feeQuoteResponseExecutor(
      final int statusCode, final byte[] body, final String contentType) {
    return new StubResponseExecutor(
        statusCode,
        body,
        "accepted",
        Map.of("Content-Type", List.of(contentType)));
  }

  private static void feeQuoteUsesControllerIdentityAndAllowsCanonicalAliasAuth()
      throws Exception {
    final String canonicalAuthority = TestAccountIds.ed25519Authority(0x1d);
    final String alternateAuthority =
        AccountAddress.parseEncoded(canonicalAuthority, null).toI105(42);
    final StubResponseExecutor executor =
        feeQuoteResponseExecutor(
            200, authorityFeeQuoteResponse(canonicalAuthority), "application/json");
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example"));
    final Map<String, Object> unsignedPayload = new LinkedHashMap<>();
    unsignedPayload.put(
        "domain",
        Map.of("kind", "network", "value", VERIFYING_KEY_NETWORK_ID.literal()));
    unsignedPayload.put("authority", alternateAuthority);
    unsignedPayload.put("fee_payment", feePayment(9_000L).toJsonMap());

    transport
        .quoteFees(unsignedPayload, quoteWitness(0x1d), canonicalAuth(canonicalAuthority, keyPair, null, null))
        .join();
    transport
        .quoteFees(unsignedPayload, quoteWitness(0x1d), canonicalAuth("wallet@universal", keyPair, null, null))
        .join();

    assert "wallet@universal".equals(
        executor
            .lastRequest()
            .headers()
            .get(CanonicalRequestSigner.HEADER_ACCOUNT)
            .get(0)) : "canonical alias auth must be sent to Torii for resolution";
  }

  private static void feeQuoteEnforcesExact64KiBActualResponseLimit() throws Exception {
    final String authority = TestAccountIds.ed25519Authority(0x1e);
    final byte[] response = authorityFeeQuoteResponse(authority);
    final byte[] exactResponse = Arrays.copyOf(response, 64 * 1024);
    Arrays.fill(exactResponse, response.length, exactResponse.length, (byte) ' ');
    final byte[] oversizedResponse = Arrays.copyOf(response, 64 * 1024 + 1);
    Arrays.fill(oversizedResponse, response.length, oversizedResponse.length, (byte) ' ');
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth = canonicalAuth(authority, keyPair, null, null);
    final Map<String, Object> unsignedPayload = new LinkedHashMap<>();
    unsignedPayload.put(
        "domain",
        Map.of("kind", "network", "value", VERIFYING_KEY_NETWORK_ID.literal()));
    unsignedPayload.put("authority", authority);
    unsignedPayload.put("fee_payment", feePayment(9_000L).toJsonMap());
    final StubResponseExecutor exactExecutor =
        feeQuoteResponseExecutor(200, exactResponse, "application/json");
    final HttpClientTransport exactTransport =
        HttpClientTransport.withExecutor(
            exactExecutor,
            signedClientConfig("https://torii.example"));

    exactTransport.quoteFees(unsignedPayload, quoteWitness(0x1e), auth).join();
    assert Long.valueOf(64L * 1024L).equals(
        exactExecutor.lastRequest().maximumResponseBytes())
        : "fee quote request must carry the exact 64 KiB limit";

    final HttpClientTransport oversizedTransport =
        HttpClientTransport.withExecutor(
            feeQuoteResponseExecutor(200, oversizedResponse, "application/json"),
            signedClientConfig("https://torii.example"));
    expectCompletionIllegalArgument(
        oversizedTransport.quoteFees(unsignedPayload, quoteWitness(0x1e), auth),
        "fee quote must reject a 65,537-byte actual response");

    final HttpClientTransport oversizedErrorTransport =
        HttpClientTransport.withExecutor(
            feeQuoteResponseExecutor(400, oversizedResponse, "application/json"),
            signedClientConfig("https://torii.example"));
    expectCompletionIllegalArgument(
        oversizedErrorTransport.quoteFees(unsignedPayload, quoteWitness(0x1e), auth),
        "fee quote must reject a 65,537-byte error response");

    final HttpClientTransport wrongMediaTransport =
        HttpClientTransport.withExecutor(
            feeQuoteResponseExecutor(200, response, "text/plain"),
            signedClientConfig("https://torii.example"));
    boolean wrongMediaRejected = false;
    try {
      wrongMediaTransport.quoteFees(unsignedPayload, quoteWitness(0x1e), auth).join();
    } catch (final CompletionException error) {
      wrongMediaRejected =
          error.getCause() instanceof IllegalStateException
              && error
                  .getCause()
                  .getMessage()
                  .contains("Content-Type must be exactly application/json");
    }
    assert wrongMediaRejected : "fee quote must reject a non-JSON success response media type";
  }


  private static void feePaymentJsonRequiresExplicitNullableGasLimit() {
    final Object missingGas =
        JsonParser.parse("{\"payer\":\"authority\",\"value\":{\"charge_limits\":[]}}");
    expectIllegalArgument(
        () -> FeePaymentJson.parse(missingGas, "fee payment"),
        "fee payment JSON must require gas_limit even when it is null");

    final Object explicitNull =
        JsonParser.parse(
            "{\"payer\":\"authority\",\"value\":{\"charge_limits\":[],\"gas_limit\":null}}");
    final FeePaymentIntent parsed = FeePaymentJson.parse(explicitNull, "fee payment");
    assert parsed instanceof FeePaymentIntent.Authority
        : "explicitly null fee gas must preserve the authority payer";
    assert parsed.gasLimit() == null : "explicitly null fee gas must remain absent";
  }

  private static void feeQuoteRejectsLegacyFlatTransactionIdentityKeys() throws Exception {
    final CapturingExecutor executor = new CapturingExecutor();
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example")).build());
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    for (final String legacyField : List.of("chain", "chainId", "chain_id")) {
      final Map<String, Object> unsignedPayload = new LinkedHashMap<>();
      unsignedPayload.put(
          "domain",
          Map.of("kind", "network", "value", VERIFYING_KEY_NETWORK_ID.literal()));
      unsignedPayload.put(legacyField, VERIFYING_KEY_NETWORK_ID.literal());
      unsignedPayload.put("authority", "alice@universal");
      unsignedPayload.put("fee_payment", feePayment(9_000L).toJsonMap());
      expectIllegalArgument(
          () ->
              transport.quoteFees(
                  unsignedPayload, quoteWitness(0x18), canonicalAuth("alice@universal", keyPair, null, null)),
          "fee quote must reject legacy flat transaction identity key " + legacyField);
      assert executor.lastRequest == null : "legacy identity must fail before dispatch";
    }
  }

  private static void feeSponsorProgramRequestSignsExactSelectorAndParsesLifecycle()
      throws Exception {
    final String sponsor = TestAccountIds.ed25519Authority(0x37);
    final String responseSponsor =
        AccountAddress.parseEncoded(sponsor, null).toI105(42);
    final String responseBody =
        "{\"id\":{\"sponsor\":\""
            + responseSponsor
            + "\",\"name\":\"wallet_fx\"},"
            + "\"payout_account\":\""
            + sponsor
            + "\","
            + "\"lifecycle\":{\"state\":\"active\",\"value\":null},"
            + "\"active_revision\":3,\"staged_revision\":4,"
            + "\"scheduled_activation\":{\"revision\":4,\"activate_at_height\":100}}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            200,
            responseBody.getBytes(StandardCharsets.UTF_8),
            "accepted",
            Map.of("Content-Type", List.of("application/json")));
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth("alice@universal", keyPair, 1_700_000_000_021L, "fee-program-1");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example/api"));

    final FeeSponsorProgramResponse program =
        transport
            .getFeeSponsorProgram(new FeeSponsorProgramId(sponsor, "wallet_fx"), auth)
            .join();

    assert responseSponsor.equals(program.id().sponsor()) : "fee sponsor account mismatch";
    assert "wallet_fx".equals(program.id().name()) : "fee sponsor program name mismatch";
    assert sponsor.equals(program.payoutAccount()) : "fee sponsor payout mismatch";
    assert program.lifecycle() == FeeSponsorProgramLifecycle.ACTIVE
        : "fee sponsor lifecycle mismatch";
    assert Long.valueOf(3L).equals(program.activeRevision())
        : "fee sponsor active revision mismatch";
    assert Long.valueOf(4L).equals(program.stagedRevision())
        : "fee sponsor staged revision mismatch";
    assert program.scheduledActivation() != null : "missing scheduled activation";
    assert program.scheduledActivation().revision() == 4L
        : "scheduled activation revision mismatch";
    assert program.scheduledActivation().activateAtHeight() == 100L
        : "scheduled activation height mismatch";
    final TransportRequest request = executor.lastRequest();
    assert "POST".equals(request.method()) : "fee sponsor lookup must use POST";
    assert "https://torii.example/api/v1/fee-sponsor-programs/by-id"
        .equals(request.uri().toString()) : "fee sponsor lookup URI mismatch";
    assert ("{\"program_id\":\"" + sponsor + "/wallet_fx\"}").equals(readBody(request))
        : "fee sponsor lookup body mismatch";
    assertCanonicalSignature(request, keyPair.getPublic(), 1_700_000_000_021L, "fee-program-1");
  }

  private static void feeSponsorProgramEnforcesExactJsonAnd64KiBActualResponseLimit()
      throws Exception {
    final String sponsor = TestAccountIds.ed25519Authority(0x37);
    final String responseJson =
        "{\"id\":{\"sponsor\":\""
            + sponsor
            + "\",\"name\":\"wallet_fx\"},\"payout_account\":\""
            + sponsor
            + "\",\"lifecycle\":{\"state\":\"active\",\"value\":null}}";
    final byte[] response = responseJson.getBytes(StandardCharsets.UTF_8);
    final byte[] exactResponse = Arrays.copyOf(response, 64 * 1024);
    Arrays.fill(exactResponse, response.length, exactResponse.length, (byte) ' ');
    final byte[] oversizedResponse = Arrays.copyOf(response, 64 * 1024 + 1);
    Arrays.fill(oversizedResponse, response.length, oversizedResponse.length, (byte) ' ');
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth("alice@universal", keyPair, null, null);
    final FeeSponsorProgramId programId = new FeeSponsorProgramId(sponsor, "wallet_fx");
    final StubResponseExecutor exactExecutor =
        new StubResponseExecutor(
            200,
            exactResponse,
            "accepted",
            Map.of(
                "Content-Type",
                List.of("Application/JSON; charset=utf-8; note=\"\u00e9\"")));
    final HttpClientTransport exactTransport =
        HttpClientTransport.withExecutor(
            exactExecutor,
            signedClientConfig("https://torii.example"));

    exactTransport.getFeeSponsorProgram(programId, auth).join();
    assert Long.valueOf(64L * 1024L).equals(
        exactExecutor.lastRequest().maximumResponseBytes())
        : "fee sponsor lookup request must carry the exact 64 KiB limit";

    final HttpClientTransport oversizedTransport =
        HttpClientTransport.withExecutor(
            new StubResponseExecutor(
                503,
                oversizedResponse,
                "unavailable",
                Map.of("Content-Type", List.of("application/json"))),
            signedClientConfig("https://torii.example"));
    boolean oversizedRejectedBeforeStatus = false;
    try {
      oversizedTransport.getFeeSponsorProgram(programId, auth).join();
    } catch (final CompletionException error) {
      oversizedRejectedBeforeStatus =
          error.getCause() instanceof IllegalArgumentException
              && error
                  .getCause()
                  .getMessage()
                  .contains("response exceeds the 65536 byte limit");
    }
    assert oversizedRejectedBeforeStatus
        : "fee sponsor lookup must enforce the actual-body limit before status handling";

    final List<StubResponseExecutor> invalidMediaExecutors =
        List.of(
            new StubResponseExecutor(200, response, "accepted", Map.of()),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("text/plain"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("application/json, application/json"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("application/json; profile=\"a,b\""))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("application/j\u017Fon"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("appl\u0131cation/json"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("application\u000Fjson"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("application/json;"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("application/json; charset"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of("Content-Type", List.of("application/json; profile=\"unterminated"))),
            new StubResponseExecutor(
                200,
                response,
                "accepted",
                Map.of(
                    "Content-Type",
                    List.of("application/json", "application/json"))));
    for (final StubResponseExecutor invalidMediaExecutor : invalidMediaExecutors) {
      final HttpClientTransport transport =
          HttpClientTransport.withExecutor(
              invalidMediaExecutor,
              signedClientConfig("https://torii.example"));
      boolean mediaRejected = false;
      try {
        transport.getFeeSponsorProgram(programId, auth).join();
      } catch (final CompletionException error) {
        mediaRejected =
            error.getCause() instanceof IllegalStateException
                && error
                    .getCause()
                    .getMessage()
                    .contains("Content-Type must be exactly application/json");
      }
      assert mediaRejected
          : "fee sponsor lookup must require exactly one application/json Content-Type";
    }

    final byte[] malformedUtf8 = Arrays.copyOf(response, response.length);
    final int programNameOffset = responseJson.indexOf("wallet_fx");
    assert programNameOffset >= 0 : "fee sponsor response fixture must contain the program name";
    malformedUtf8[programNameOffset] = (byte) 0x80;
    final HttpClientTransport malformedUtf8Transport =
        HttpClientTransport.withExecutor(
            new StubResponseExecutor(
                200,
                malformedUtf8,
                "accepted",
                Map.of("Content-Type", List.of("application/json"))),
            signedClientConfig("https://torii.example"));
    boolean malformedUtf8Rejected = false;
    try {
      malformedUtf8Transport.getFeeSponsorProgram(programId, auth).join();
    } catch (final CompletionException error) {
      malformedUtf8Rejected =
          error.getCause() instanceof IllegalArgumentException
              && error.getCause().getMessage().contains("must be valid UTF-8");
    }
    assert malformedUtf8Rejected
        : "fee sponsor lookup must reject malformed UTF-8 before typed JSON decoding";

    final HttpClientTransport closedDecodeTransport =
        HttpClientTransport.withExecutor(
            new StubResponseExecutor(
                200,
                (responseJson.substring(0, responseJson.length() - 1) + ",\"legacy\":true}")
                    .getBytes(StandardCharsets.UTF_8),
                "accepted",
                Map.of("Content-Type", List.of("application/json"))),
            signedClientConfig("https://torii.example"));
    expectCompletionIllegalArgument(
        closedDecodeTransport.getFeeSponsorProgram(programId, auth),
        "fee sponsor lookup must reject retired response fields");
  }

  private static void feeSponsorProgramRejectsZeroActivationHeight() throws Exception {
    final String sponsor = TestAccountIds.ed25519Authority(0x37);
    final String responseBody =
        "{\"id\":{\"sponsor\":\""
            + sponsor
            + "\",\"name\":\"wallet_fx\"},\"payout_account\":\""
            + sponsor
            + "\",\"lifecycle\":{\"state\":\"staged\",\"value\":null},"
            + "\"scheduled_activation\":{\"revision\":1,\"activate_at_height\":0}}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            200,
            responseBody.getBytes(StandardCharsets.UTF_8),
            "accepted",
            Map.of("Content-Type", List.of("application/json")));
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example"));

    boolean zeroHeightRejected = false;
    try {
      transport
          .getFeeSponsorProgram(
              new FeeSponsorProgramId(sponsor, "wallet_fx"),
              canonicalAuth("alice@universal", keyPair, null, null))
          .join();
    } catch (final CompletionException error) {
      zeroHeightRejected =
          error.getCause() instanceof IllegalArgumentException
              && error
                  .getCause()
                  .getMessage()
                  .contains("scheduled_activation.activate_at_height must be positive");
    }
    assert zeroHeightRejected
        : "fee sponsor lookup must reject activation at ledger height zero";
  }

  private static void feeSponsorProgramRejectsExplicitNullOptionalFields() throws Exception {
    final String sponsor = TestAccountIds.ed25519Authority(0x37);
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final FeeSponsorProgramId programId = new FeeSponsorProgramId(sponsor, "wallet_fx");
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth("alice@universal", keyPair, null, null);

    for (final String field :
        Arrays.asList("active_revision", "staged_revision", "scheduled_activation")) {
      final String responseBody =
          "{\"id\":{\"sponsor\":\""
              + sponsor
              + "\",\"name\":\"wallet_fx\"},\"payout_account\":\""
              + sponsor
              + "\",\"lifecycle\":{\"state\":\"active\",\"value\":null},\""
              + field
              + "\":null}";
      final StubResponseExecutor executor =
          new StubResponseExecutor(
              200,
              responseBody.getBytes(StandardCharsets.UTF_8),
              "accepted",
              Map.of("Content-Type", List.of("application/json")));
      final HttpClientTransport transport =
          HttpClientTransport.withExecutor(
              executor,
              signedClientConfig("https://torii.example"));

      expectCompletionIllegalArgument(
          transport.getFeeSponsorProgram(programId, auth),
          "fee sponsor lookup must reject explicit null for " + field);
    }
  }

  private static void feeQuoteRejectsPayerRevisionAndGasSubstitution() throws Exception {
    final String sponsor = TestAccountIds.ed25519Authority(0x37);
    final String authority = TestAccountIds.ed25519Authority(0x1b);
    final FeePaymentIntent sponsorIntent =
        FeePaymentIntent.sponsor(
            new FeeSponsorProgramId(sponsor, "wallet_fx"),
            3L,
            Collections.emptyList(),
            9_000L);
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth = canonicalAuth(authority, keyPair, null, null);

    final Object[][] cases = {
      {
        feePayment(9_000L),
        "{\"payer\":\"authority\",\"value\":{\"charge_limits\":[],\"gas_limit\":9001}}"
      },
      {
        sponsorIntent,
        "{\"payer\":\"authority\",\"value\":{\"charge_limits\":[],\"gas_limit\":9000}}"
      },
      {
        sponsorIntent,
        "{\"payer\":\"sponsor\",\"value\":{\"program_id\":{\"sponsor\":\""
            + sponsor
            + "\",\"name\":\"wallet_fx\"},\"program_revision\":4,"
            + "\"charge_limits\":[],\"gas_limit\":9000}}"
      }
    };
    for (final Object[] entry : cases) {
      final FeePaymentIntent requested = (FeePaymentIntent) entry[0];
      final String responseBody =
          "{\"intent\":"
              + entry[1]
              + ",\"observation\":{\"ledger_time_ms\":42,\"next_block_height\":7,"
              + "\"route_dataspace_id\":0},\"components\":[],\"capacities\":[],"
              + "\"decision\":{\"status\":\"accepted\",\"value\":{\"debit_source\":{"
              + "\"kind\":\"account\",\"value\":\""
              + authority
              + "\"},\"program_revision\":null}}}";
      final StubResponseExecutor executor =
          feeQuoteResponseExecutor(
              200, responseBody.getBytes(StandardCharsets.UTF_8), "application/json");
      final HttpClientTransport transport =
          HttpClientTransport.withExecutor(
              executor,
              signedClientConfig("https://torii.example"));
      final Map<String, Object> unsignedPayload = new LinkedHashMap<>();
      unsignedPayload.put(
          "domain",
          Map.of("kind", "network", "value", VERIFYING_KEY_NETWORK_ID.literal()));
      unsignedPayload.put("authority", authority);
      unsignedPayload.put("fee_payment", requested.toJsonMap());

      expectCompletionIllegalArgument(
          transport.quoteFees(unsignedPayload, quoteWitness(0x1b), auth),
          "fee quote must reject a substituted payer, sponsor revision, or gas bound");
    }
  }

  private static void feeQuoteValidationBindsComponentsDecisionAndAggregateSponsorCapacity()
      throws Exception {
    final String authority = TestAccountIds.ed25519Authority(0x1c);
    final String sponsor = TestAccountIds.ed25519Authority(0x37);
    final String asset = TestAssetDefinitionIds.TERTIARY;
    final FeePaymentIntent intent =
        FeePaymentIntent.sponsor(
            new FeeSponsorProgramId(sponsor, "wallet_fx"),
            3L,
            Arrays.asList(
                new FeeChargeLimit(FeeChargeKind.NEXUS, asset, "3"),
                new FeeChargeLimit(FeeChargeKind.PIPELINE_GAS, asset, "5")),
            9_000L);

    FeePaymentJson.parseQuote(
            sponsoredFeeQuoteResponse(
                intent, sponsor, asset, 7L, "3", 3L, true, "10", "8", "8", "8"))
        .validateForDraft(intent, authority);
    final String alternateSponsor =
        AccountAddress.parseEncoded(sponsor, null).toI105(42);
    final FeePaymentIntent alternateIntent =
        FeePaymentIntent.sponsor(
            new FeeSponsorProgramId(alternateSponsor, "wallet_fx"),
            3L,
            intent.chargeLimits(),
            9_000L);
    final FeeQuoteResponse controllerEquivalentQuote =
        FeePaymentJson.parseQuote(
            sponsoredFeeQuoteResponse(
                intent,
                alternateSponsor,
                asset,
                7L,
                "3",
                3L,
                true,
                "10",
                "8",
                "8",
                "8"));
    controllerEquivalentQuote.validateForDraft(alternateIntent, authority);
    controllerEquivalentQuote.validateForSignedPayload(
        TransactionPayload.builder()
            .setNetworkId(VERIFYING_KEY_NETWORK_ID)
            .setAuthority(authority)
            .setFeePayment(alternateIntent)
            .build());
    final byte[][] mutations = {
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 0L, "3", 3L, true, "10", "8", "8", "8"),
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 7L, "4", 3L, true, "10", "8", "8", "8"),
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 7L, "3", 4L, true, "10", "8", "8", "8"),
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 7L, "3", 3L, false, "10", "8", "8", "8"),
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 7L, "3", 3L, true, "9", "8", "8", "8"),
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 7L, "3", 3L, true, "10", "7", "8", "8"),
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 7L, "3", 3L, true, "10", "8", "7", "8"),
      sponsoredFeeQuoteResponse(
          intent, sponsor, asset, 7L, "3", 3L, true, "10", "8", "8", "7")
    };
    for (final byte[] mutation : mutations) {
      expectIllegalArgument(
          () -> FeePaymentJson.parseQuote(mutation).validateForDraft(intent, authority),
          "fee quote must reject semantically unbound response fields");
    }
  }

  private static byte[] sponsoredFeeQuoteResponse(
      final FeePaymentIntent intent,
      final String sponsor,
      final String asset,
      final long nextBlockHeight,
      final String nexusAmount,
      final long programRevision,
      final boolean includeCapacity,
      final String vaultBalance,
      final String blockRemaining,
      final String programEpochRemaining,
      final String beneficiaryEpochRemaining) {
    final String capacity =
        "{\"asset_definition_id\":\""
            + asset
            + "\",\"vault_balance\":\""
            + vaultBalance
            + "\",\"reserve_floor\":\"2\",\"block_remaining\":\""
            + blockRemaining
            + "\",\"program_epoch_remaining\":\""
            + programEpochRemaining
            + "\",\"beneficiary_epoch_remaining\":\""
            + beneficiaryEpochRemaining
            + "\"}";
    final String response =
        "{\"intent\":"
            + JsonEncoder.encode(intent.toJsonMap())
            + ",\"observation\":{\"ledger_time_ms\":42,\"next_block_height\":"
            + nextBlockHeight
            + ",\"route_dataspace_id\":0},\"components\":[{\"kind\":{\"kind\":\"nexus\","
            + "\"value\":null},\"asset_definition_id\":\""
            + asset
            + "\",\"max_amount\":\""
            + nexusAmount
            + "\"},{\"kind\":{\"kind\":\"pipeline_gas\",\"value\":null},"
            + "\"asset_definition_id\":\""
            + asset
            + "\",\"max_amount\":\"5\"}],\"capacities\":["
            + (includeCapacity ? capacity : "")
            + "],\"decision\":{\"status\":\"accepted\",\"value\":{\"debit_source\":{"
            + "\"kind\":\"sponsor_program\",\"value\":{\"sponsor\":\""
            + sponsor
            + "\",\"name\":\"wallet_fx\"}},\"program_revision\":"
            + programRevision
            + "}}}";
    return response.getBytes(StandardCharsets.UTF_8);
  }

  private static void feeSponsorProgramRejectsSubstitutedResponseId() throws Exception {
    final String sponsor = TestAccountIds.ed25519Authority(0x37);
    final String responseBody =
        "{\"id\":{\"sponsor\":\""
            + sponsor
            + "\",\"name\":\"other\"},"
            + "\"payout_account\":\""
            + sponsor
            + "\","
            + "\"lifecycle\":{\"state\":\"active\",\"value\":null}}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            200,
            responseBody.getBytes(StandardCharsets.UTF_8),
            "accepted",
            Map.of("Content-Type", List.of("application/json")));
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example"));

    expectCompletionIllegalArgument(
        transport.getFeeSponsorProgram(
            new FeeSponsorProgramId(sponsor, "wallet_fx"),
            canonicalAuth("alice@universal", keyPair, null, null)),
        "fee sponsor lookup must reject a substituted response id");
  }

  private static void vpnSessionAndReceiptRequestsUseNativeLeaseDtos() throws Exception {
    final String sessionId = "33".repeat(16);
    final String quoteId = "34".repeat(32);
    final String leaseId = "35".repeat(32);
    final String paymentTxHash = "44".repeat(32);
    final String meteringKey = VALID_ED25519_PUBLIC_KEY_HEX;
    final String settledReceipt =
        vpnReceiptJson(sessionId, quoteId, leaseId, paymentTxHash, true);
    final String pendingReceipt =
        settledReceipt.replace("\"status\":\"settled\"", "\"status\":\"settlement_pending\"");
    final QueueResponseExecutor executor =
        new QueueResponseExecutor(
            List.of(
                new QueuedResponse(201, vpnSessionJson(sessionId, quoteId, paymentTxHash)),
                new QueuedResponse(200, vpnSessionJson(sessionId, quoteId, paymentTxHash)),
                new QueuedResponse(201, pendingReceipt),
                new QueuedResponse(200, "{\"items\":[" + settledReceipt + "],\"total\":1}")));
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth("alice@universal", keyPair, 1_700_000_000_001L, "vpn-nonce-2");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example"));

    final VpnSession session =
        transport
            .createVpnSession(
                new VpnSessionCreateRequest("standard", quoteId, "0x" + paymentTxHash, meteringKey),
                auth)
            .join();
    final Optional<VpnSession> fetched = transport.getVpnSession(sessionId, auth).join();
    final VpnReceipt submitted =
        transport
            .submitVpnReceipt(new VpnReceiptSubmitRequest("0xCAFE", "BEEF", "0x" + leaseId), auth)
            .join();
    final VpnReceiptListResponse receipts = transport.listVpnReceipts(auth).join();

    assert sessionId.equals(session.sessionId()) : "VPN session id mismatch";
    assert VPN_HELPER_TICKET_HEX.equals(session.helperTicketHex()) : "VPN helper ticket length mismatch";
    assert session.helperTicketHex().length() == 1578 : "VPN helper ticket must be 789 bytes";
    assert fetched.isPresent() : "VPN session lookup should be present";
    assert "settlement_pending".equals(submitted.status())
        : "VPN pending settlement receipt status mismatch";
    assert "750000.125".equals(submitted.earnedFee()) : "VPN earned fee mismatch";
    assert "250000.125".equals(submitted.refundedFee()) : "VPN refund mismatch";
    assert submitted.settleLeaseInstruction() != null
        : "VPN pending receipt must include settle instruction";
    assert "iroha.instruction.v1::vpn::SettleVpnLease"
        .equals(submitted.settleLeaseInstruction().wireId()) : "VPN settle wire id mismatch";
    assert receipts.total() == 1L : "VPN receipt list total mismatch";
    assert leaseId.equals(receipts.items().get(0).leaseIdHex()) : "VPN receipt lease id mismatch";
    assert "settled".equals(receipts.items().get(0).status())
        : "VPN committed receipt status mismatch";

    assert readBody(executor.requests().get(0))
        .equals(
            "{\"exit_class\":\"standard\",\"metering_public_key_hex\":\""
                + meteringKey
                + "\",\"payment_tx_hash\":\""
                + paymentTxHash
                + "\",\"quote_id\":\""
                + quoteId
                + "\"}")
        : "VPN session create body mismatch";
    assert "GET".equals(executor.requests().get(1).method()) : "VPN session lookup method mismatch";
    assert executor.requests().get(1).uri().toString()
        .equals("https://torii.example/v1/vpn/sessions/" + sessionId)
        : "VPN session lookup URI mismatch";
    assert readBody(executor.requests().get(2))
        .equals(
            "{\"client_voucher_hex\":\"beef\",\"lease_id_hex\":\""
                + leaseId
                + "\",\"relay_receipt_hex\":\"cafe\"}")
        : "VPN receipt submit body mismatch";
    assert executor.requests().get(3).uri().toString().equals("https://torii.example/v1/vpn/receipts")
        : "VPN receipt list URI mismatch";
  }

  private static void verifierKeyRegisterAndUpdateReturnUnsignedDrafts() throws Exception {
    final String backend = "pipa-r/pasta";
    final byte[] registerBytes = new byte[] {1, 2, 3};
    final byte[] updateBytes = new byte[] {10};
    final String authority = TestAccountIds.ed25519Authority(0x37);
    final VerifyingKeyRegisterRequest registerRequestBody =
        verifierKeyRegisterRequestBuilder()
            .authority(" " + authority + " ")
            .backend(backend)
            .name(" transfer_vk ")
            .publicInputsSchemaHashHex("0x" + "AA".repeat(32))
            .gasScheduleId(" halo2-default ")
            .activationHeight(10L)
            .withdrawHeight(10L)
            .commitmentHex(
                verifierKeyCommitment(backend, registerBytes).toUpperCase(Locale.ROOT))
            .verifyingKeyBytes(registerBytes)
            .status("active")
            .build();
    final VerifyingKeyUpdateRequest updateRequestBody =
        verifierKeyUpdateRequestBuilder()
            .authority(authority)
            .backend(backend)
            .name("transfer_vk")
            .version(2L)
            .commitmentHex(verifierKeyCommitment(backend, updateBytes))
            .verifyingKeyBytes(updateBytes)
            .verifyingKeyLength(1L)
            .status("withdrawn")
            .build();
    final Map<String, Object> expectedRegisterPayload =
        HttpClientTransport.buildVerifyingKeyRegisterPayload(registerRequestBody);
    final Map<String, Object> expectedUpdatePayload =
        HttpClientTransport.buildVerifyingKeyUpdatePayload(updateRequestBody);
    final byte[] registerTransactionPayload =
        verifyingKeyTransactionPayload(
            expectedRegisterPayload, VerifyingKeyDraftBinding.Operation.REGISTER);
    final byte[] updateTransactionPayload =
        verifyingKeyTransactionPayload(
            expectedUpdatePayload, VerifyingKeyDraftBinding.Operation.UPDATE);
    final QueueResponseExecutor executor =
        new QueueResponseExecutor(
            List.of(
                new QueuedResponse(200, verifyingKeyDraftJson(registerTransactionPayload)),
                new QueuedResponse(200, verifyingKeyDraftJson(updateTransactionPayload))));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder()
                .setLocalSigningContext(
                    new LocalSigningContext(VERIFYING_KEY_NETWORK_ID))
                .setBaseUri(URI.create("https://torii.example/api"))
                .build());

    final VerifyingKeyTransactionDraft registerResponse =
        transport.registerVerifyingKey(registerRequestBody).join();
    final VerifyingKeyTransactionDraft updateResponse =
        transport.updateVerifyingKey(updateRequestBody).join();

    assert !registerResponse.submitted() : "VK register draft must not be submitted";
    assert java.util.Arrays.equals(
            registerTransactionPayload, registerResponse.transactionPayloadBytes())
        : "VK register transaction payload mismatch";
    assert java.util.Arrays.equals(
            IrohaHash.prehash(registerTransactionPayload), registerResponse.signingMessageBytes())
        : "VK register signing message mismatch";
    assert !updateResponse.submitted() : "VK update draft must not be submitted";
    assert java.util.Arrays.equals(
            updateTransactionPayload, updateResponse.transactionPayloadBytes())
        : "VK update transaction payload mismatch";
    assert java.util.Arrays.equals(
            IrohaHash.prehash(updateTransactionPayload), updateResponse.signingMessageBytes())
        : "VK update signing message mismatch";
    assert executor.requests().size() == 2 : "VK request count mismatch";

    final TransportRequest registerRequest = executor.requests().get(0);
    assert "POST".equals(registerRequest.method()) : "VK register must use POST";
    assert registerRequest.uri().toString().equals("https://torii.example/api/v1/zk/vk/register")
        : "VK register URI mismatch";
    @SuppressWarnings("unchecked")
    final Map<String, Object> registerPayload =
        (Map<String, Object>) JsonParser.parse(readBody(registerRequest));
    assert authority.equals(registerPayload.get("authority")) : "VK register authority mismatch";
    assert !registerPayload.containsKey("private_key")
        : "VK register request must not contain private signing material";
    assert backend.equals(registerPayload.get("backend")) : "VK register backend mismatch";
    assert "transfer_vk".equals(registerPayload.get("name")) : "VK register name mismatch";
    assert Long.valueOf(1L).equals(((Number) registerPayload.get("version")).longValue())
        : "VK register version mismatch";
    assert "transfer-v1".equals(registerPayload.get("circuit_id")) : "VK register circuit mismatch";
    assert "aa".repeat(32).equals(registerPayload.get("public_inputs_schema_hash_hex"))
        : "VK register schema hash mismatch";
    assert "halo2-default".equals(registerPayload.get("gas_schedule_id"))
        : "VK register gas schedule mismatch";
    assert Long.valueOf(10L).equals(((Number) registerPayload.get("activation_height")).longValue())
        : "VK register activation height mismatch";
    assert Long.valueOf(10L).equals(((Number) registerPayload.get("withdraw_height")).longValue())
        : "VK register withdraw height mismatch";
    assert verifierKeyCommitment(backend, registerBytes).equals(registerPayload.get("commitment_hex"))
        : "VK register commitment mismatch";
    assert Base64.getEncoder().encodeToString(registerBytes).equals(registerPayload.get("vk_bytes"))
        : "VK register inline bytes mismatch";
    assert Long.valueOf(3L).equals(((Number) registerPayload.get("vk_len")).longValue())
        : "VK register vk_len mismatch";
    assert "Active".equals(registerPayload.get("status")) : "VK register status mismatch";

    final TransportRequest updateRequest = executor.requests().get(1);
    assert "POST".equals(updateRequest.method()) : "VK update must use POST";
    assert updateRequest.uri().toString().equals("https://torii.example/api/v1/zk/vk/update")
        : "VK update URI mismatch";
    @SuppressWarnings("unchecked")
    final Map<String, Object> updatePayload =
        (Map<String, Object>) JsonParser.parse(readBody(updateRequest));
    assert authority.equals(updatePayload.get("authority")) : "VK update authority mismatch";
    assert !updatePayload.containsKey("private_key")
        : "VK update request must not contain private signing material";
    assert backend.equals(updatePayload.get("backend")) : "VK update backend mismatch";
    assert "transfer_vk".equals(updatePayload.get("name")) : "VK update name mismatch";
    assert Long.valueOf(2L).equals(((Number) updatePayload.get("version")).longValue())
        : "VK update version mismatch";
    assert "transfer-v1".equals(updatePayload.get("circuit_id")) : "VK update circuit mismatch";
    assert "aa".repeat(32).equals(updatePayload.get("public_inputs_schema_hash_hex"))
        : "VK update schema hash mismatch";
    assert !updatePayload.containsKey("gas_schedule_id")
        : "VK update gas_schedule_id should be optional";
    assert verifierKeyCommitment(backend, updateBytes).equals(updatePayload.get("commitment_hex"))
        : "VK update commitment mismatch";
    assert Base64.getEncoder().encodeToString(updateBytes).equals(updatePayload.get("vk_bytes"))
        : "VK update inline bytes mismatch";
    assert Long.valueOf(1L).equals(((Number) updatePayload.get("vk_len")).longValue())
        : "VK update vk_len mismatch";
    assert "Withdrawn".equals(updatePayload.get("status")) : "VK update status mismatch";
  }

  private static void verifierKeyRequestsRejectMalformedInputsBeforeRequest() throws Exception {
    final String backend = "pipa-r/pasta";
    final byte[] bytes = new byte[] {1, 2, 3};
    final String commitment = verifierKeyCommitment(backend, bytes);
    final CapturingExecutor executor = new CapturingExecutor();
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder()
                .setLocalSigningContext(
                    new LocalSigningContext(VERIFYING_KEY_NETWORK_ID))
                .setBaseUri(URI.create("https://torii.example/api"))
                .build());

    expectVerifierReject(
        () -> transport.registerVerifyingKey(verifierKeyRegisterRequestBuilder().backend("mock/dev").build()),
        executor,
        "VK register must reject a backend outside the verifier registry");
    expectVerifierReject(
        () -> transport.registerVerifyingKey(verifierKeyRegisterRequestBuilder().authority(" ").build()),
        executor,
        "VK register must reject blank authority");
    expectVerifierReject(
        () -> transport.registerVerifyingKey(verifierKeyRegisterRequestBuilder().name("scope:vk").build()),
        executor,
        "VK register must reject names with separators");
    expectVerifierReject(
        () -> transport.registerVerifyingKey(verifierKeyRegisterRequestBuilder().version(0L).build()),
        executor,
        "VK register must reject version zero");
    expectVerifierReject(
        () ->
            transport.registerVerifyingKey(
                verifierKeyRegisterRequestBuilder().publicInputsSchemaHashHex("abc").build()),
        executor,
        "VK register must reject malformed schema hashes");
    expectVerifierReject(
        () -> transport.registerVerifyingKey(verifierKeyRegisterRequestBuilder().gasScheduleId(" ").build()),
        executor,
        "VK register must reject blank gas schedules");
    expectVerifierReject(
        () ->
            transport.registerVerifyingKey(
                verifierKeyRegisterRequestBuilder().verifyingKeyBytes(new byte[0]).build()),
        executor,
        "VK register must reject empty inline verifier bytes");
    expectVerifierReject(
        () ->
            transport.registerVerifyingKey(
                verifierKeyRegisterRequestBuilder()
                    .verifyingKeyBytes(bytes)
                    .verifyingKeyLength(2L)
                    .build()),
        executor,
        "VK register must reject inline verifier length drift");
    expectVerifierReject(
        () ->
            transport.registerVerifyingKey(
                verifierKeyRegisterRequestBuilder()
                    .backend(backend)
                    .verifyingKeyBytes(bytes)
                    .commitmentHex("00".repeat(32))
                    .build()),
        executor,
        "VK register must reject mismatched commitments");
    expectVerifierReject(
        () ->
            transport.updateVerifyingKey(
                verifierKeyUpdateRequestBuilder().activationHeight(8L).withdrawHeight(7L).build()),
        executor,
        "VK update must reject withdrawn-before-active heights");
    expectVerifierReject(
        () -> transport.updateVerifyingKey(verifierKeyUpdateRequestBuilder().status("retired").build()),
        executor,
        "VK update must reject unknown status values");
    expectVerifierReject(
        () ->
            transport.registerVerifyingKey(
                verifierKeyRegisterRequestBuilder()
                    .verifyingKeyBytes(null)
                    .verifyingKeyLength(3L)
                    .commitmentHex(null)
                    .build()),
        executor,
        "VK register must reject length-only verifier material");
    expectVerifierReject(
        () ->
            transport.registerVerifyingKey(
                verifierKeyRegisterRequestBuilder()
                    .backend(backend)
                    .verifyingKeyBytes(bytes)
                    .commitmentHex(commitment)
                    .maxProofBytes(4_294_967_296L)
                    .build()),
        executor,
        "VK register must reject u32 overflow proof limits");
  }

  private static void verifierKeyDraftCanonicalInstructionUsesU32StatusDiscriminant()
      throws Exception {
    final Map<String, Object> fixture =
        loadSharedFixture("fixtures/zk/verifying_key_record_v1.json");
    final Map<String, Object> request = object(fixture, "request");
    final InstructionBox.WirePayload payload =
        (InstructionBox.WirePayload)
            VerifyingKeyDraftBinding.expectedInstruction(
                    request, VerifyingKeyDraftBinding.Operation.REGISTER)
                .payload();
    final byte[] bytes = payload.payloadBytes();
    final String actualHex = hex(bytes);
    final Map<String, Object> backendTagFrame = object(fixture, "backend_tag_frame");
    final Map<String, Object> statusBoundary = object(fixture, "status_boundary");
    final int backendTagOffset = number(backendTagFrame, "offset").intValue();
    final String backendTagHex = string(backendTagFrame, "hex");
    final int statusOffset = number(statusBoundary, "offset").intValue();
    final String statusHex = string(statusBoundary, "hex");

    assert string(fixture, "expected_inner_frame_hex").equals(actualHex)
        : "canonical VK instruction mismatch: " + actualHex;
    assert bytes.length == number(fixture, "expected_inner_frame_bytes").intValue()
        : "canonical VK instruction length mismatch: " + bytes.length;
    assert backendTagHex.equals(
            hex(
                Arrays.copyOfRange(
                    bytes, backendTagOffset, backendTagOffset + backendTagHex.length() / 2)))
        : "backend tag must remain a four-byte u32 field at the canonical offset";
    assert statusHex.equals(
            hex(
                Arrays.copyOfRange(
                    bytes, statusOffset, statusOffset + statusHex.length() / 2)))
        : "absent inline key must end immediately before the four-byte status field";
  }

  private static void verifierKeyDraftParserRejectsNonExactOrTamperedResponses() throws Exception {
    final Map<String, Object> request =
        HttpClientTransport.buildVerifyingKeyRegisterPayload(
            verifierKeyRegisterRequestBuilder().build());
    final byte[] transactionPayload =
        verifyingKeyTransactionPayload(
            request, VerifyingKeyDraftBinding.Operation.REGISTER);
    final String valid = verifyingKeyDraftJson(transactionPayload);
    final VerifyingKeyTransactionDraft parsed =
        VerifyingKeyTransactionDraft.parseRegister(
            valid.getBytes(StandardCharsets.UTF_8),
            VERIFYING_KEY_NETWORK_ID,
            request);
    assert !parsed.submitted() : "parsed VK draft must not be submitted";
    assert java.util.Arrays.equals(transactionPayload, parsed.transactionPayloadBytes())
        : "parsed VK draft transaction payload mismatch";

    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                valid
                    .replace(
                        "\"submitted\":false",
                        "\"submitted\":false,\"retired_private_key\":\"secret\"")
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        "VK draft parser must reject retired or unknown fields");
    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                valid
                    .replace("\"submitted\":false", "\"submitted\":true")
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        "VK draft parser must reject submitted responses");
    final String transactionPayloadB64 =
        Base64.getEncoder().encodeToString(transactionPayload);
    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                valid
                    .replace(transactionPayloadB64, transactionPayloadB64 + "=")
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        "VK draft parser must reject non-canonical base64");
    final String signingMessageB64 =
        Base64.getEncoder().encodeToString(IrohaHash.prehash(transactionPayload));
    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                valid
                    .replace(
                        signingMessageB64,
                        Base64.getEncoder().encodeToString(new byte[31]))
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        "VK draft parser must require a 32-byte signing message");
    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                valid
                    .replace(
                        signingMessageB64,
                        Base64.getEncoder().encodeToString(new byte[32]))
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        "VK draft parser must reject a signing-message substitution");
    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                verifyingKeyDraftJson(new byte[] {1, 2, 3, 4})
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        "VK draft parser must reject a non-Norito transaction payload");
    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                valid
                    .replace("\"transaction_payload_b64\":", "\"payload_b64\":")
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        "VK draft parser must reject a missing transaction payload");

    final HttpClientTransport wrongStatusTransport =
        HttpClientTransport.withExecutor(
            new StubResponseExecutor(202, valid.getBytes(StandardCharsets.UTF_8)),
            ClientConfig.builder()
                .setLocalSigningContext(
                    new LocalSigningContext(VERIFYING_KEY_NETWORK_ID))
                .setBaseUri(URI.create("https://torii.example"))
                .build());
    try {
      final byte[] verifyingKeyBytes = new byte[] {9};
      wrongStatusTransport
          .registerVerifyingKey(
              verifierKeyRegisterRequestBuilder()
                  .verifyingKeyBytes(verifyingKeyBytes)
                  .commitmentHex(verifierKeyCommitment("pipa-r/pasta", verifyingKeyBytes))
                  .build())
          .join();
      throw new AssertionError("VK draft route must reject HTTP 202");
    } catch (final java.util.concurrent.CompletionException error) {
      assert error.getCause() != null && error.getCause().getMessage().contains("status 202")
          : "VK draft wrong-status rejection must identify HTTP 202";
    }
  }

  private static void verifierKeyDraftRejectsSemanticSubstitutionBeforeSigning()
      throws Exception {
    final Map<String, Object> request =
        HttpClientTransport.buildVerifyingKeyRegisterPayload(
            verifierKeyRegisterRequestBuilder()
                .verifyingKeyBytes(new byte[] {1, 2, 3})
                .build());
    final InstructionBox expectedInstruction =
        VerifyingKeyDraftBinding.expectedInstruction(
            request, VerifyingKeyDraftBinding.Operation.REGISTER);

    expectVerifierDraftReject(
        verifyingKeyTransactionPayload(
            request, VerifyingKeyDraftBinding.Operation.UPDATE),
        request,
        "VK draft must reject register/update substitution");
    expectVerifierDraftReject(
        verifyingKeyTransactionPayload(
            request,
            VerifyingKeyDraftBinding.Operation.REGISTER,
            VERIFYING_KEY_NETWORK_ID,
            (String) request.get("authority"),
            List.of(expectedInstruction, expectedInstruction)),
        request,
        "VK draft must reject extra instructions");
    expectVerifierDraftReject(
        verifyingKeyTransactionPayload(
            request,
            VerifyingKeyDraftBinding.Operation.REGISTER,
            OTHER_NETWORK_ID,
            (String) request.get("authority"),
            null),
        request,
        "VK draft must reject another network");
    expectVerifierDraftReject(
        verifyingKeyTransactionPayload(
            request,
            VerifyingKeyDraftBinding.Operation.REGISTER,
            VERIFYING_KEY_NETWORK_ID,
            TestAccountIds.ed25519Authority(0x59),
            null),
        request,
        "VK draft must reject another authority");

    final Map<String, Object> changedRecord = new LinkedHashMap<>(request);
    changedRecord.put("curve", "pasta");
    expectVerifierDraftReject(
        verifyingKeyTransactionPayload(
            changedRecord, VerifyingKeyDraftBinding.Operation.REGISTER),
        request,
        "VK draft must reject a record-field substitution");

    final byte[] canonical =
        verifyingKeyTransactionPayload(
            request, VerifyingKeyDraftBinding.Operation.REGISTER);
    if ((canonical[0] & 0x80) != 0) {
      throw new AssertionError("fixture requires a one-byte first field length");
    }
    final byte[] noncanonical = new byte[canonical.length + 1];
    noncanonical[0] = (byte) (canonical[0] | 0x80);
    noncanonical[1] = 0;
    System.arraycopy(canonical, 1, noncanonical, 2, canonical.length - 1);
    expectVerifierDraftReject(
        noncanonical, request, "VK draft must reject non-canonical Norito");
  }

  public static void verifyingKeyDraftRejectsGenesisTransactionDomain() throws Exception {
    final Map<String, Object> request =
        HttpClientTransport.buildVerifyingKeyRegisterPayload(
            verifierKeyRegisterRequestBuilder().build());
    final byte[] canonical =
        verifyingKeyTransactionPayload(
            request, VerifyingKeyDraftBinding.Operation.REGISTER);
    final int networkDomainLength = canonical[0] & 0xff;
    if ((canonical[0] & 0x80) != 0
        || networkDomainLength < 4
        || canonical.length <= 1 + networkDomainLength) {
      throw new AssertionError("fixture requires one exact one-byte-sized Network domain");
    }
    final byte[] genesis = new byte[canonical.length - networkDomainLength + 4];
    genesis[0] = 4;
    genesis[1] = 1;
    System.arraycopy(
        canonical,
        1 + networkDomainLength,
        genesis,
        5,
        canonical.length - 1 - networkDomainLength);
    expectVerifierDraftReject(
        genesis,
        request,
        "ordinary VK drafts must reject TransactionDomain::Genesis");
  }

  private static void verifierKeyDraftRequiresLocalSigningContextBeforeRequest() {
    final CapturingExecutor executor = new CapturingExecutor();
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder()
                .setBaseUri(URI.create("https://torii.example"))
                .build());

    expectIllegalState(
        () -> transport.registerVerifyingKey(verifierKeyRegisterRequestBuilder().build()),
        "VK register must require a local signing context");
    expectIllegalState(
        () -> transport.updateVerifyingKey(verifierKeyUpdateRequestBuilder().build()),
        "VK update must require a local signing context");
    assert executor.lastRequest == null
        : "missing local signing context must fail before network I/O";
  }

  private static void callContractRequestParsesResponse() throws Exception {
    final KeyPair contractKey = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final byte[] encodedPublicKey = contractKey.getPublic().getEncoded();
    final String authority = AccountAddress.fromAccount(
        Arrays.copyOfRange(encodedPublicKey, encodedPublicKey.length - 32, encodedPublicKey.length),
        "ed25519").toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT);
    final String contractAddress =
        "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw";
    final byte[] codeHash = new byte[32];
    Arrays.fill(codeHash, (byte) 0x44);
    codeHash[codeHash.length - 1] |= 1;
    final ContractInvocation invocation =
        new ContractInvocation(
            contractAddress, codeHash, "contribute", new byte[] {9, 8, 7, 6});
    final Map<String, JsonValue> metadata =
        Map.of("caller_note", JsonValue.string("invoice-42"));
    final ContractCallDraftIntent draftIntent =
        new ContractCallDraftIntent(invocation, metadata);
    final FeePaymentIntent requestedFee = feePayment(5_000L);
    final FeePaymentIntent quotedFee =
        FeePaymentIntent.authority(
            List.of(
                new FeeChargeLimit(
                    FeeChargeKind.NEXUS, TestAssetDefinitionIds.PRIMARY, "3")),
            5_000L);
    final long creationTimeMs = 1_712_345_678_901L;
    final TransactionPayload preparedPayload =
        TransactionPayload.builder()
            .setNetworkId(VERIFYING_KEY_NETWORK_ID)
            .setAuthority(authority)
            .setCreationTimeMs(creationTimeMs)
            .setExecutable(Executable.contractCall(invocation))
            .setFeePayment(quotedFee)
            .setMetadata(metadata)
            .build();
    final byte[] transactionPayload = encodeTransactionPayload(preparedPayload);
    final String transactionPayloadB64 =
        Base64.getEncoder().encodeToString(transactionPayload);
    final String signingMessageB64 =
        Base64.getEncoder().encodeToString(IrohaHash.prehash(transactionPayload));
    final Map<String, Object> contractPayload = new LinkedHashMap<>();
    contractPayload.put("payment_amount", 1L);
    contractPayload.put("buyer", "alice");
    final byte[] responseBody =
        contractCallDraftJson(
            preparedPayload, draftIntent, quotedFee, "router::universal");
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            200,
            responseBody,
            "ok");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor, signedClientConfig("https://torii.example/api"));
    final ContractCallResponse response =
        transport
            .prepareContractCall(
                authority,
                requestedFee,
                null,
                "router::universal",
                "contribute",
                contractPayload,
                draftIntent,
                canonicalAuth(authority, contractKey, 1_700_000_000_030L, "contract-prepare-auth"))
            .join();

    assertCanonicalSignature(executor.lastRequest, contractKey.getPublic(),
        1_700_000_000_030L, "contract-prepare-auth");
    assert executor.lastRequest.headers().containsKey(CanonicalRequestSigner.HEADER_ACCOUNT);
    assert response.ok() : "Call response should be successful";
    assert !response.submitted() : "Call draft must not be submitted";
    assert "router".equals(response.dataspace()) : "Call dataspace mismatch";
    assert "contribute".equals(response.entrypoint()) : "Entrypoint mismatch";
    assert response.transactionTtlMs() == null : "transaction_ttl_ms must remain unselected";
    assert response.entrypointHashHex() == null : "draft entrypoint hash must be absent";
    assert response.pipelineStatus() == null : "draft must not include pipeline status";
    assert "contract_call".equals(response.operationReceipt().operationKind())
        : "operation kind mismatch";
    assert Long.valueOf(5_000L).equals(response.operationReceipt().gasLimit())
        : "operation gas limit mismatch";
    assert CONTRACT_BUYER_PAYLOAD_DIGEST_HEX.equals(
            response.operationReceipt().payloadDigestHex())
        : "payload digest mismatch";
    assert transactionPayloadB64.equals(response.transactionPayloadB64()) : "transaction_payload_b64 mismatch";
    assert signingMessageB64.equals(response.signingMessageB64())
        : "signing_message_b64 mismatch";

    final TransportRequest request = executor.lastRequest();
    assert request != null : "Contract call request must be captured";
    assert request.uri().toString().equals("https://torii.example/api/v1/contracts/call")
        : "Call URI mismatch";
    @SuppressWarnings("unchecked")
    final Map<String, Object> payload =
        (Map<String, Object>) JsonParser.parse(readBody(request));
    assert authority.equals(payload.get("authority")) : "Call authority mismatch";
    assert !payload.containsKey("private_key")
        : "contract call preparation must not contain private signing material";
    assert !payload.containsKey("gas_limit") : "legacy gas_limit must be absent";
    assert "router::universal".equals(payload.get("contract_alias"))
        : "contract_alias mismatch";
    assert !payload.containsKey("contract_address") : "contract_address should be absent";
    assert "contribute".equals(payload.get("entrypoint")) : "Call entrypoint mismatch";
    assert !payload.containsKey("gas_asset_id") : "legacy gas_asset_id must be absent";
    @SuppressWarnings("unchecked")
    final Map<String, Object> feeValue =
        (Map<String, Object>) ((Map<String, Object>) payload.get("fee_payment")).get("value");
    assert ((Number) feeValue.get("gas_limit")).longValue() == 5000L
        : "fee_payment gas limit mismatch";
    @SuppressWarnings("unchecked")
    final Map<String, Object> requestPayload = (Map<String, Object>) payload.get("payload");
    assert "alice".equals(requestPayload.get("buyer")) : "Nested buyer mismatch";
    assert Long.valueOf(1L).equals(((Number) requestPayload.get("payment_amount")).longValue())
        : "Nested payment_amount mismatch";

    expectRuntimeException(
        () ->
            ContractJsonParser.parseCallResponse(
                new String(responseBody, StandardCharsets.UTF_8)
                    .replace(
                        CONTRACT_BUYER_PAYLOAD_DIGEST_HEX,
                        CONTRACT_BUYER_PAYLOAD_DIGEST_HEX.toUpperCase(Locale.ROOT))
                    .getBytes(StandardCharsets.UTF_8)),
        "contract payload digest must be exact canonical lowercase hex");
  }

  private static void contractCallUnsignedDraftRejectsRehashedSubstitution() {
    final String authority = TestAccountIds.ed25519Authority(0x26);
    final String contractAddress =
        "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw";
    final byte[] codeHash = new byte[32];
    Arrays.fill(codeHash, (byte) 0x66);
    codeHash[codeHash.length - 1] |= 1;
    final ContractInvocation invocation =
        new ContractInvocation(contractAddress, codeHash, "bound", new byte[] {1, 3, 5});
    final ContractCallDraftIntent intent =
        new ContractCallDraftIntent(
            invocation, Map.of("caller_metadata", JsonValue.string("trusted")));
    final FeePaymentIntent requestedFee = feePayment(77L);
    final Map<String, Object> request =
        HttpClientTransport.buildContractCallDraftPayload(
            authority,
            requestedFee,
            contractAddress,
            null,
            "bound",
            Map.of("input", 1L));
    final TransactionPayload canonical =
        TransactionPayload.builder()
            .setNetworkId(VERIFYING_KEY_NETWORK_ID)
            .setAuthority(authority)
            .setCreationTimeMs(1_712_345_678_902L)
            .setExecutable(Executable.contractCall(invocation))
            .setFeePayment(requestedFee)
            .setMetadata(intent.metadata())
            .build();
    HttpClientTransport.validateContractCallDraft(
        contractCallResponseForTest(canonical, intent, requestedFee, null),
        request,
        VERIFYING_KEY_NETWORK_ID,
        intent);

    final ContractInvocation substitutedInvocation =
        new ContractInvocation(contractAddress, codeHash, "bound", new byte[] {2, 4, 6});
    final List<TransactionPayload> rehashedSubstitutions =
        List.of(
            canonical.toBuilder().setNetworkId(OTHER_NETWORK_ID).build(),
            canonical
                .toBuilder()
                .setAuthority(TestAccountIds.ed25519Authority(0x27))
                .build(),
            canonical
                .toBuilder()
                .setExecutable(Executable.contractCall(substitutedInvocation))
                .build(),
            canonical
                .toBuilder()
                .setMetadata(Map.of("caller_metadata", JsonValue.string("substituted")))
                .build(),
            canonical.toBuilder().setTimeToLiveMs(99L).build(),
            canonical.toBuilder().setNonce(9L).build(),
            canonical
                .toBuilder()
                .setFeePayment(feePayment(78L))
                .build());
    for (final TransactionPayload substituted : rehashedSubstitutions) {
      assert !Arrays.equals(encodeTransactionPayload(canonical), encodeTransactionPayload(substituted))
          : "rehashed substitution fixture must change canonical signed payload bytes";
      expectIllegalState(
          () ->
              HttpClientTransport.validateContractCallDraft(
                  contractCallResponseForTest(substituted, intent, requestedFee, null),
                  request,
                  VERIFYING_KEY_NETWORK_ID,
                  intent),
          "rehashed contract-call draft substitution must fail closed");
    }

    final TransactionPayload withAttachments =
        canonical.toBuilder().setAttachments(Collections.emptyList()).build();
    expectIllegalState(
        () -> encodeTransactionPayload(withAttachments),
        "this codec must refuse to encode signed attachments");
    final byte[] attachmentSubstitution =
        withPresentAttachments(encodeTransactionPayload(canonical));
    expectIllegalState(
        () ->
            HttpClientTransport.validateContractCallDraft(
                contractCallResponseForTest(
                    canonical, attachmentSubstitution, intent, requestedFee),
                request,
                VERIFYING_KEY_NETWORK_ID,
                intent),
        "a rehashed draft that adds signed attachments must fail closed");

    final String codeHashHex = hexBytes(codeHash);
    final String abiHashHex = "55".repeat(32);
    final String otherContractAddress =
        "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh";
    final ContractOperationReceipt canonicalReceipt =
        contractCallReceiptForTest(
            requestedFee,
            null,
            "router",
            contractAddress,
            codeHashHex,
            abiHashHex,
            "bound",
            requestedFee.gasLimit());
    final List<ContractCallResponse> targetAndReceiptSubstitutions =
        List.of(
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                otherContractAddress,
                "bound",
                canonicalReceipt),
            contractCallResponseForTest(
                canonical,
                "router",
                "77".repeat(32),
                abiHashHex,
                contractAddress,
                "bound",
                canonicalReceipt),
            contractCallResponseForTest(
                canonical,
                "other",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                canonicalReceipt),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                "99".repeat(32),
                contractAddress,
                "bound",
                canonicalReceipt),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "other_entrypoint",
                canonicalReceipt),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "router",
                    otherContractAddress,
                    codeHashHex,
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit())),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "router",
                    contractAddress,
                    "77".repeat(32),
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit())),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    "unexpected::alias",
                    "router",
                    contractAddress,
                    codeHashHex,
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit())),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "other",
                    contractAddress,
                    codeHashHex,
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit())),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "router",
                    contractAddress,
                    codeHashHex,
                    "99".repeat(32),
                    "bound",
                    requestedFee.gasLimit())),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "router",
                    contractAddress,
                    codeHashHex,
                    abiHashHex,
                    "other_entrypoint",
                    requestedFee.gasLimit())),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "remote",
                    "router",
                    contractAddress,
                    codeHashHex,
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit(),
                    null)),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "torii",
                    "router",
                    contractAddress,
                    codeHashHex,
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit(),
                    1L)),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "router",
                    contractAddress,
                    codeHashHex,
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit() + 1L)),
            contractCallResponseForTest(
                canonical,
                "router",
                codeHashHex,
                abiHashHex,
                contractAddress,
                "bound",
                contractCallReceiptForTest(
                    requestedFee,
                    null,
                    "torii",
                    "router",
                    contractAddress,
                    codeHashHex,
                    abiHashHex,
                    "bound",
                    requestedFee.gasLimit(),
                    null,
                    "44".repeat(32))));
    for (final ContractCallResponse substituted : targetAndReceiptSubstitutions) {
      expectIllegalState(
          () ->
              HttpClientTransport.validateContractCallDraft(
                  substituted, request, VERIFYING_KEY_NETWORK_ID, intent),
          "contract-call selector or receipt substitution must fail closed");
    }

    final Map<String, Object> aliasRequest =
        HttpClientTransport.buildContractCallDraftPayload(
            authority,
            requestedFee,
            null,
            "router::universal",
            "bound",
            Map.of("input", 1L));
    for (final String substitutedAlias : Arrays.asList(null, "other::alias")) {
      final ContractOperationReceipt substitutedReceipt =
          contractCallReceiptForTest(
              requestedFee,
              substitutedAlias,
              "router",
              contractAddress,
              codeHashHex,
              abiHashHex,
              "bound",
              requestedFee.gasLimit());
      expectIllegalState(
          () ->
              HttpClientTransport.validateContractCallDraft(
                  contractCallResponseForTest(
                      canonical,
                      "router",
                      codeHashHex,
                      abiHashHex,
                      contractAddress,
                      "bound",
                      substitutedReceipt),
                  aliasRequest,
                  VERIFYING_KEY_NETWORK_ID,
                  intent),
          "contract-call receipt must preserve the requested alias exactly");
    }
  }

  private static void contractCallBoundaryConsumesSharedRustArgumentRecordFixture()
      throws Exception {
    final Map<String, Object> fixture =
        loadSharedFixture("fixtures/kotodama/entrypoint_argument_record_v1.json");
    assert "EntrypointArgumentRecordV1".equals(fixture.get("codec"))
        : "Argument-record fixture codec mismatch";
    assert "ivm_abi::arguments::encode_argument_record_from_json".equals(fixture.get("generator"))
        : "Argument-record fixture generator mismatch";
    final Map<String, Object> schema = object(fixture, "entrypoint_argument_schema_v1");
    assert string(schema, "schema_hash_hex").matches("[0-9a-f]{64}")
        : "Argument schema hash must be canonical lowercase hex";
    final Map<String, Object> record = object(fixture, "entrypoint_argument_record_v1");
    assert string(record, "norito_hex").matches("(?:[0-9a-f]{2})+")
        : "Argument record must be canonical lowercase hex bytes";

    final Map<String, Object> boundary = object(fixture, "torii_boundary");
    final Map<String, Object> boundaryPayload = object(boundary, "payload");
    assert "1606938044258990275541962092341162602522202993782792835301376"
        .equals(string(boundaryPayload, "exact_int"))
        : "Shared exact int must remain a canonical JSON string";
    assert "-12345678901234567890.125".equals(string(boundaryPayload, "exact_decimal"))
        : "Shared exact decimal must remain a canonical JSON string";
    assert "12345678901234567890.0000000000000000000000000001"
        .equals(string(boundaryPayload, "exact_quantity"))
        : "Shared exact quantity must remain a canonical JSON string";
    final org.hyperledger.iroha.android.model.FeePaymentIntent boundaryFeePayment =
        FeePaymentJson.parse(boundary.get("fee_payment"), "torii_boundary.fee_payment");
    final ContractInvocation trustedInvocation =
        new ContractInvocation(
            "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw",
            hexToBytes("11".repeat(32)),
            string(boundary, "entrypoint"),
            hexToBytes(string(record, "norito_hex")));
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            503,
            "fixture boundary reached".getBytes(StandardCharsets.UTF_8),
            "unavailable");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor, signedClientConfig("https://fixture.invalid"));
    boolean failed = false;
    try {
      transport
          .prepareContractCall(
              string(boundary, "authority"),
              boundaryFeePayment,
              null,
              string(boundary, "contract_alias"),
              string(boundary, "entrypoint"),
              boundaryPayload,
              new ContractCallDraftIntent(trustedInvocation, Map.of()),
              applicationAuth(string(boundary, "authority"), "contract-prepare"))
          .join();
    } catch (final CompletionException expected) {
      failed = true;
    }
    assert failed : "Shared contract call must reach the deterministic failing boundary";

    final TransportRequest captured = executor.lastRequest();
    assert captured != null : "Shared contract call request must be captured";
    assert "POST".equals(captured.method()) : "Shared contract call must use POST";
    assert "https://fixture.invalid/v1/contracts/call".equals(captured.uri().toString())
        : "Shared contract call route mismatch";
    @SuppressWarnings("unchecked")
    final Map<String, Object> request =
        (Map<String, Object>) JsonParser.parse(readBody(captured));

    assert string(boundary, "authority").equals(request.get("authority"))
        : "Shared call authority mismatch";
    assert !request.containsKey("private_key")
        : "Shared contract-call draft must not contain private signing material";
    assert string(boundary, "contract_alias").equals(request.get("contract_alias"))
        : "Shared call alias mismatch";
    assert !request.containsKey("contract_address") : "Shared call must select only the alias";
    assert string(boundary, "entrypoint").equals(request.get("entrypoint"))
        : "Shared call entrypoint mismatch";
    assert boundaryPayload.equals(request.get("payload"))
        : "Shared call payload mismatch";
    assert boundaryFeePayment.toJsonMap().equals(request.get("fee_payment"))
        : "Shared call fee payment mismatch";
    assert !request.containsKey("argument_record")
        : "Java must leave canonical argument-record encoding to Rust";
    assert !request.containsKey("argument_record_norito_hex")
        : "Java must not expose a parallel argument-record encoder";
  }

  static void contractCallPreservesUnitAndNestedOptionTags() throws Exception {
    final Map<String, Object> fixture =
        loadSharedFixture("fixtures/kotodama/entrypoint_argument_record_v1.json");
    final Map<String, Object> boundary = object(fixture, "torii_boundary");
    final ContractInvocation invocation = new ContractInvocation(
        "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw",
        hexToBytes("11".repeat(32)),
        string(boundary, "entrypoint"),
        hexToBytes(string(object(fixture, "entrypoint_argument_record_v1"), "norito_hex")));
    for (final String value : new String[] {
        "{\"some\":null}",
        "{\"none\":true}",
        "{\"some\":{\"none\":true}}",
        "{\"some\":{\"some\":null}}"
    }) {
      final Map<String, Object> payload = Map.of("value", JsonParser.parse(value));
      final StubResponseExecutor executor = new StubResponseExecutor(
          503, "boundary reached".getBytes(StandardCharsets.UTF_8), "unavailable");
      final HttpClientTransport transport = HttpClientTransport.withExecutor(
          executor, signedClientConfig("https://fixture.invalid"));
      boolean failed = false;
      try {
        transport.prepareContractCall(
            string(boundary, "authority"),
            FeePaymentJson.parse(boundary.get("fee_payment"), "fee_payment"),
            null,
            string(boundary, "contract_alias"),
            string(boundary, "entrypoint"),
            payload,
            new ContractCallDraftIntent(invocation, Map.of()),
              applicationAuth(string(boundary, "authority"), "contract-prepare")).join();
      } catch (final CompletionException expected) {
        failed = true;
      }
      assert failed : "Tagged Option request must reach the deterministic failing boundary";
      final Map<?, ?> sent = (Map<?, ?>) JsonParser.parse(readBody(executor.lastRequest()));
      assert payload.equals(sent.get("payload")) : "Option presence was lost: " + value;
    }
  }




  private static void multisigResponseParserRejectsMalformedFields() {
    final String multisigAccountId = TestAccountIds.ed25519Authority(0x37);
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":false,"
                        + "\"resolved_multisig_account_id\":\""
                        + multisigAccountId
                        + "\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "false ok response must be rejected");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":true,"
                        + "\"resolved_multisig_account_id\":\""
                        + multisigAccountId
                        + " \"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "padded resolved multisig account id must be rejected");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":true,"
                        + "\"resolved_multisig_account_id\":\"multisig\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "non-canonical resolved multisig account id must be rejected");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":true,"
                        + "\"resolved_multisig_account_id\":\""
                        + multisigAccountId
                        + "\","
                        + "\"submitted\":\"false\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "string submitted flag must be rejected");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":true,"
                        + "\"resolved_multisig_account_id\":\""
                        + multisigAccountId
                        + "\","
                        + "\"instructions_hash\":\"aa\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "short instructions hash must be rejected");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":true,"
                        + "\"resolved_multisig_account_id\":\""
                        + multisigAccountId
                        + "\","
                        + "\"signing_message_b64\":\"not base64\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "malformed signing message must be rejected");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":true,"
                        + "\"resolved_multisig_account_id\":\""
                        + multisigAccountId
                        + "\","
                        + "\"signing_message_b64\":\"\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "empty signing message must be rejected");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                ("{"
                        + "\"ok\":true,"
                        + "\"resolved_multisig_account_id\":\""
                        + multisigAccountId
                        + "\","
                        + "\"creation_time_ms\":-1}")
                    .getBytes(StandardCharsets.UTF_8)),
        "negative creation time must be rejected");
  }

  private static void multisigResponseParserBindsAbi22DraftFields() {
    final String multisigAccountId = TestAccountIds.ed25519Authority(0x37);
    final long creationTimeMs = 1_700_000_000_009L;
    final byte[] transactionPayload =
        transactionWithPayload((byte) 0x09, creationTimeMs, 1L).encodedPayload();
    final String transactionPayloadB64 =
        Base64.getEncoder().encodeToString(transactionPayload);
    final String signingMessageB64 =
        Base64.getEncoder().encodeToString(IrohaHash.prehash(transactionPayload));
    final String valid =
        "{"
            + "\"ok\":true,"
            + "\"resolved_multisig_account_id\":\"" + multisigAccountId + "\","
            + "\"submitted\":false,"
            + "\"tx_hash_hex\":null,"
            + "\"executed_tx_hash_hex\":null,"
            + "\"creation_time_ms\":" + creationTimeMs + ","
            + "\"fee_payment\":{\"payer\":\"authority\","
            + "\"value\":{\"charge_limits\":[],\"gas_limit\":1}},"
            + "\"transaction_payload_b64\":\"" + transactionPayloadB64 + "\","
            + "\"signing_message_b64\":\"" + signingMessageB64 + "\"}";

    final MultisigResponse parsed =
        ContractJsonParser.parseMultisigResponse(valid.getBytes(StandardCharsets.UTF_8));
    assert parsed.feePayment().equals(FeePaymentIntent.authority(Collections.emptyList(), 1L))
        : "fee_payment must be returned";
    assert Long.valueOf(creationTimeMs).equals(parsed.creationTimeMs())
        : "creation_time_ms must be returned";

    for (final String tampered :
        List.of(
            valid.replace("\"gas_limit\":1", "\"gas_limit\":2"),
            valid.replace(
                "\"creation_time_ms\":" + creationTimeMs,
                "\"creation_time_ms\":" + (creationTimeMs + 1L)),
            valid.replace(
                "\"executed_tx_hash_hex\":null",
                "\"executed_tx_hash_hex\":\"" + "ab".repeat(32) + "\""),
            valid.replace("\"fee_payment\"", "\"retired_fee_payment\""))) {
      expectRuntimeException(
          () -> ContractJsonParser.parseMultisigResponse(
              tampered.getBytes(StandardCharsets.UTF_8)),
          "ABI-22 multisig draft field tampering must be rejected");
    }
  }

  private static void callContractRejectsAmbiguousTarget() {
    boolean failed = false;
    try {
      HttpClientTransport.buildContractCallDraftPayload(
          "alice",
          feePayment(5000L),
          "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw",
          "router::universal",
          "contribute",
          null);
    } catch (final IllegalArgumentException ex) {
      failed = ex.getMessage().contains("Exactly one");
    }
    assert failed : "expected ambiguous contract target rejection";
  }

  private static void callContractRejectsInvalidEntrypointOrGas() {
    for (final String entrypoint : new String[] {"", "   "}) {
      expectIllegalArgument(
          () ->
              HttpClientTransport.buildContractCallDraftPayload(
                  "alice", feePayment(1L), null, "router::universal", entrypoint, null),
          "blank contract entrypoint must be rejected");
    }
    for (final long gasLimit : new long[] {0L, -1L}) {
      expectIllegalArgument(
          () ->
              feePayment(gasLimit),
          "non-positive contract gas limit must be rejected");
    }
  }

  private static void callContractResponseRequiresOperationReceipt() {
    expectRuntimeException(
        () ->
            ContractJsonParser.parseCallResponse(
                ("{"
                        + "\"ok\":true,\"submitted\":true,\"dataspace\":\"router\","
                        + "\"code_hash_hex\":\""
                        + "44".repeat(32)
                        + "\",\"abi_hash_hex\":\""
                        + "55".repeat(32)
                        + "\",\"creation_time_ms\":1,\"entrypoint\":\"contribute\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "contract call response must require operation_receipt");
  }

  private static void contractAndMultisigTransactionHashesRequireIrohaHashOfMarker() {
    final String canonical = "ab".repeat(32);
    final String evenMarker = "aa".repeat(32);
    assert canonical.equals(
        ContractJsonParser.parseCallResponse(
                submittedContractResponse(canonical, canonical, canonical, canonical))
            .txHashHex());
    expectRuntimeException(
        () ->
            ContractJsonParser.parseCallResponse(
                submittedContractResponse(evenMarker, canonical, canonical, canonical)),
        "contract transaction hash must carry the Iroha HashOf marker");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseCallResponse(
                submittedContractResponse(" " + canonical, canonical, canonical, canonical)),
        "contract transaction hash must not be trimmed");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseCallResponse(
                submittedContractResponse(canonical, evenMarker, canonical, canonical)),
        "contract entrypoint hash must carry the Iroha HashOf marker");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseCallResponse(
                submittedContractResponse(canonical, canonical, evenMarker, canonical)),
        "receipt transaction hash must carry the Iroha HashOf marker");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseCallResponse(
                submittedContractResponse(canonical, canonical, canonical, evenMarker)),
        "receipt entrypoint hash must carry the Iroha HashOf marker");

    final String multisigAccountId = TestAccountIds.ed25519Authority(0x37);
    final String validMultisig = submittedMultisigResponse(multisigAccountId, canonical, canonical);
    assert canonical.equals(
        ContractJsonParser.parseMultisigResponse(
                validMultisig.getBytes(StandardCharsets.UTF_8))
            .executedTxHashHex());
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                submittedMultisigResponse(multisigAccountId, evenMarker, canonical)
                    .getBytes(StandardCharsets.UTF_8)),
        "multisig transaction hash must carry the Iroha HashOf marker");
    expectRuntimeException(
        () ->
            ContractJsonParser.parseMultisigResponse(
                submittedMultisigResponse(multisigAccountId, canonical, evenMarker)
                    .getBytes(StandardCharsets.UTF_8)),
        "multisig executed transaction hash must carry the Iroha HashOf marker");
  }

  private static byte[] submittedContractResponse(
      final String txHash,
      final String entrypointHash,
      final String receiptTxHash,
      final String receiptEntrypointHash) {
    return ("{"
            + "\"ok\":true,\"submitted\":true,\"dataspace\":\"router\","
            + "\"code_hash_hex\":\""
            + "44".repeat(32)
            + "\",\"abi_hash_hex\":\""
            + "55".repeat(32)
            + "\",\"creation_time_ms\":1,\"tx_hash_hex\":\""
            + txHash
            + "\",\"entrypoint_hash_hex\":\""
            + entrypointHash
            + "\",\"operation_receipt\":{"
            + "\"operation_kind\":\"contract_call\",\"status\":\"queued\","
            + "\"transport\":\"torii\",\"dataspace\":\"router\","
            + "\"tx_hash_hex\":\""
            + receiptTxHash
            + "\",\"entrypoint_hash_hex\":\""
            + receiptEntrypointHash
            + "\",\"payload_digest_hex\":\""
            + "88".repeat(32)
            + "\"}}")
        .getBytes(StandardCharsets.UTF_8);
  }

  private static String submittedMultisigResponse(
      final String multisigAccountId, final String txHash, final String executedTxHash) {
    return "{\"ok\":true,\"resolved_multisig_account_id\":\""
        + multisigAccountId
        + "\",\"submitted\":true,\"tx_hash_hex\":\""
        + txHash
        + "\",\"executed_tx_hash_hex\":\""
        + executedTxHash
        + "\",\"fee_payment\":{\"payer\":\"authority\",\"value\":{"
        + "\"charge_limits\":[],\"gas_limit\":null}}}";
  }

  private static void governanceContractRequestParsesResponse() {
    final String contractAddress =
        "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw";
    final String owner = TestAccountIds.ed25519Authority(0x11);
    final BigInteger u64Max = BigInteger.ONE.shiftLeft(64).subtract(BigInteger.ONE);
    final String responseBody =
        "{"
            + "\"found\":true,"
            + "\"contract_address\":\""
            + contractAddress
            + "\","
            + "\"contract_subject_account\":\""
            + owner
            + "\","
            + "\"dataspace\":\"router\","
            + "\"active\":true,"
            + "\"lifecycle\":{"
            + "\"version\":1,"
            + "\"origin\":\"direct\","
            + "\"origin_account\":\""
            + owner
            + "\","
            + "\"origin_proposal_content_id_hex\":null,"
            + "\"origin_governance_attempt_id_hex\":null,"
            + "\"owner\":\""
            + owner
            + "\","
            + "\"pending_owner\":\"parliament\","
            + "\"parliament_delegated\":true,"
            + "\"active_code_hash_hex\":\""
            + "77".repeat(32)
            + "\","
            + "\"revision\":"
            + u64Max
            + ","
            + "\"emergency_hold\":{"
            + "\"incident_digest_hex\":\""
            + "11".repeat(32)
            + "\","
            + "\"proposal_content_id_hex\":\""
            + "22".repeat(32)
            + "\","
            + "\"governance_attempt_id_hex\":\""
            + "33".repeat(32)
            + "\","
            + "\"reason\":\"incident response\","
            + "\"imposed_at_height\":"
            + u64Max.subtract(BigInteger.ONE)
            + ","
            + "\"expires_at_height\":"
            + u64Max
            + "}},"
            + "\"emergency_hold_active\":true,"
            + "\"code_hash_hex\":\""
            + "77".repeat(32)
            + "\","
            + "\"abi_hash_hex\":\""
            + "88".repeat(32)
            + "\","
            + "\"public_entrypoints\":[\"transfer\",\"view_balance\"]}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            200,
            responseBody.getBytes(StandardCharsets.UTF_8),
            "ok");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example/api"));

    final KeyPair keyPair;
    try {
      keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    } catch (final NoSuchAlgorithmException error) {
      throw new AssertionError(error);
    }
    final GovernanceContractResponse response =
        transport
            .getGovernanceContract(
                contractAddress,
                canonicalAuth("alice@universal", keyPair, 1_700_000_000_100L, "governance-read"))
            .join();

    assert response.found() : "Governance binding should be found";
    assert contractAddress.equals(response.contractAddress()) : "Governance contract address mismatch";
    assert "router".equals(response.dataspace()) : "Governance dataspace mismatch";
    assert "77".repeat(32).equals(response.codeHashHex()) : "Governance code hash mismatch";
    assert response.lifecycle() != null && response.lifecycle().version() == 1
        : "Governance lifecycle version mismatch";
    assert response.lifecycle() != null && u64Max.equals(response.lifecycle().revision())
        : "Governance lifecycle revision mismatch";
    assert "parliament".equals(response.lifecycle().pendingOwner())
        : "Governance pending owner mismatch";
    assert "77".repeat(32).equals(response.lifecycle().activeCodeHashHex())
        : "Governance lifecycle active code hash mismatch";
    assert response.lifecycle().emergencyHold() != null
        && u64Max.subtract(BigInteger.ONE)
            .equals(response.lifecycle().emergencyHold().imposedAtHeight())
        : "Governance emergency-hold imposed height mismatch";
    assert response.lifecycle().emergencyHold() != null
        && u64Max.equals(response.lifecycle().emergencyHold().expiresAtHeight())
        : "Governance emergency-hold expiry height mismatch";
    assert response.publicEntrypoints().equals(List.of("transfer", "view_balance"))
        : "Governance public entrypoints mismatch";

    final TransportRequest request = executor.lastRequest();
    assert request != null : "Governance contract request must be captured";
    assert request.uri().toString().equals("https://torii.example/api/v1/gov/contracts/" + contractAddress)
        : "Governance contract URI mismatch";
    assert "GET".equals(request.method()) : "Governance contract must use GET";

    expectIllegalState(
        () -> ContractJsonParser.parseGovernanceContractResponse(
            responseBody
                .replace(
                    "\"active_code_hash_hex\":\"" + "77".repeat(32) + "\"",
                    "\"active_code_hash_hex\":\"" + "66".repeat(32) + "\"")
                .getBytes(StandardCharsets.UTF_8)),
        "Governance response must bind the active lifecycle hash");
    expectIllegalState(
        () -> ContractJsonParser.parseGovernanceContractResponse(
            responseBody
                .replace(
                    "[\"transfer\",\"view_balance\"]",
                    "[\"view_balance\",\"transfer\"]")
                .getBytes(StandardCharsets.UTF_8)),
        "Governance response must require sorted public entrypoints");
    expectIllegalState(
        () -> ContractJsonParser.parseGovernanceContractResponse(
            responseBody
                .replace("\"version\":1", "\"version\":2")
                .getBytes(StandardCharsets.UTF_8)),
        "Governance response must reject incompatible lifecycle versions");
    expectIllegalState(
        () -> ContractJsonParser.parseGovernanceContractResponse(
            responseBody
                .replace(
                    "\"revision\":" + u64Max,
                    "\"revision\":18446744073709551616")
                .getBytes(StandardCharsets.UTF_8)),
        "Governance response must reject lifecycle revisions above u64");
    expectIllegalState(
        () -> ContractJsonParser.parseGovernanceContractResponse(
            ("{\"found\":false,\"contract_address\":\""
                    + contractAddress
                    + "\",\"dataspace\":\"router\",\"active\":null}")
                .getBytes(StandardCharsets.UTF_8)),
        "Governance absent response must reject extra fields");
  }

  private static void resolveAccountAliasRequestParsesResponse() {
    final String accountId = TestAccountIds.ed25519Authority(0x11);
    final String json =
        "{"
            + "\"alias\":\"alice@universal\","
            + "\"account_id\":\""
            + accountId
            + "\","
            + "\"index\":7,"
            + "\"source\":\"directory\""
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example/api")).build());

    final Optional<AccountAliasResolution> response =
        transport.resolveAccountAlias("alice@universal").join();

    assert response.isPresent() : "Account alias resolution should be present";
    final AccountAliasResolution resolution = response.orElseThrow();
    assert "alice@universal".equals(resolution.alias()) : "Alias mismatch";
    assert accountId.equals(resolution.accountId()) : "Account id mismatch";
    assert BigInteger.valueOf(7L).equals(resolution.index()) : "Index mismatch";
    assert "directory".equals(resolution.source()) : "Source mismatch";

    final TransportRequest request = executor.lastRequest();
    assert request != null : "Account alias resolve request must be captured";
    assert "POST".equals(request.method()) : "Account alias resolve must use POST";
    assert request.uri().toString().equals("https://torii.example/api/v1/aliases/resolve")
        : "Account alias resolve URI mismatch";
    assert request.headers().getOrDefault("Content-Type", List.of()).contains("application/json")
        : "Account alias resolve must send JSON";
    assert readBody(request).equals("{\"alias\":\"alice@universal\"}")
        : "Account alias resolve payload mismatch";
  }

  private static void resolveRestrictedAccountAliasUsesCanonicalAuthentication()
      throws Exception {
    final String accountId = TestAccountIds.ed25519Authority(0x42);
    final String json =
        "{"
            + "\"alias\":\"merchant@private\","
            + "\"account_id\":\""
            + accountId
            + "\","
            + "\"source\":\"world_state\""
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example/api"));
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth("alice@universal", keyPair, 1_700_000_000_000L, "alias-resolve-nonce-1");

    final Optional<AccountAliasResolution> response =
        transport.resolveAccountAlias("merchant@private", auth).join();

    assert response.isPresent() : "Restricted alias resolution should be present";
    assert accountId.equals(response.orElseThrow().accountId())
        : "Restricted alias target mismatch";
    final TransportRequest request = executor.lastRequest();
    assert request != null : "Restricted alias request must be captured";
    assert "alice@universal".equals(request.headers().get(CanonicalRequestSigner.HEADER_ACCOUNT).get(0))
        : "Canonical account header mismatch";
    assert "1700000000000"
        .equals(request.headers().get(CanonicalRequestSigner.HEADER_TIMESTAMP_MS).get(0))
        : "Canonical timestamp header mismatch";
    assert "alias-resolve-nonce-1"
        .equals(request.headers().get(CanonicalRequestSigner.HEADER_NONCE).get(0))
        : "Canonical nonce header mismatch";
    assertCanonicalSignature(
        request, keyPair.getPublic(), 1_700_000_000_000L, "alias-resolve-nonce-1");
  }

  static void aliasSetupPlanningIsCanonicalSignedReadOnlyAndParsesTypedPlan()
      throws Exception {
    final String authority = TestAccountIds.ed25519Authority(0x41);
    final String asset = TestAssetDefinitionIds.PRIMARY;
    final ResolvedAccountAliasV1 alias =
        new ResolvedAccountAliasV1(AccountAliasName.parse("merchant@banka.paynet"), 7L);
    final AliasQuoteGuardV1 guard =
        new AliasQuoteGuardV1(3, asset, "5", 1_700_000_100_000L);
    final AliasSetupModels.AccountAliasIntent intent =
        new AliasSetupModels.AccountAliasIntent(
            new AliasSetupModels.AliasAccountIntentV1(
                alias,
                authority,
                AliasSetupModels.AccountProvisionV1.CREATE,
                AliasSetupModels.AccountAliasRoleV1.PRIMARY));
    final AliasSetupPlanRequestV1 requestBody =
        new AliasSetupPlanRequestV1(
            Collections.singletonList(
                new EnsureAlias(
                    intent,
                    new AliasSetupModels.AliasLeaseAcquisitionV1(1, null),
                    guard)));
    final AliasSetupModels.AliasTransactionPlanBodyV1 planBody =
        new AliasSetupModels.AliasTransactionPlanBodyV1(
            1,
            authority,
            VERIFYING_KEY_NETWORK_ID,
            new AliasSetupModels.AliasPlanAnchorV1(9, "01".repeat(32)),
            Collections.singletonList(
                new AliasSetupModels.AliasPlanResourceV1(
                    intent,
                    AliasSetupModels.AliasPlanDispositionV1.CREATE,
                    new AliasSetupModels.AliasLeaseQuoteV1(
                        new AliasSetupModels.AccountAliasTarget(alias),
                        1,
                        "3",
                        guard,
                        1_800_000_000_000L,
                        1_800_000_100_000L,
                        1_800_000_200_000L),
                    0L)),
            Collections.singletonList(
                new AliasSetupModels.AliasFramedInstructionV1(
                    EnsureAlias.WIRE_ID, new byte[] {0x4e, 0x52, 0x54, 0x30})),
            Collections.singletonList(new AliasSetupModels.AliasAssetTotalV1(asset, "3")),
            Collections.emptyList(),
            Collections.emptyList(),
            1_700_000_100_000L);
    final AliasTransactionPlanV1 responsePlan =
        new AliasTransactionPlanV1(planBody, "03".repeat(32));
    final StubResponseExecutor executor =
        new StubResponseExecutor(
            200,
            JsonEncoder.encode(responsePlan.toJsonMap()).getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            signedClientConfig("https://torii.example/api"));
    final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    final ToriiCanonicalRequestAuth auth =
        canonicalAuth(authority, keyPair, 1_700_000_000_000L, "alias-plan-nonce-1");

    final AliasTransactionPlanV1 plan = transport.planAliasSetup(requestBody, auth).join();

    assert authority.equals(plan.body().authority()) : "Alias plan authority mismatch";
    assert plan.body().resources().get(0).disposition()
        == AliasSetupModels.AliasPlanDispositionV1.CREATE;
    final TransportRequest request = executor.lastRequest();
    assert request != null : "Alias setup plan request must be captured";
    assert "POST".equals(request.method()) : "Alias setup planning must use POST";
    assert "https://torii.example/api/v1/aliases/setup/plan".equals(request.uri().toString())
        : "Alias setup planning must use the read-only planner route";
    assert CanonicalRequestSigningTestSupport.canonicalAccountHeader(authority).equals(
        request.headers().get(CanonicalRequestSigner.HEADER_ACCOUNT).get(0));
    @SuppressWarnings("unchecked")
    final Map<String, Object> sent = (Map<String, Object>) JsonParser.parse(readBody(request));
    assert Long.valueOf(1L).equals(sent.get("schema_version"));
    assert ((List<?>) sent.get("intents")).size() == 1;
    assert !sent.containsKey("private_key");
    assert !sent.containsKey("payment_proof");
    assertCanonicalSignature(
        request, keyPair.getPublic(), 1_700_000_000_000L, "alias-plan-nonce-1");
  }

  private static void resolveAccountAliasAllowsNotFound() {
    final StubResponseExecutor executor = new StubResponseExecutor(404, new byte[0], "not found");
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example")).build());

    final Optional<AccountAliasResolution> response =
        transport.resolveAccountAlias("missing@universal").join();
    assert response.isEmpty() : "404 account alias resolution should return Optional.empty";

    final TransportRequest request = executor.lastRequest();
    assert request != null : "Account alias resolve request must be captured";
    assert request.uri().toString().equals("https://torii.example/v1/aliases/resolve")
        : "Account alias resolve URI mismatch";
    assert readBody(request).equals("{\"alias\":\"missing@universal\"}")
        : "Account alias resolve payload mismatch";
  }

  private static void resolveAccountAliasRequestParsesResponseWithoutIndex() {
    final String accountId = TestAccountIds.ed25519Authority(0x13);
    final String json =
        "{"
            + "\"alias\":\"banking@centralbank.universal\","
            + "\"account_id\":\""
            + accountId
            + "\","
            + "\"source\":\"rekey_record\""
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example/api")).build());

    final Optional<AccountAliasResolution> response =
        transport.resolveAccountAlias("banking@centralbank.universal").join();

    assert response.isPresent() : "Account alias resolution should be present";
    final AccountAliasResolution resolution = response.orElseThrow();
    assert "banking@centralbank.universal".equals(resolution.alias()) : "Alias mismatch";
    assert accountId.equals(resolution.accountId()) : "Account id mismatch";
    assert resolution.index() == null : "Index should be absent when the payload omits it";
    assert "rekey_record".equals(resolution.source()) : "Source mismatch";
  }

  private static void resolveAccountAliasRejectsNonIntegerIndex() {
    final String accountId = TestAccountIds.ed25519Authority(0x14);
    final String json =
        "{"
            + "\"alias\":\"alice@universal\","
            + "\"account_id\":\""
            + accountId
            + "\","
            + "\"index\":3.5"
            + "}";
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, json.getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example")).build());

    final CompletableFuture<Optional<AccountAliasResolution>> future =
        transport.resolveAccountAlias("alice@universal");
    boolean threw = false;
    try {
      future.join();
    } catch (final java.util.concurrent.CompletionException ex) {
      threw = true;
    }
    assert threw : "Non-integer index must complete exceptionally";
    assert future.isCompletedExceptionally()
        : "Future must be completed exceptionally for a non-integer index";
  }

  private static void accountAliasParserRejectsNonExactResponseFields() {
    final String accountId = TestAccountIds.ed25519Authority(0x15);
    final String canonical =
        "{"
            + "\"alias\":\"alice@universal\","
            + "\"account_id\":\""
            + accountId
            + "\","
            + "\"index\":7,"
            + "\"source\":\"directory\""
            + "}";
    final String[][] cases = {
      {
        "account alias resolution.alias",
        canonical.replace("\"alias\":\"alice@universal\"", "\"alias\":\" alice@universal\"")
      },
      {
        "account alias resolution.account_id",
        canonical.replace(
            "\"account_id\":\"" + accountId + "\"",
            "\"account_id\":\"" + accountId + " \"")
      },
      {
        "account alias resolution.source",
        canonical.replace("\"source\":\"directory\"", "\"source\":\" directory\"")
      }
    };
    for (final String[] testCase : cases) {
      assertParseFails(
          testCase[0],
          () -> AccountAliasJsonParser.parseResolution(testCase[1].getBytes(StandardCharsets.UTF_8)));
    }
  }

  private static void resolveAccountAliasFailsOnMalformedJson() {
    final StubResponseExecutor executor =
        new StubResponseExecutor(200, "not json".getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder().setBaseUri(URI.create("https://torii.example")).build());

    final CompletableFuture<Optional<AccountAliasResolution>> future =
        transport.resolveAccountAlias("alice@universal");
    boolean threw = false;
    try {
      future.join();
    } catch (final java.util.concurrent.CompletionException ex) {
      threw = true;
    }
    assert threw : "Malformed JSON must complete exceptionally";
    assert future.isCompletedExceptionally()
        : "Future must be completed exceptionally for malformed JSON";
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> loadSharedFixture(final String relativePath) throws Exception {
    Path cursor = Paths.get("").toAbsolutePath();
    while (cursor != null) {
      final Path candidate = cursor.resolve(relativePath);
      if (Files.exists(candidate)) {
        return (Map<String, Object>)
            JsonParser.parse(new String(Files.readAllBytes(candidate), StandardCharsets.UTF_8));
      }
      cursor = cursor.getParent();
    }
    throw new IllegalStateException(relativePath + " was not found");
  }

  private static String verifierKeyCommitment(final String backend, final byte[] bytes)
      throws Exception {
    final MessageDigest digest = MessageDigest.getInstance("SHA-256");
    final byte[] backendBytes = backend.getBytes(StandardCharsets.UTF_8);
    digest.update("iroha:zk:v1:vk".getBytes(StandardCharsets.UTF_8));
    updateU64Be(digest, backendBytes.length);
    digest.update(backendBytes);
    updateU64Be(digest, bytes.length);
    digest.update(bytes);
    return hex(digest.digest()).toLowerCase(Locale.ROOT);
  }

  private static String verifyingKeyDraftJson(final byte[] transactionPayload) {
    final String transactionPayloadB64 =
        Base64.getEncoder().encodeToString(transactionPayload);
    final String signingMessageB64 =
        Base64.getEncoder().encodeToString(IrohaHash.prehash(transactionPayload));
    return "{\"submitted\":false,\"transaction_payload_b64\":\""
        + transactionPayloadB64
        + "\",\"signing_message_b64\":\""
        + signingMessageB64
        + "\"}";
  }

  private static byte[] verifyingKeyTransactionPayload(
      final Map<String, Object> request,
      final VerifyingKeyDraftBinding.Operation operation) {
    return verifyingKeyTransactionPayload(
        request,
        operation,
        VERIFYING_KEY_NETWORK_ID,
        (String) request.get("authority"),
        null);
  }

  private static byte[] verifyingKeyTransactionPayload(
      final Map<String, Object> request,
      final VerifyingKeyDraftBinding.Operation operation,
      final NetworkId networkId,
      final String authority,
      final List<InstructionBox> instructions) {
    final Integer discriminant =
        org.hyperledger.iroha.android.address.AccountAddress.detectI105Discriminant(authority);
    if (discriminant == null) {
      throw new AssertionError("test authority must be canonical I105");
    }
    final List<InstructionBox> instructionList =
        instructions == null
            ? List.of(VerifyingKeyDraftBinding.expectedInstruction(request, operation))
            : instructions;
    final TransactionPayload payload =
        TransactionPayload.builder()
            .setNetworkId(networkId)
            .setAuthority(authority)
            .setCreationTimeMs(1_700_000_000_000L)
            .setInstructions(instructionList)
            .setTimeToLiveMs(5_000L)
            .setNonce(1L)
            .setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), null))
            .build();
    try {
      return new NoritoJavaCodecAdapter(discriminant).encodeTransaction(payload);
    } catch (final Exception ex) {
      throw new IllegalStateException("failed to encode verifying-key transaction fixture", ex);
    }
  }

  private static void expectVerifierDraftReject(
      final byte[] transactionPayload,
      final Map<String, Object> request,
      final String message) {
    expectIllegalArgument(
        () ->
            VerifyingKeyTransactionDraft.parseRegister(
                verifyingKeyDraftJson(transactionPayload)
                    .getBytes(StandardCharsets.UTF_8),
                VERIFYING_KEY_NETWORK_ID,
                request),
        message);
  }

  private static void updateU64Be(final MessageDigest digest, final long value) {
    for (int shift = 56; shift >= 0; shift -= 8) {
      digest.update((byte) (value >>> shift));
    }
  }

  private static VerifyingKeyRegisterRequest.Builder verifierKeyRegisterRequestBuilder() {
    return VerifyingKeyRegisterRequest.builder()
        .authority(TestAccountIds.ed25519Authority(0x37))
        .backend("pipa-r/pasta")
        .name("transfer_vk")
        .version(1L)
        .circuitId("transfer-v1")
        .publicInputsSchemaHashHex("aa".repeat(32))
        .gasScheduleId("halo2-default")
        .verifyingKeyBytes(new byte[] {1});
  }

  private static VerifyingKeyUpdateRequest.Builder verifierKeyUpdateRequestBuilder() {
    return VerifyingKeyUpdateRequest.builder()
        .authority(TestAccountIds.ed25519Authority(0x37))
        .backend("pipa-r/pasta")
        .name("transfer_vk")
        .version(1L)
        .circuitId("transfer-v1")
        .publicInputsSchemaHashHex("aa".repeat(32))
        .verifyingKeyBytes(new byte[] {1});
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> object(final Map<String, Object> root, final String key) {
    final Object value = root.get(key);
    if (!(value instanceof Map)) {
      throw new IllegalArgumentException(key + " must be an object");
    }
    return (Map<String, Object>) value;
  }

  private static String string(final Map<String, Object> root, final String key) {
    final Object value = root.get(key);
    if (!(value instanceof String)) {
      throw new IllegalArgumentException(key + " must be a string");
    }
    return (String) value;
  }

  private static Number number(final Map<String, Object> root, final String key) {
    final Object value = root.get(key);
    if (value instanceof Number) {
      return (Number) value;
    }
    if (value instanceof String) {
      return new BigInteger((String) value);
    }
    throw new IllegalArgumentException(key + " must be a number");
  }

  private static void expectIllegalArgument(final Runnable action, final String message) {
    boolean failed = false;
    try {
      action.run();
    } catch (final IllegalArgumentException expected) {
      failed = true;
    }
    assert failed : message;
  }

  private static void expectIllegalState(final Runnable action, final String message) {
    boolean failed = false;
    try {
      action.run();
    } catch (final IllegalStateException expected) {
      failed = true;
    }
    assert failed : message;
  }

  private static void expectCompletionIllegalArgument(
      final CompletableFuture<?> future, final String message) {
    boolean failed = false;
    try {
      future.join();
    } catch (final java.util.concurrent.CompletionException error) {
      failed = error.getCause() instanceof IllegalArgumentException;
    }
    assert failed : message;
  }

  private static void expectVerifierReject(
      final Runnable action, final CapturingExecutor executor, final String message) {
    final TransportRequest before = executor.lastRequest;
    expectIllegalArgument(action, message);
    assert executor.lastRequest == before : message + " before sending an HTTP request";
  }

  private static void expectRuntimeException(final Runnable action, final String message) {
    boolean failed = false;
    try {
      action.run();
    } catch (final RuntimeException expected) {
      failed = true;
    }
    assert failed : message;
  }

  private static void invalidateAndCancelDelegatesToExecutor() {
    final InvalidationTrackingExecutor executor = new InvalidationTrackingExecutor();
    final ClientConfig config =
        ClientConfig.builder().setBaseUri(URI.create("https://localhost:8080")).build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);
    transport.invalidateAndCancel();
    assert executor.invalidated : "invalidateAndCancel should reach the executor";
  }

  private static ToriiCanonicalRequestAuth applicationAuth(
      final String accountId, final String nonce) {
    try {
      final KeyPair keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
      return canonicalAuth(accountId, keyPair, 1_700_000_000_123L, nonce);
    } catch (final Exception ex) {
      throw new IllegalStateException("failed to create application request signer", ex);
    }
  }

  static ToriiCanonicalRequestAuth canonicalAuth(
      final String accountId,
      final KeyPair keyPair,
      final Long timestampMs,
      final String nonce) {
    return new ToriiCanonicalRequestAuth(
        accountId,
        message -> signEd25519(keyPair, message),
        timestampMs,
        nonce,
        Arrays.copyOfRange(keyPair.getPublic().getEncoded(), 12, 44));
  }

  private static byte[] signEd25519(final KeyPair keyPair, final byte[] message) {
    try {
      final Signature signer = Signature.getInstance("Ed25519");
      signer.initSign(keyPair.getPrivate());
      signer.update(message);
      return signer.sign();
    } catch (final Exception ex) {
      throw new IllegalStateException("failed to sign canonical request fixture", ex);
    }
  }

  static String vpnProfileJson() {
    return "{"
        + "\"available\":true,"
        + "\"relay_endpoint\":\"/dns/relay.example/udp/9443/quic\","
        + "\"supported_exit_classes\":[\"standard\",\"low-latency\",\"high-security\"],"
        + "\"default_exit_class\":\"standard\","
        + "\"lease_secs\":600,"
        + "\"dns_push_interval_secs\":60,"
        + "\"meter_family\":\"soranet.vpn.standard\","
        + "\"route_pushes\":[\"0.0.0.0/0\"],"
        + "\"excluded_routes\":[\"10.0.0.0/8\"],"
        + "\"dns_servers\":[\"1.1.1.1\"],"
        + "\"tunnel_addresses\":[\"10.208.0.2/32\"],"
        + "\"mtu_bytes\":1280,"
        + "\"display_billing_label\":\"standard XOR\","
        + "\"operator_account_id\":\"soraQﾌcｴSYLｳaPﾊRﾑT1JｸJﾊCAFdﾖpヰCdHkﾋh7ovﾔ4HｼvDPqﾋNﾃｶﾅﾈｾﾚｶPiｴｻsGｻVJSYGK\","
        + "\"lease_fee\":\"1000000.25\","
        + "\"settlement_grace_secs\":120,"
        + "\"flow_label_bits\":24,"
        + "\"padding_budget_ms\":15,"
        + "\"relay_id_hex\":\""
        + VALID_ED25519_PUBLIC_KEY_HEX
        + "\","
        + "\"relay_mldsa65_public_key_hex\":\""
        + VALID_MLDSA65_PUBLIC_KEY_HEX
        + "\","
        + "\"descriptor_commit_hex\":\""
        + "cd".repeat(32)
        + "\","
        + "\"tls_server_name\":\"relay.example\","
        + "\"relay_tls_spki_sha256_hex\":\""
        + "ab".repeat(32)
        + "\","
        + "\"relay_certificate_sha256_hex\":\""
        + "ef".repeat(32)
        + "\","
        + "\"directory_snapshot_digest_hex\":\""
        + "42".repeat(32)
        + "\""
        + "}";
  }

  static String vpnQuoteJson(final String quoteId, final String meteringKey) {
    return "{"
        + "\"quote_id\":\""
        + quoteId
        + "\",\"lease_id_hex\":\""
        + quoteId
        + "\",\"session_id_hex\":\""
        + "aa".repeat(16)
        + "\",\"payment_reference\":\""
        + quoteId
        + "\",\"account_id\":\"alice\","
        + "\"exit_class\":\"low-latency\","
        + "\"relay_endpoint\":\"/dns/relay.example/udp/9443/quic\","
        + "\"lease_secs\":600,"
        + "\"quote_expires_at_ms\":1700000600000,"
        + "\"fee_asset_id\":\"xor#universal.universal\","
        + "\"escrow_account_id\":\"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ\","
        + "\"operator_account_id\":\"soraQﾌcｴSYLｳaPﾊRﾑT1JｸJﾊCAFdﾖpヰCdHkﾋh7ovﾔ4HｼvDPqﾋNﾃｶﾅﾈｾﾚｶPiｴｻsGｻVJSYGK\","
        + "\"lease_fee\":\"1000000.25\","
        + "\"route_pushes\":[\"0.0.0.0/0\"],"
        + "\"excluded_routes\":[],"
        + "\"dns_servers\":[\"1.1.1.1\"],"
        + "\"tunnel_addresses\":[\"10.208.0.2/32\"],"
        + "\"mtu_bytes\":1280,"
        + "\"meter_family\":\"soranet.vpn.standard\","
        + "\"flow_label_bits\":24,"
        + "\"padding_budget_ms\":15,"
        + "\"relay_id_hex\":\""
        + meteringKey
        + "\","
        + "\"relay_mldsa65_public_key_hex\":\""
        + VALID_MLDSA65_PUBLIC_KEY_HEX
        + "\","
        + "\"descriptor_commit_hex\":\""
        + "cd".repeat(32)
        + "\","
        + "\"tls_server_name\":\"relay.example\","
        + "\"relay_tls_spki_sha256_hex\":\""
        + "ab".repeat(32)
        + "\","
        + "\"relay_certificate_sha256_hex\":\""
        + "ef".repeat(32)
        + "\","
        + "\"directory_snapshot_digest_hex\":\""
        + "42".repeat(32)
        + "\",\"metering_public_key_hex\":\""
        + meteringKey
        + "\",\"open_lease_instruction\":{"
+ "\"wire_id\":\"iroha.instruction.v1::vpn::OpenVpnLeaseEscrow\","
        + "\"payload_hex\":\"cafe\"}"
        + "}";
  }

  static String vpnSessionJson(
      final String sessionId, final String quoteId, final String paymentTxHash) {
    return "{"
        + "\"session_id\":\""
        + sessionId
        + "\",\"account_id\":\"alice\","
        + "\"exit_class\":\"standard\","
        + "\"relay_endpoint\":\"/dns/relay.example/udp/9443/quic\","
        + "\"lease_secs\":600,"
        + "\"expires_at_ms\":1700000600000,"
        + "\"connected_at_ms\":1700000000000,"
        + "\"meter_family\":\"soranet.vpn.standard\","
        + "\"quote_id\":\""
        + quoteId
        + "\",\"payment_reference\":\""
        + quoteId
        + "\",\"payment_tx_hash\":\""
        + paymentTxHash
        + "\",\"fee_asset_id\":\"xor#universal.universal\","
        + "\"escrow_account_id\":\"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ\","
        + "\"operator_account_id\":\"soraQﾌcｴSYLｳaPﾊRﾑT1JｸJﾊCAFdﾖpヰCdHkﾋh7ovﾔ4HｼvDPqﾋNﾃｶﾅﾈｾﾚｶPiｴｻsGｻVJSYGK\","
        + "\"lease_fee\":\"1000000.25\","
        + "\"flow_label_bits\":24,"
        + "\"padding_budget_ms\":15,"
        + "\"relay_id_hex\":\""
        + VALID_ED25519_PUBLIC_KEY_HEX
        + "\","
        + "\"relay_mldsa65_public_key_hex\":\""
        + VALID_MLDSA65_PUBLIC_KEY_HEX
        + "\","
        + "\"descriptor_commit_hex\":\""
        + "cd".repeat(32)
        + "\","
        + "\"tls_server_name\":\"relay.example\","
        + "\"relay_tls_spki_sha256_hex\":\""
        + "ab".repeat(32)
        + "\","
        + "\"relay_certificate_sha256_hex\":\""
        + "ef".repeat(32)
        + "\","
        + "\"directory_snapshot_digest_hex\":\""
        + "42".repeat(32)
        + "\",\"route_pushes\":[\"0.0.0.0/0\"],"
        + "\"excluded_routes\":[],"
        + "\"dns_servers\":[\"1.1.1.1\"],"
        + "\"tunnel_addresses\":[\"10.208.0.2/32\"],"
        + "\"mtu_bytes\":1280,"
        + "\"helper_ticket_hex\":\""
        + VPN_HELPER_TICKET_HEX
        + "\","
        + "\"bytes_in\":0,"
        + "\"bytes_out\":0,"
        + "\"status\":\"active\""
        + "}";
  }

  static String vpnReceiptJson(
      final String sessionId,
      final String quoteId,
      final String leaseId,
      final String paymentTxHash,
      final boolean settled) {
    final String status = settled ? "settled" : "disconnected";
    final String source = settled ? "relay" : "torii";
    final String earned = settled ? "750000.125" : "0";
    final String refunded = settled ? "250000.125" : "1000000.25";
    final String settlement =
        settled
            ? ",\"settle_lease_instruction\":{"
                + "\"wire_id\":\"iroha.instruction.v1::vpn::SettleVpnLease\","
                + "\"payload_hex\":\"f00d\"}"
            : ",\"settle_lease_instruction\":null";
    return "{"
        + "\"session_id\":\""
        + sessionId
        + "\",\"account_id\":\"alice\","
        + "\"exit_class\":\"standard\","
        + "\"relay_endpoint\":\"/dns/relay.example/udp/9443/quic\","
        + "\"meter_family\":\"soranet.vpn.standard\","
        + "\"connected_at_ms\":1700000000000,"
        + "\"disconnected_at_ms\":1700000010000,"
        + "\"duration_ms\":10000,"
        + "\"bytes_in\":1024,"
        + "\"bytes_out\":2048,"
        + "\"status\":\""
        + status
        + "\",\"receipt_source\":\""
        + source
        + "\",\"quote_id\":\""
        + quoteId
        + "\",\"payment_tx_hash\":\""
        + paymentTxHash
        + "\",\"fee_asset_id\":\"xor#universal.universal\","
        + "\"escrow_account_id\":\"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ\","
        + "\"operator_account_id\":\"soraQﾌcｴSYLｳaPﾊRﾑT1JｸJﾊCAFdﾖpヰCdHkﾋh7ovﾔ4HｼvDPqﾋNﾃｶﾅﾈｾﾚｶPiｴｻsGｻVJSYGK\","
        + "\"lease_fee\":\"1000000.25\","
        + "\"earned_fee\":\""
        + earned
        + "\",\"refunded_fee\":\""
        + refunded
        + "\",\"lease_id_hex\":\""
        + leaseId
        + "\""
        + settlement
        + "}";
  }

  private static String hex(final byte[] bytes) {
    final StringBuilder builder = new StringBuilder(bytes.length * 2);
    for (final byte b : bytes) {
      builder.append(String.format("%02X", b & 0xFF));
    }
    return builder.toString();
  }

  private static String repeatText(final String value, final int count) {
    final StringBuilder builder = new StringBuilder(value.length() * count);
    for (int index = 0; index < count; index++) {
      builder.append(value);
    }
    return builder.toString();
  }

  private static byte[] hexToBytes(final String hex) {
    final byte[] bytes = new byte[hex.length() / 2];
    for (int index = 0; index < bytes.length; index++) {
      final int offset = index * 2;
      bytes[index] = (byte) Integer.parseInt(hex.substring(offset, offset + 2), 16);
    }
    return bytes;
  }

  private static String readBody(final TransportRequest request) {
    return new String(request.body(), StandardCharsets.UTF_8);
  }

  private static final class CapturingExecutor implements HttpTransportExecutor {
    private TransportRequest lastRequest;
    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      this.lastRequest = Objects.requireNonNull(request, "request");
      if (isCapabilitiesRequest(request)) {
        return CompletableFuture.completedFuture(compatibleCapabilitiesResponse());
      }
      return CompletableFuture.completedFuture(
          new TransportResponse(202, new byte[0], "accepted", Map.of(), null, false));
    }
  }

  private static final class FailingExecutor implements HttpTransportExecutor {
    private final RuntimeException error;
    private FailingExecutor(final RuntimeException error) {
      this.error = error;
    }
    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      final CompletableFuture<TransportResponse> future = new CompletableFuture<>();
      future.completeExceptionally(error);
      return future;
    }
  }

  private static final class CountingFailingExecutor implements HttpTransportExecutor {
    private final RuntimeException error;
    private int callCount = 0;
    private CountingFailingExecutor(final RuntimeException error) {
      this.error = error;
    }
    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      callCount++;
      final CompletableFuture<TransportResponse> future = new CompletableFuture<>();
      future.completeExceptionally(error);
      return future;
    }
  }

  private static final class ScriptedExecutor implements HttpTransportExecutor {
    private final TransportResponse[] responses;
    private int index = 0;
    private ScriptedExecutor(final TransportResponse... responses) {
      this.responses = Objects.requireNonNull(responses, "responses");
    }
    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      if (isCapabilitiesRequest(request)) {
        return CompletableFuture.completedFuture(compatibleCapabilitiesResponse());
      }
      final int position = index < responses.length ? index : responses.length - 1;
      index++;
      return CompletableFuture.completedFuture(responses[position]);
    }
  }

  private static final class RecordingTelemetrySink implements TelemetrySink {
    private final List<GaugeEvent> events = new ArrayList<>();
    @Override
    public void onRequest(final TelemetryRecord record) {}
    @Override
    public void onResponse(final TelemetryRecord record, final ClientResponse response) {}
    @Override
    public void onFailure(final TelemetryRecord record, final Throwable error) {}
    @Override
    public void emitSignal(final String signalId, final Map<String, Object> fields) {
      events.add(new GaugeEvent(signalId, fields));
    }
    GaugeEvent lastEvent(final String signalId) {
      for (int i = events.size() - 1; i >= 0; --i) {
        final GaugeEvent event = events.get(i);
        if (event.signalId().equals(signalId)) {
          return event;
        }
      }
      return null;
    }
    List<Map<String, Object>> eventsBySignal(final String signalId) {
      final List<Map<String, Object>> matches = new ArrayList<>();
      for (final GaugeEvent event : events) {
        if (event.signalId().equals(signalId)) {
          matches.add(event.fields());
        }
      }
      return matches;
    }
    private static final class GaugeEvent {
      private final String signalId;
      private final Map<String, Object> fields;
      private GaugeEvent(final String signalId, final Map<String, Object> fields) {
        this.signalId = signalId;
        this.fields = fields;
      }
      String signalId() {
        return signalId;
      }
      Map<String, Object> fields() {
        return fields;
      }
    }
  }

  private static final class StubResponseExecutor implements HttpTransportExecutor {
    private final TransportResponse response;
    private final URI finalUriOverride;
    private final boolean redirected;
    private final boolean includeProvenance;
    private TransportRequest lastRequest;
    private StubResponseExecutor(final int statusCode, final byte[] body) {
      this(statusCode, body, "accepted");
    }
    private StubResponseExecutor(
        final int statusCode, final byte[] body, final String message) {
      this(statusCode, body, message, Map.of());
    }
    private StubResponseExecutor(
        final int statusCode,
        final byte[] body,
        final String message,
        final Map<String, List<String>> headers) {
      this(statusCode, body, message, headers, null, false, true);
    }
    private StubResponseExecutor(
        final int statusCode,
        final byte[] body,
        final String message,
        final Map<String, List<String>> headers,
        final URI finalUriOverride,
        final boolean redirected,
        final boolean includeProvenance) {
      this.response = new TransportResponse(statusCode, body, message, headers, null, false);
      this.finalUriOverride = finalUriOverride;
      this.redirected = redirected;
      this.includeProvenance = includeProvenance;
    }
    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      lastRequest = request;
      if (isCapabilitiesRequest(request)) {
        return CompletableFuture.completedFuture(compatibleCapabilitiesResponse());
      }
      if (!includeProvenance) {
        return CompletableFuture.completedFuture(response);
      }
      final URI finalUri = finalUriOverride == null ? request.uri() : finalUriOverride;
      return CompletableFuture.completedFuture(
          new TransportResponse(
              response.statusCode(),
              response.body(),
              response.message(),
              response.headers(),
              finalUri,
              redirected));
    }
    TransportRequest lastRequest() {
      return lastRequest;
    }
  }


  private record QueuedResponse(int statusCode, String body) {}

  private static final class QueueResponseExecutor implements HttpTransportExecutor {
    private final java.util.ArrayDeque<QueuedResponse> responses;
    private final List<TransportRequest> requests = new ArrayList<>();
    private QueueResponseExecutor(final List<QueuedResponse> responses) {
      this.responses = new java.util.ArrayDeque<>(responses);
    }
    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      requests.add(request);
      if (isCapabilitiesRequest(request)) {
        return CompletableFuture.completedFuture(compatibleCapabilitiesResponse());
      }
      final QueuedResponse response = responses.removeFirst();
      return CompletableFuture.completedFuture(
          new TransportResponse(
              response.statusCode(),
              response.body().getBytes(StandardCharsets.UTF_8),
              "ok",
              Map.of(),
              null,
              false));
    }
    List<TransportRequest> requests() {
      return requests;
    }
  }

  private static final class InvalidationTrackingExecutor implements HttpTransportExecutor {
    private boolean invalidated = false;
    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      return CompletableFuture.completedFuture(
          new TransportResponse(200, new byte[0], "ok", Map.of(), null, false));
    }
    @Override
    public void invalidateAndCancel() {
      invalidated = true;
    }
  }

  private static final class RecordingObserver implements ClientObserver {
    private final AtomicInteger requestCount = new AtomicInteger();
    private final AtomicInteger responseCount = new AtomicInteger();
    private final AtomicInteger failureCount = new AtomicInteger();
    @Override
    public void onRequest(final TransportRequest request) {
      requestCount.incrementAndGet();
    }
    @Override
    public void onResponse(final TransportRequest request, final ClientResponse response) {
      responseCount.incrementAndGet();
    }
    @Override
    public void onFailure(final TransportRequest request, final Throwable error) {
      failureCount.incrementAndGet();
    }
  }

  private static int aliasCounter = 0;

  private static byte[] contractCallDraftJson(
      final TransactionPayload payload,
      final ContractCallDraftIntent intent,
      final FeePaymentIntent feePayment,
      final String contractAlias) {
    final byte[] encodedPayload = encodeTransactionPayload(payload);
    final Map<String, Object> receipt = new LinkedHashMap<>();
    receipt.put("operation_kind", "contract_call");
    receipt.put("status", "pending_signature");
    receipt.put("transport", "torii");
    receipt.put("dataspace", "router");
    receipt.put("contract_alias", contractAlias);
    receipt.put("contract_address", intent.invocation().contractAddress());
    receipt.put("code_hash_hex", hexBytes(intent.invocation().expectedCodeHash()));
    receipt.put("abi_hash_hex", "55".repeat(32));
    receipt.put("tx_hash_hex", null);
    receipt.put("entrypoint", intent.invocation().entrypoint());
    receipt.put("entrypoint_hash_hex", null);
    receipt.put("gas_limit", feePayment.gasLimit());
    receipt.put("gas_used", null);
    receipt.put("fee_payment", feePayment.toJsonMap());
    receipt.put("payload_digest_hex", CONTRACT_BUYER_PAYLOAD_DIGEST_HEX);
    final Map<String, Object> root = new LinkedHashMap<>();
    root.put("ok", true);
    root.put("submitted", false);
    root.put("dataspace", "router");
    root.put("code_hash_hex", hexBytes(intent.invocation().expectedCodeHash()));
    root.put("abi_hash_hex", "55".repeat(32));
    root.put("creation_time_ms", payload.creationTimeMs());
    root.put("contract_address", intent.invocation().contractAddress());
    root.put("tx_hash_hex", null);
    root.put("pipeline_status", null);
    root.put("entrypoint", intent.invocation().entrypoint());
    root.put("transaction_ttl_ms", null);
    root.put("entrypoint_hash_hex", null);
    root.put("transaction_payload_b64", Base64.getEncoder().encodeToString(encodedPayload));
    root.put(
        "signing_message_b64",
        Base64.getEncoder().encodeToString(IrohaHash.prehash(encodedPayload)));
    root.put("operation_receipt", receipt);
    return JsonEncoder.encode(root).getBytes(StandardCharsets.UTF_8);
  }

  private static ContractCallResponse contractCallResponseForTest(
      final TransactionPayload payload,
      final ContractCallDraftIntent intent,
      final FeePaymentIntent feePayment,
      final String contractAlias) {
    final String codeHash = hexBytes(intent.invocation().expectedCodeHash());
    final ContractOperationReceipt receipt =
        contractCallReceiptForTest(
            feePayment,
            contractAlias,
            "router",
            intent.invocation().contractAddress(),
            codeHash,
            "55".repeat(32),
            intent.invocation().entrypoint(),
            feePayment.gasLimit());
    return contractCallResponseForTest(
        payload,
        "router",
        codeHash,
        "55".repeat(32),
        intent.invocation().contractAddress(),
        intent.invocation().entrypoint(),
        receipt);
  }

  private static ContractCallResponse contractCallResponseForTest(
      final TransactionPayload payload,
      final byte[] encodedPayload,
      final ContractCallDraftIntent intent,
      final FeePaymentIntent feePayment) {
    final ContractCallResponse response =
        contractCallResponseForTest(payload, intent, feePayment, null);
    return new ContractCallResponse(
        response.ok(),
        response.submitted(),
        response.dataspace(),
        response.codeHashHex(),
        response.abiHashHex(),
        response.creationTimeMs(),
        response.contractAddress(),
        null,
        null,
        response.entrypoint(),
        null,
        null,
        Base64.getEncoder().encodeToString(encodedPayload),
        Base64.getEncoder().encodeToString(IrohaHash.prehash(encodedPayload)),
        response.operationReceipt());
  }

  /** Changes the last payload field, the absent attachments, to a present empty value. */
  private static byte[] withPresentAttachments(final byte[] encodedPayload) {
    final int end = encodedPayload.length;
    if (encodedPayload[end - 2] != 1 || encodedPayload[end - 1] != 0) {
      throw new IllegalStateException("payload must end with a one-byte absent option");
    }
    final byte[] changed = Arrays.copyOf(encodedPayload, end + 1);
    changed[end - 2] = 2; // field length
    changed[end - 1] = 1; // present
    changed[end] = 0; // empty value
    return changed;
  }

  private static ContractCallResponse contractCallResponseForTest(
      final TransactionPayload payload,
      final String dataspace,
      final String codeHash,
      final String abiHash,
      final String contractAddress,
      final String entrypoint,
      final ContractOperationReceipt receipt) {
    final byte[] encodedPayload = encodeTransactionPayload(payload);
    return new ContractCallResponse(
        true,
        false,
        dataspace,
        codeHash,
        abiHash,
        payload.creationTimeMs(),
        contractAddress,
        null,
        null,
        entrypoint,
        null,
        null,
        Base64.getEncoder().encodeToString(encodedPayload),
        Base64.getEncoder().encodeToString(IrohaHash.prehash(encodedPayload)),
        receipt);
  }

  private static ContractOperationReceipt contractCallReceiptForTest(
      final FeePaymentIntent feePayment,
      final String contractAlias,
      final String dataspace,
      final String contractAddress,
      final String codeHash,
      final String abiHash,
      final String entrypoint,
      final Long gasLimit) {
    return contractCallReceiptForTest(
        feePayment,
        contractAlias,
        "torii",
        dataspace,
        contractAddress,
        codeHash,
        abiHash,
        entrypoint,
        gasLimit,
        null);
  }

  private static ContractOperationReceipt contractCallReceiptForTest(
      final FeePaymentIntent feePayment,
      final String contractAlias,
      final String transport,
      final String dataspace,
      final String contractAddress,
      final String codeHash,
      final String abiHash,
      final String entrypoint,
      final Long gasLimit,
      final Long gasUsed) {
    return contractCallReceiptForTest(
        feePayment,
        contractAlias,
        transport,
        dataspace,
        contractAddress,
        codeHash,
        abiHash,
        entrypoint,
        gasLimit,
        gasUsed,
        CONTRACT_INPUT_PAYLOAD_DIGEST_HEX);
  }

  private static ContractOperationReceipt contractCallReceiptForTest(
      final FeePaymentIntent feePayment,
      final String contractAlias,
      final String transport,
      final String dataspace,
      final String contractAddress,
      final String codeHash,
      final String abiHash,
      final String entrypoint,
      final Long gasLimit,
      final Long gasUsed,
      final String payloadDigestHex) {
    return new ContractOperationReceipt(
        "contract_call",
        "pending_signature",
        transport,
        dataspace,
        contractAlias,
        contractAddress,
        codeHash,
        abiHash,
        null,
        entrypoint,
        null,
        gasLimit,
        gasUsed,
        feePayment,
        payloadDigestHex);
  }

  private static byte[] multisigDraftJson(
      final String multisigAccountId,
      final String proposalId,
      final TransactionPayload payload,
      final FeePaymentIntent feePayment) {
    final byte[] encodedPayload = encodeTransactionPayload(payload);
    final Map<String, Object> root = new LinkedHashMap<>();
    root.put("ok", true);
    root.put("resolved_multisig_account_id", multisigAccountId);
    root.put("submitted", false);
    root.put("proposal_id", proposalId);
    root.put("instructions_hash", proposalId);
    root.put("tx_hash_hex", null);
    root.put("executed_tx_hash_hex", null);
    root.put("creation_time_ms", payload.creationTimeMs());
    root.put("fee_payment", feePayment.toJsonMap());
    root.put("transaction_payload_b64", Base64.getEncoder().encodeToString(encodedPayload));
    root.put(
        "signing_message_b64",
        Base64.getEncoder().encodeToString(IrohaHash.prehash(encodedPayload)));
    return JsonEncoder.encode(root).getBytes(StandardCharsets.UTF_8);
  }

  private static MultisigResponse multisigResponseForTest(
      final String multisigAccountId,
      final String proposalId,
      final TransactionPayload payload,
      final FeePaymentIntent feePayment) {
    final byte[] encodedPayload = encodeTransactionPayload(payload);
    return new MultisigResponse(
        true,
        multisigAccountId,
        false,
        proposalId,
        proposalId,
        null,
        null,
        payload.creationTimeMs(),
        feePayment,
        Base64.getEncoder().encodeToString(encodedPayload),
        Base64.getEncoder().encodeToString(IrohaHash.prehash(encodedPayload)));
  }


  private static byte[] encodeTransactionPayload(final TransactionPayload payload) {
    final Integer discriminant = AccountAddress.detectI105Discriminant(payload.authority());
    if (discriminant == null) {
      throw new IllegalArgumentException("test transaction authority must be canonical I105");
    }
    try {
      return new NoritoJavaCodecAdapter(discriminant).encodeTransaction(payload);
    } catch (final Exception ex) {
      throw new IllegalStateException("Failed to encode test transaction payload", ex);
    }
  }

  private static String hexBytes(final byte[] bytes) {
    final StringBuilder output = new StringBuilder(bytes.length * 2);
    for (final byte value : bytes) {
      output.append(String.format(Locale.ROOT, "%02x", value & 0xff));
    }
    return output.toString();
  }

  private static SignedTransaction transactionWithPayload(final byte fillValue) {
    return transactionWithPayload(
        fillValue, 1_700_000_000_000L + (fillValue & 0xFF), 1L);
  }

  private static SignedTransaction transactionWithPayload(
      final byte fillValue, final long creationTimeMs, final Long gasLimit) {
    final byte[] signature = new byte[64];
    java.util.Arrays.fill(signature, (byte) (fillValue + 1));
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(org.hyperledger.iroha.android.model.FeePaymentIntent.authority(java.util.Collections.emptyList(), gasLimit))
            .setNetworkId(TestNetworkIds.fromSeed(fillValue & 0xffL))
            .setAuthority(TestAccountIds.ed25519Authority(0x26))
            .setCreationTimeMs(creationTimeMs)
            .setInstructionBytes(new byte[] {fillValue, (byte) (fillValue + 1)})
            .setTimeToLiveMs(5_000L)
            .setNonce(fillValue & 0xFF)
            .setMetadata(Map.of("note", "txn-" + fillValue))
            .build();
    final NoritoJavaCodecAdapter codec = new NoritoJavaCodecAdapter(org.hyperledger.iroha.android.address.AccountAddress.DEFAULT_I105_DISCRIMINANT);
    final byte[] encodedPayload;
    try {
      encodedPayload = codec.encodeTransaction(payload);
    } catch (final Exception ex) {
      throw new IllegalStateException("Failed to encode transaction payload", ex);
    }
    return new SignedTransaction(
        encodedPayload,
        signature,
        TestAccountIds.ed25519Witness(0x26),
        codec.schemaName(),
        "alias-" + aliasCounter++);
  }

  private static byte[] statusPayload(final String hash, final String kind) {
    final boolean applied = "Applied".equals(kind);
    final String json =
        "{\"hash\":\""
            + hash
            + "\",\"status\":{\"kind\":\""
            + kind
            + "\""
            + (applied ? ",\"block_height\":7" : "")
            + "},\"scope\":\"global\",\"resolved_from\":\""
            + (applied ? "state" : "cache")
            + "\"}";
    return json.getBytes(StandardCharsets.UTF_8);
  }

}
