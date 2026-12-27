package org.hyperledger.iroha.android.client;

import java.math.BigInteger;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Queue;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import org.hyperledger.iroha.android.client.transport.TransportRequest;
import org.hyperledger.iroha.android.client.transport.TransportResponse;
import org.hyperledger.iroha.android.numeric.NumericV1;
import org.hyperledger.iroha.android.subscriptions.SubscriptionActionRequest;
import org.hyperledger.iroha.android.subscriptions.SubscriptionActionResponse;
import org.hyperledger.iroha.android.subscriptions.SubscriptionCreateRequest;
import org.hyperledger.iroha.android.subscriptions.SubscriptionCreateResponse;
import org.hyperledger.iroha.android.subscriptions.SubscriptionJsonParser;
import org.hyperledger.iroha.android.subscriptions.SubscriptionPlanCreateRequest;
import org.hyperledger.iroha.android.subscriptions.SubscriptionPlanCreateResponse;
import org.hyperledger.iroha.android.subscriptions.SubscriptionToriiException;
import org.hyperledger.iroha.android.subscriptions.SubscriptionUsageRequest;
import org.hyperledger.iroha.sdk.subscriptions.SubscriptionRecord;

public final class SubscriptionToriiClientTests {

  private SubscriptionToriiClientTests() {}

  private static void assertServerSideSigningRemoved(
      final String endpoint, final Runnable action) {
    try {
      action.run();
    } catch (final CompletionException expected) {
      assert expected.getCause() instanceof SubscriptionToriiException
          : "expected SubscriptionToriiException cause";
      assert expected.getCause().getMessage().contains(endpoint) : "missing endpoint in error message";
      assert expected.getCause().getMessage().contains("locally signed transaction")
          : "missing remediation in error message";
      return;
    }
    throw new AssertionError("Expected " + endpoint + " to reject server-side signing");
  }

  public static void main(final String[] args) {
    responseNumbersRejectUnsignedAndOverflowValues();
    responseIdentifiersRejectNonStringValues();
    responseTransactionHashesRequireIrohaHashOfMarker();
    createPlanBuildsBody();
    createPlanRejectsInsecureTransportForPrivateKeyBody();
    planJsonBuilderParses();
    createSubscriptionBuildsBody();
    getSubscriptionHandlesNotFound();
    getSubscriptionParsesResponse();
    subscriptionActionsAndUsagePostBodies();
    usageRequestUsesCanonicalQuantityBoundary();
    propagatesNon2xxResponses();
    configBuildsSubscriptionToriiClient();
    configBuildsSubscriptionToriiClientDefault();
    transportBuildsSubscriptionToriiClient();
    System.out.println("[IrohaAndroid] SubscriptionToriiClientTests passed.");
  }

  private static void responseNumbersRejectUnsignedAndOverflowValues() {
    for (final String total : new String[] {"-1", "9223372036854775808"}) {
      expectInvalidResponse(
          () ->
              SubscriptionJsonParser.parseSubscriptionCreateResponse(
                  ("{"
                          + "\"ok\":true,"
                          + "\"subscription_id\":\"sub-1$subscriptions\","
                          + "\"billing_trigger_id\":\"sub-1$subscriptions#billing\","
                          + "\"usage_trigger_id\":null,"
                          + "\"first_charge_ms\":"
                          + total
                          + ",\"tx_hash_hex\":\"00\"}")
                      .getBytes(StandardCharsets.UTF_8)),
          "invalid first-charge timestamp must be rejected");
    }
  }

  private static void responseIdentifiersRejectNonStringValues() {
    expectInvalidResponse(
        () ->
            SubscriptionJsonParser.parsePlanCreateResponse(
                "{\"ok\":true,\"plan_id\":7,\"tx_hash_hex\":\"00\"}"
                    .getBytes(StandardCharsets.UTF_8)),
        "numeric plan identifier must be rejected");
    expectInvalidResponse(
        () ->
            SubscriptionJsonParser.parseActionResponse(
                "{\"ok\":true,\"subscription_id\":false,\"tx_hash_hex\":\"00\"}"
                    .getBytes(StandardCharsets.UTF_8)),
        "boolean subscription identifier must be rejected");
  }

  private static void responseTransactionHashesRequireIrohaHashOfMarker() {
    final String canonical = "ab".repeat(32);
    assert canonical.equals(
        SubscriptionJsonParser.parsePlanCreateResponse(
                ("{\"ok\":true,\"plan_id\":\"plan-1\",\"tx_hash_hex\":\""
                        + canonical
                        + "\"}")
                    .getBytes(StandardCharsets.UTF_8))
            .txHashHex());
    assert canonical.equals(
        SubscriptionJsonParser.parseSubscriptionCreateResponse(
                ("{\"ok\":true,\"subscription_id\":\"sub-1\","
                        + "\"billing_trigger_id\":\"bill-1\",\"usage_trigger_id\":null,"
                        + "\"first_charge_ms\":1,\"tx_hash_hex\":\""
                        + canonical
                        + "\"}")
                    .getBytes(StandardCharsets.UTF_8))
            .txHashHex());
    assert canonical.equals(
        SubscriptionJsonParser.parseActionResponse(
                ("{\"ok\":true,\"subscription_id\":\"sub-1\",\"tx_hash_hex\":\""
                        + canonical
                        + "\"}")
                    .getBytes(StandardCharsets.UTF_8))
            .txHashHex());
    expectInvalidResponse(
        () ->
            SubscriptionJsonParser.parsePlanCreateResponse(
                ("{\"ok\":true,\"plan_id\":\"plan-1\",\"tx_hash_hex\":\""
                        + "aa".repeat(32)
                        + "\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "even-marker plan transaction hash must be rejected");
    expectInvalidResponse(
        () ->
            SubscriptionJsonParser.parseActionResponse(
                ("{\"ok\":true,\"subscription_id\":\"sub-1\",\"tx_hash_hex\":\""
                        + "aa".repeat(32)
                        + "\"}")
                    .getBytes(StandardCharsets.UTF_8)),
        "even-marker action transaction hash must be rejected");
  }

  private static void expectInvalidResponse(final Runnable action, final String message) {
    try {
      action.run();
    } catch (final IllegalStateException expected) {
      return;
    }
    throw new AssertionError(message);
  }

  private static void createPlanBuildsBody() {
    final SubscriptionToriiClient client =
        SubscriptionToriiClient.builder()
            .executor(new RecordingExecutor())
            .baseUri(URI.create("https://example.com"))
            .build();
    final Map<String, Object> plan = new LinkedHashMap<>();
    plan.put("kind", "fixed");
    plan.put("price", "120");
    plan.put("period", "month");
    assertServerSideSigningRemoved(
        "/v1/subscriptions/plans",
        () ->
            client
                .createSubscriptionPlan(
                    SubscriptionPlanCreateRequest.builder()
                        .authority("soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8")
                        .planId("aws_compute#commerce")
                        .plan(plan)
                        .build())
                .join());
  }

  private static void createPlanRejectsInsecureTransportForPrivateKeyBody() {
    final SubscriptionToriiClient client =
        SubscriptionToriiClient.builder()
            .executor(new RecordingExecutor())
            .baseUri(URI.create("http://example.com"))
            .build();
    final Map<String, Object> plan = new LinkedHashMap<>();
    plan.put("kind", "fixed");
    assertServerSideSigningRemoved(
        "/v1/subscriptions/plans",
        () ->
            client
                .createSubscriptionPlan(
                    SubscriptionPlanCreateRequest.builder()
                        .authority("soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8")
                        .planId("aws_compute#commerce")
                        .plan(plan)
                        .build())
                .join());
  }

  private static void planJsonBuilderParses() {
    final SubscriptionPlanCreateRequest request =
        SubscriptionPlanCreateRequest.builder()
            .authority("soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8")
            .planId("aws_compute#commerce")
            .planJson("{\"kind\":\"fixed\",\"bill_for\":{\"value\":null}}")
            .build();
    final Map<String, Object> plan = request.plan();
    assert plan.get("kind").equals("fixed") : "plan json parse failed";
    assert plan.get("bill_for") instanceof Map : "bill_for missing";
    @SuppressWarnings("unchecked")
    final Map<String, Object> billFor = (Map<String, Object>) plan.get("bill_for");
    assert billFor.containsKey("value") : "bill_for value missing";
    assert billFor.get("value") == null : "bill_for value should be null";
  }

  private static void createSubscriptionBuildsBody() {
    final SubscriptionToriiClient client =
        SubscriptionToriiClient.builder()
            .executor(new RecordingExecutor())
            .baseUri(URI.create("https://example.com"))
            .build();
    assertServerSideSigningRemoved(
        "/v1/subscriptions",
        () ->
            client
                .createSubscription(
                    SubscriptionCreateRequest.builder()
                        .authority("soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
                        .subscriptionId("sub-1$subscriptions")
                        .planId("aws_compute#commerce")
                        .billingTriggerId("sub-1$subscriptions#billing")
                        .usageTriggerId("sub-1$subscriptions#usage")
                        .firstChargeMs(1_700_000_000_000L)
                        .grantUsageToProvider(true)
                        .build())
                .join());
  }

  private static void getSubscriptionHandlesNotFound() {
    final RecordingExecutor executor = new RecordingExecutor();
    executor.enqueue(404, "{}");
    final SubscriptionToriiClient client =
        SubscriptionToriiClient.builder()
            .executor(executor)
            .baseUri(URI.create("https://example.com"))
            .build();
    final SubscriptionRecord record =
        client.getSubscription("sub-1$subscriptions").join();
    assert record == null : "expected null for 404";
    assert "GET".equals(executor.lastRequest.method()) : "expected GET";
    final String rawPath = executor.lastRequest.uri().getRawPath();
    assert rawPath.contains("sub-1%24subscriptions") : "subscription id not encoded";
  }

  private static void getSubscriptionParsesResponse() {
    final RecordingExecutor executor = new RecordingExecutor();
    executor.enqueue(
        200,
        """
        {
          "subscription_id": "sub-1$subscriptions",
          "subscription": { "status": "active" },
          "invoice": null,
          "plan": { "kind": "fixed" }
        }
        """);
    final SubscriptionToriiClient client =
        SubscriptionToriiClient.builder()
            .executor(executor)
            .baseUri(URI.create("https://example.com"))
            .build();
    final SubscriptionRecord record =
        client.getSubscription("sub-1$subscriptions").join();
    assert record != null : "expected record";
    assert "sub-1$subscriptions".equals(record.subscriptionId) : "subscription id mismatch";
    assert record.getPlan() != null : "plan missing";
  }

  private static void subscriptionActionsAndUsagePostBodies() {
    final SubscriptionToriiClient client =
        SubscriptionToriiClient.builder()
            .executor(new RecordingExecutor())
            .baseUri(URI.create("https://example.com"))
            .build();
    final String subscriptionId = "sub-1$subscriptions";
    final SubscriptionActionRequest baseRequest =
        SubscriptionActionRequest.builder()
            .authority("soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
            .build();
    final SubscriptionActionRequest chargeRequest =
        SubscriptionActionRequest.builder()
            .authority("soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
            .chargeAtMs(1_700_000_000_000L)
            .build();
    assertServerSideSigningRemoved(
        "/v1/subscriptions/{subscription_id}/pause",
        () -> client.pauseSubscription(subscriptionId, baseRequest).join());
    assertServerSideSigningRemoved(
        "/v1/subscriptions/{subscription_id}/resume",
        () -> client.resumeSubscription(subscriptionId, chargeRequest).join());
    assertServerSideSigningRemoved(
        "/v1/subscriptions/{subscription_id}/cancel",
        () -> client.cancelSubscription(subscriptionId, baseRequest).join());
    assertServerSideSigningRemoved(
        "/v1/subscriptions/{subscription_id}/keep",
        () -> client.keepSubscription(subscriptionId, baseRequest).join());
    assertServerSideSigningRemoved(
        "/v1/subscriptions/{subscription_id}/charge-now",
        () -> client.chargeSubscriptionNow(subscriptionId, chargeRequest).join());
    assertServerSideSigningRemoved(
        "/v1/subscriptions/{subscription_id}/usage",
        () ->
            client
                .recordSubscriptionUsage(
                    subscriptionId,
                    SubscriptionUsageRequest.builder()
                        .authority("soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
                        .unitKey("compute_ms")
                        .delta(NumericV1.QuantityValue.parseCanonical("3600000"))
                        .usageTriggerId("sub-1$subscriptions#usage")
                        .build())
                .join());
  }

  private static void usageRequestUsesCanonicalQuantityBoundary() {
    final String[] canonicalValues = {
      "0", "12.5", NumericV1.INT_MAX.toString(), "0." + repeat("0", 27) + "1"
    };
    for (final String canonical : canonicalValues) {
      final NumericV1.QuantityValue quantity = NumericV1.decodeQuantityJson(canonical);
      final SubscriptionUsageRequest request =
          SubscriptionUsageRequest.builder()
              .authority("alice")
              .unitKey("compute_ms")
              .delta(quantity)
              .build();
      assert quantity.equals(request.delta()) : "delta should retain its nominal Quantity type";
      assert canonical.equals(request.toJsonMap().get("delta"))
          : "delta should use canonical Quantity JSON";
    }

    final String[] invalidValues = {
      "+1",
      "01",
      "00",
      "00.1",
      "1.0",
      "1.20",
      "0.0",
      "-0",
      "-1",
      NumericV1.INT_MAX.add(BigInteger.ONE).toString(),
      "0." + repeat("0", 28) + "1"
    };
    for (final String invalid : invalidValues) {
      try {
        NumericV1.decodeQuantityJson(invalid);
        throw new AssertionError("expected non-canonical delta to throw: " + invalid);
      } catch (final NumericV1.NumericException expected) {
        // expected
      }
    }

    try {
      NumericV1.decodeQuantityJsonValue(Long.valueOf(1));
      throw new AssertionError("expected numeric JSON delta to throw");
    } catch (final NumericV1.NumericException expected) {
      // expected
    }
  }

  private static void propagatesNon2xxResponses() {
    final RecordingExecutor executor = new RecordingExecutor();
    executor.enqueue(500, "{\"error\":\"boom\"}");
    final RecordingObserver observer = new RecordingObserver();
    final SubscriptionToriiClient client =
        SubscriptionToriiClient.builder()
            .executor(executor)
            .baseUri(URI.create("https://example.com"))
            .addObserver(observer)
            .build();
    try {
      client.getSubscription("sub-1$subscriptions").join();
    } catch (final java.util.concurrent.CompletionException ex) {
      assert ex.getCause() instanceof SubscriptionToriiException
          : "expected SubscriptionToriiException";
      assert observer.requestCount == 1 : "observer should see request";
      assert observer.responseCount == 0 : "observer should not see response";
      assert observer.failureCount == 1 : "observer should see failure";
      return;
    }
    throw new AssertionError("expected non-2xx response to throw");
  }

  private static void configBuildsSubscriptionToriiClient() {
    final RecordingExecutor executor = new RecordingExecutor();
    executor.enqueue(
        200,
        "{\"subscription_id\":\"sub-1$subscriptions\",\"subscription\":{},\"invoice\":null,\"plan\":null}");
    final RecordingObserver observer = new RecordingObserver();
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://example.com"))
            .putDefaultHeader("Authorization", "Bearer token")
            .addObserver(observer)
            .build();
    final SubscriptionToriiClient client = config.toSubscriptionToriiClient(executor);
    client.getSubscription("sub-1$subscriptions").join();
    assert executor.lastRequest.uri().toString().endsWith("/v1/subscriptions/sub-1%24subscriptions")
        : "expected subscription endpoint";
    assert "Bearer token".equals(firstHeader(executor.lastRequest, "Authorization"))
        : "config headers missing";
    assert observer.requestCount == 1 : "observer should see request";
    assert observer.responseCount == 1 : "observer should see response";
    assert observer.failureCount == 0 : "observer should not see failure";
  }

  private static void transportBuildsSubscriptionToriiClient() {
    final RecordingExecutor executor = new RecordingExecutor();
    executor.enqueue(
        200,
        "{\"subscription_id\":\"sub-1$subscriptions\",\"subscription\":{},\"invoice\":null,\"plan\":null}");
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://example.com"))
            .build();
    final HttpClientTransport transport = HttpClientTransport.withExecutor(executor, config);
    transport.subscriptionToriiClient().getSubscription("sub-1$subscriptions").join();
    assert executor.lastRequest != null : "transport client should use executor";
  }

  private static void configBuildsSubscriptionToriiClientDefault() {
    final ClientConfig config =
        ClientConfig.builder()
            .setBaseUri(URI.create("https://example.com"))
            .build();
    final SubscriptionToriiClient client = config.toSubscriptionToriiClient();
    assert client != null : "default subscription client should not be null";
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> parseBody(final String body) {
    final Object parsed = JsonParser.parse(body);
    if (!(parsed instanceof Map)) {
      throw new IllegalStateException("expected JSON object");
    }
    return (Map<String, Object>) parsed;
  }

  private static String firstHeader(final TransportRequest request, final String name) {
    for (final var entry : request.headers().entrySet()) {
      if (entry.getKey().equalsIgnoreCase(name)) {
        final List<String> values = entry.getValue();
        if (!values.isEmpty()) {
          return values.get(0);
        }
      }
    }
    return "";
  }

  private static String repeat(final String value, final int count) {
    final StringBuilder repeated = new StringBuilder(value.length() * count);
    for (int i = 0; i < count; i++) {
      repeated.append(value);
    }
    return repeated.toString();
  }

  private static final class RecordingExecutor implements HttpTransportExecutor {
    private final Queue<TransportResponse> responses = new ArrayDeque<>();
    private final Map<String, String> bodiesByPath = new LinkedHashMap<>();
    private TransportRequest lastRequest;
    private String lastBody = "";

    private void enqueue(final int status, final String body) {
      responses.add(
          new TransportResponse(
              status, body.getBytes(StandardCharsets.UTF_8), "", java.util.Map.of(),
              null,
              false));
    }

    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      lastRequest = request;
      lastBody = new String(request.body(), StandardCharsets.UTF_8);
      bodiesByPath.put(request.uri().getRawPath(), lastBody);
      final TransportResponse response = responses.poll();
      if (response == null) {
        throw new IllegalStateException("Missing stub response");
      }
      return CompletableFuture.completedFuture(response);
    }

    private String bodyFor(final String path) {
      final String body = bodiesByPath.get(path);
      if (body == null) {
        throw new IllegalStateException("Missing body for path " + path);
      }
      return body;
    }
  }

  private static final class RecordingObserver implements ClientObserver {
    private int requestCount;
    private int responseCount;
    private int failureCount;

    @Override
    public void onRequest(final TransportRequest request) {
      requestCount++;
    }

    @Override
    public void onResponse(final TransportRequest request, final ClientResponse response) {
      responseCount++;
    }

    @Override
    public void onFailure(final TransportRequest request, final Throwable error) {
      failureCount++;
    }
  }
}
