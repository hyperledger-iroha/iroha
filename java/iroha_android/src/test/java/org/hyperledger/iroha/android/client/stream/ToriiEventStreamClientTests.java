package org.hyperledger.iroha.android.client.stream;

import com.sun.net.httpserver.Headers;
import com.sun.net.httpserver.HttpExchange;
import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.io.OutputStream;
import java.math.BigInteger;
import java.net.InetSocketAddress;
import java.net.URI;
import java.net.URLDecoder;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import org.hyperledger.iroha.android.client.CanonicalRequestSigner;
import org.hyperledger.iroha.android.client.ClientObserver;
import org.hyperledger.iroha.android.client.ClientResponse;
import org.hyperledger.iroha.android.client.LocalSigningContext;
import org.hyperledger.iroha.android.client.ToriiCanonicalRequestAuth;
import org.hyperledger.iroha.android.client.transport.UrlConnectionTransportExecutor;
import org.hyperledger.iroha.android.client.transport.TransportExecutor;
import org.hyperledger.iroha.android.client.transport.TransportRequest;
import org.hyperledger.iroha.android.client.transport.TransportResponse;
import org.hyperledger.iroha.android.model.NetworkId;
import org.hyperledger.iroha.android.testing.TestNetworkIds;

/** Smoke tests for {@link ToriiEventStreamClient}. */
public final class ToriiEventStreamClientTests {

  private ToriiEventStreamClientTests() {}

  public static void main(final String[] args) throws Exception {
    sseCanonicalSigningBindsTheExactFinalUri();
    contractSseRemainsAnonymousWithoutSigningConfiguration();
    sseRejectsPrecomputedOrPartialCanonicalHeadersBeforeDispatch();
    sseStreamDeliversEvents();
    sseStreamEmitsRetryHints();
    sseStreamStopsAfterClose();
    closingBeforeResponseDoesNotEmitError();
    unwrapsCompletionExceptionFailures();
    observersReceiveLifecycleCallbacks();
    sseRejectsInsecureAuthorizationHeader();
    sseRequestPropagatesTimeout();
    sseRejectsCaseVariantAndRepeatedLastEventIdBeforeCanonicalDispatch();
    ssePreservesLastEventIdForReplayCapableCustomStreams();
    sseInsertsOptionQueryBeforeUriFragment();
    terminalStreamErrorIsStrictlyTyped();
    listenerProjectionPropagatesUnwrappedTypedTerminalFailure();
    malformedTerminalStreamErrorsFailClosed();
    sseRejectsLabelsOutsideVerifierRegistryBeforeRequest();
    sseRejectsMalformedVerifyingKeyEventNamesBeforeRequest();
    sseRejectsMalformedProofEventHashesBeforeRequest();
    sseRejectsPathQueryEventFiltersBeforeRequest();
    sseCanonicalizesVerifyingKeyNameFiltersBeforeRequest();
    sseCanonicalizesProofHashFiltersBeforeRequest();
    System.out.println("[IrohaAndroid] Torii SSE client tests passed.");
  }

  private static void sseCanonicalSigningBindsTheExactFinalUri() throws Exception {
    final TransportRequest[] recorded = new TransportRequest[1];
    final AtomicReference<byte[]> signedMessage = new AtomicReference<>();
    final NetworkId networkId = TestNetworkIds.canonical();
    final long timestampMs = 1_700_000_000_000L;
    final String nonce = "contract-stream-1";
    final ToriiCanonicalRequestAuth canonicalAuth =
        new ToriiCanonicalRequestAuth(
            "alice@universal",
            message -> {
              signedMessage.set(message.clone());
              return new byte[] {1, 2, 3};
            },
            Long.valueOf(timestampMs),
            nonce,
            org.hyperledger.iroha.android.testing.TestEd25519Keys.publicKey(0x01));
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("https://example.com/api"))
            .setTransportExecutor(
                request -> {
                  recorded[0] = request;
                  return okSseResponse();
                })
            .canonicalRequestAuth(new LocalSigningContext(networkId), canonicalAuth)
            .build();
    final ToriiEventStreamOptions options =
        ToriiEventStreamOptions.builder()
            .putQueryParameter("kind", "applied")
            .putQueryParameter("cursor", "opaque cursor")
            .build();

    client
        .openSseStream("/v1/contracts/events/sse?z=last", options, event -> {})
        .completion()
        .get(1, TimeUnit.SECONDS);

    if (recorded[0] == null) {
      throw new AssertionError("expected signed contract stream request");
    }
    assertEquals(
        "https://example.com/api/v1/contracts/events/sse?z=last&kind=applied&cursor=opaque+cursor",
        recorded[0].uri().toString(),
        "signed stream URI mismatch");
    assertEquals(
        Collections.singletonList("alice@universal"),
        recorded[0].headers().get(CanonicalRequestSigner.HEADER_ACCOUNT),
        "canonical account header mismatch");
    assertEquals(
        Collections.singletonList(Long.toString(timestampMs)),
        recorded[0].headers().get(CanonicalRequestSigner.HEADER_TIMESTAMP_MS),
        "canonical timestamp header mismatch");
    assertEquals(
        Collections.singletonList(nonce),
        recorded[0].headers().get(CanonicalRequestSigner.HEADER_NONCE),
        "canonical nonce header mismatch");
    assertEquals(
        Collections.singletonList("AQID"),
        recorded[0].headers().get(CanonicalRequestSigner.HEADER_SIGNATURE),
        "canonical signature header mismatch");
    final byte[] expectedMessage =
        CanonicalRequestSigner.canonicalRequestSignatureMessage(
            networkId, "GET", recorded[0].uri(), null, timestampMs, nonce);
    if (!Arrays.equals(expectedMessage, signedMessage.get())) {
      throw new AssertionError("canonical signature did not bind the exact final stream URI");
    }
  }

  private static void contractSseRemainsAnonymousWithoutSigningConfiguration()
      throws Exception {
    final TransportRequest[] recorded = new TransportRequest[1];
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("https://example.com"))
            .setTransportExecutor(
                request -> {
                  recorded[0] = request;
                  return okSseResponse();
                })
            .build();

    client
        .openSseStream(
            "/v1/contracts/events/sse", ToriiEventStreamOptions.defaultOptions(), event -> {})
        .completion()
        .get(1, TimeUnit.SECONDS);

    if (recorded[0] == null) {
      throw new AssertionError("expected anonymous contract stream request");
    }
    for (final String header :
        Arrays.asList(
            CanonicalRequestSigner.HEADER_ACCOUNT,
            CanonicalRequestSigner.HEADER_SIGNATURE,
            CanonicalRequestSigner.HEADER_TIMESTAMP_MS,
            CanonicalRequestSigner.HEADER_NONCE)) {
      if (recorded[0].headers().containsKey(header)) {
        throw new AssertionError("anonymous stream emitted canonical header " + header);
      }
    }
  }

  private static void sseRejectsPrecomputedOrPartialCanonicalHeadersBeforeDispatch() {
    final int[] dispatches = new int[1];
    final TransportExecutor executor =
        request -> {
          dispatches[0]++;
          return okSseResponse();
        };
    final ToriiEventStreamClient defaultHeaderClient =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("https://example.com"))
            .setTransportExecutor(executor)
            .putDefaultHeader("x-iroha-signature", "precomputed")
            .build();
    final ToriiEventStreamClient optionHeaderClient =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("https://example.com"))
            .setTransportExecutor(executor)
            .build();

    assertCanonicalHeaderRejected(
        defaultHeaderClient, ToriiEventStreamOptions.defaultOptions());
    assertCanonicalHeaderRejected(
        optionHeaderClient,
        ToriiEventStreamOptions.builder()
            .putHeader("X-IROHA-ACCOUNT", "alice@universal")
            .build());
    assertEquals(0, dispatches[0], "canonical header rejection must precede dispatch");
  }

  private static void assertCanonicalHeaderRejected(
      final ToriiEventStreamClient client, final ToriiEventStreamOptions options) {
    try {
      client.openSseStream("/v1/contracts/events/sse", options, event -> {});
    } catch (final IllegalArgumentException expected) {
      if (!expected.getMessage().contains("canonicalRequestAuth")) {
        throw new AssertionError("unexpected canonical header rejection", expected);
      }
      return;
    }
    throw new AssertionError("expected precomputed canonical header rejection");
  }

  private static void sseStreamDeliversEvents() throws Exception {
    try (SseServer server =
        SseServer.start(
            emitter -> {
              emitter.send("event: block\nid: abc123\ndata: line-1\ndata: line-2\n\n");
              Thread.sleep(25);
              emitter.send("data: keepalive\n\n");
            })) {
      final RecordingListener listener = new RecordingListener(2);
      final ToriiEventStreamClient client =
          ToriiEventStreamClient.builder()
              .setBaseUri(server.baseUri())
              .setTransportExecutor(new UrlConnectionTransportExecutor())
              .build();
      final ToriiEventStream stream =
          client.openSseStream("/v1/events/sse", ToriiEventStreamOptions.defaultOptions(), listener);
      if (!listener.await(2, TimeUnit.SECONDS)) {
        throw new AssertionError("did not receive expected events");
      }
      stream.completion().get(1, TimeUnit.SECONDS);
      assertEquals(2, listener.events.size(), "expected two events");
      final ServerSentEvent first = listener.events.get(0);
      assertEquals("block", first.event(), "unexpected event name");
      assertEquals("abc123", first.id(), "unexpected event id");
      assertEquals("line-1\nline-2", first.data(), "unexpected event data");
      final ServerSentEvent second = listener.events.get(1);
      assertEquals("message", second.event(), "default event name should be message");
      assertEquals("keepalive", second.data(), "second event payload mismatch");
    }
  }

  private static void sseStreamEmitsRetryHints() throws Exception {
    try (SseServer server =
        SseServer.start(
            emitter -> {
              emitter.send("retry: 2500\n\n");
              emitter.send("data: done\n\n");
            })) {
      final RecordingListener listener = new RecordingListener(1);
      final ToriiEventStreamClient client =
          ToriiEventStreamClient.builder()
              .setBaseUri(server.baseUri())
              .setTransportExecutor(new UrlConnectionTransportExecutor())
              .build();
      final ToriiEventStream stream =
          client.openSseStream("/v1/events/sse", ToriiEventStreamOptions.defaultOptions(), listener);
      if (!listener.await(2, TimeUnit.SECONDS)) {
        throw new AssertionError("retry test did not receive events");
      }
      stream.completion().get(1, TimeUnit.SECONDS);
      assertEquals(1, listener.retryHints.size(), "expected a retry hint");
      assertEquals(
          Duration.ofMillis(2500), listener.retryHints.get(0), "retry hint duration mismatch");
    }
  }

  private static void sseStreamStopsAfterClose() throws Exception {
    try (SseServer server =
        SseServer.start(
            emitter -> {
              for (int i = 0; i < 5; i++) {
                emitter.send("data: chunk-" + i + "\n\n");
                Thread.sleep(10);
              }
            })) {
      final RecordingListener listener = new RecordingListener(1);
      final ToriiEventStreamClient client =
          ToriiEventStreamClient.builder()
              .setBaseUri(server.baseUri())
              .setTransportExecutor(new UrlConnectionTransportExecutor())
              .build();
      final ToriiEventStream stream =
          client.openSseStream("/v1/events/sse", ToriiEventStreamOptions.defaultOptions(), listener);
      if (!listener.await(2, TimeUnit.SECONDS)) {
        throw new AssertionError("close test did not receive initial event");
      }
      stream.close();
      stream.completion().get(1, TimeUnit.SECONDS);
      if (!listener.errors.isEmpty()) {
        throw new AssertionError("expected no errors when closing stream");
      }
    }
  }

  private static void closingBeforeResponseDoesNotEmitError() throws Exception {
    final CompletableFuture<TransportResponse> pending = new CompletableFuture<>();
    final RecordingObserver observer = new RecordingObserver();
    final TransportExecutor executor = request -> pending;
    final RecordingListener listener = new RecordingListener(0);
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .addObserver(observer)
            .build();
    final ToriiEventStream stream =
        client.openSseStream("/v1/events/sse", ToriiEventStreamOptions.defaultOptions(), listener);
    stream.close();
    stream.completion().get(1, TimeUnit.SECONDS);
    if (!pending.isCancelled()) {
      throw new AssertionError("expected pending SSE request to be cancelled");
    }
    if (!listener.errors.isEmpty()) {
      throw new AssertionError("unexpected errors after closing SSE stream");
    }
    if (observer.failureCount != 0) {
      throw new AssertionError("observer should not record failures after cancel");
    }
  }

  private static void unwrapsCompletionExceptionFailures() throws Exception {
    final IOException boom = new IOException("boom");
    final CompletableFuture<TransportResponse> failed = new CompletableFuture<>();
    failed.completeExceptionally(new java.util.concurrent.CompletionException(boom));
    final RecordingObserver observer = new RecordingObserver();
    final TransportExecutor executor = request -> failed;
    final RecordingListener listener = new RecordingListener(0);
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .addObserver(observer)
            .build();
    final ToriiEventStream stream =
        client.openSseStream("/v1/events/sse", ToriiEventStreamOptions.defaultOptions(), listener);
    try {
      stream.completion().get(1, TimeUnit.SECONDS);
    } catch (Exception ignored) {
      // Completion is expected to fail.
    }
    if (listener.errors.size() != 1 || listener.errors.get(0) != boom) {
      throw new AssertionError("expected unwrapped error for listener");
    }
    if (observer.failureCount != 1 || observer.lastFailure.orElse(null) != boom) {
      throw new AssertionError("expected unwrapped error for observer");
    }
  }

  private static void observersReceiveLifecycleCallbacks() throws Exception {
    final RecordingObserver observer = new RecordingObserver();
    final TransportExecutor executor =
        request -> {
          final TransportResponse response =
              TransportResponse.builder()
                  .setStatusCode(200)
                  .setBody("data: ok\n\n".getBytes(StandardCharsets.UTF_8))
                  .setMessage("OK")
                  .addHeader("Content-Type", "text/event-stream")
                  .build();
          return CompletableFuture.completedFuture(response);
        };

    final RecordingListener listener = new RecordingListener(1);
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .putDefaultHeader("X-Test", "true")
            .addObserver(observer)
            .build();
    final ToriiEventStream stream =
        client.openSseStream(
            "/v1/events/sse?kind=blocks", ToriiEventStreamOptions.defaultOptions(), listener);
    stream.completion().get(1, TimeUnit.SECONDS);

    if (observer.requestCount != 1 || observer.responseCount != 1 || observer.failureCount != 0) {
      throw new AssertionError("observer counts mismatch: " + observer);
    }
    final TransportRequest recorded =
        observer.lastRequest.orElseThrow(() -> new AssertionError("missing observed request"));
    final List<String> acceptHeader = recorded.headers().get("Accept");
    if (acceptHeader == null || !acceptHeader.contains("text/event-stream")) {
      throw new AssertionError("missing Accept: text/event-stream header");
    }
    final List<String> customHeader = recorded.headers().get("X-Test");
    if (customHeader == null || !customHeader.contains("true")) {
      throw new AssertionError("default headers not propagated to request");
    }
    if (!recorded.uri().toString().equals("http://example.com/base/v1/events/sse?kind=blocks")) {
      throw new AssertionError("unexpected SSE target URI: " + recorded.uri());
    }
    if (listener.events.isEmpty() || !"ok".equals(listener.events.get(0).data())) {
      throw new AssertionError("expected SSE payload to be parsed");
    }
  }

  private static void sseRejectsInsecureAuthorizationHeader() {
    final TransportExecutor executor =
        request ->
            CompletableFuture.completedFuture(
                TransportResponse.builder().setStatusCode(200).setBody(new byte[0]).build());
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .putDefaultHeader("Authorization", "Bearer token")
            .build();
    try {
      client.openSseStream("/v1/events/sse", ToriiEventStreamOptions.defaultOptions(), event -> {});
    } catch (final IllegalArgumentException expected) {
      assert expected.getMessage().contains("refuses insecure transport")
          : "expected insecure transport rejection";
      return;
    }
    throw new AssertionError("Expected insecure credentialed SSE request to be rejected");
  }

  private static void sseRequestPropagatesTimeout() throws Exception {
    final RecordingObserver observer = new RecordingObserver();
    final TransportExecutor executor =
        request -> {
          final TransportResponse response =
              TransportResponse.builder()
                  .setStatusCode(200)
                  .setBody("data: ok\n\n".getBytes(StandardCharsets.UTF_8))
                  .setMessage("OK")
                  .addHeader("Content-Type", "text/event-stream")
                  .build();
          return CompletableFuture.completedFuture(response);
        };

    final RecordingListener listener = new RecordingListener(1);
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .addObserver(observer)
            .build();
    final Duration timeout = Duration.ofSeconds(5);
    final ToriiEventStreamOptions options =
        ToriiEventStreamOptions.builder().setTimeout(timeout).build();
    final ToriiEventStream stream = client.openSseStream("/v1/events/sse", options, listener);
    stream.completion().get(1, TimeUnit.SECONDS);

    final TransportRequest recorded =
        observer.lastRequest.orElseThrow(() -> new AssertionError("missing observed request"));
    assertEquals(timeout, recorded.timeout(), "timeout should propagate to request");
  }

  private static void sseRejectsCaseVariantAndRepeatedLastEventIdBeforeCanonicalDispatch() {
    final java.util.concurrent.atomic.AtomicInteger dispatches =
        new java.util.concurrent.atomic.AtomicInteger();
    final TransportExecutor executor =
        request -> {
          dispatches.incrementAndGet();
          return okSseResponse();
        };

    for (final String path :
        List.of("/v1/events/sse", "/v1/contracts/events/sse?kind=applied")) {
      final ToriiEventStreamClient client =
          ToriiEventStreamClient.builder()
              .setBaseUri(URI.create("http://example.com/base"))
              .setTransportExecutor(executor)
              .putDefaultHeader("Last-Event-ID", "first")
              .build();
      final ToriiEventStreamOptions options =
          ToriiEventStreamOptions.builder()
              .headers(
                  new java.util.LinkedHashMap<>(
                      Map.of("lAsT-eVeNt-Id", "second", "last-event-id", "third")))
              .build();

      try {
        client.openSseStream(path, options, event -> {});
      } catch (final IllegalArgumentException expected) {
        if (!expected.getMessage().contains("no replay log")) {
          throw new AssertionError("unexpected resume rejection: " + expected.getMessage());
        }
        continue;
      }
      throw new AssertionError("Expected Last-Event-ID to be rejected for " + path);
    }
    assertEquals(0, dispatches.get(), "resume headers must be rejected before HTTP dispatch");
  }

  private static void ssePreservesLastEventIdForReplayCapableCustomStreams() throws Exception {
    final TransportRequest[] recorded = new TransportRequest[1];
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com"))
            .setTransportExecutor(
                request -> {
                  recorded[0] = request;
                  return okSseResponse();
                })
            .build();
    final ToriiEventStreamOptions options =
        ToriiEventStreamOptions.builder()
            .putHeader("Last-Event-ID", "registry-42")
            .build();

    client
        .openSseStream(
            "/v1/sorafs/reputation/events/stream", options, event -> {})
        .completion()
        .get(1, TimeUnit.SECONDS);

    if (recorded[0] == null) {
      throw new AssertionError("expected replay-capable request to be dispatched");
    }
    assertEquals(
        List.of("registry-42"),
        recorded[0].headers().get("Last-Event-ID"),
        "custom stream resume header must be preserved");
  }

  private static void sseInsertsOptionQueryBeforeUriFragment() throws Exception {
    final TransportRequest[] recorded = new TransportRequest[1];
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com"))
            .setTransportExecutor(
                request -> {
                  recorded[0] = request;
                  return okSseResponse();
                })
            .build();
    final ToriiEventStreamOptions options =
        ToriiEventStreamOptions.builder().putQueryParameter("kind", "blocks").build();
    final String[][] cases =
        new String[][] {
          {"/v1/events/sse#client-state", "kind=blocks"},
          {"/v1/events/sse?existing=1#client-state", "existing=1&kind=blocks"}
        };

    for (final String[] testCase : cases) {
      recorded[0] = null;
      client
          .openSseStream(testCase[0], options, event -> {})
          .completion()
          .get(1, TimeUnit.SECONDS);

      if (recorded[0] == null) {
        throw new AssertionError("expected fragment-bearing request to be dispatched");
      }
      assertEquals(
          testCase[1], recorded[0].uri().getRawQuery(), "query must precede URI fragment");
      assertEquals(
          "client-state",
          recorded[0].uri().getRawFragment(),
          "URI fragment must be preserved");
    }
  }

  private static void terminalStreamErrorIsStrictlyTyped() {
    final String payload =
        "{\"code\":\"stream_lagged\",\"message\":\"receiver lagged\","
            + "\"dropped_messages\":18446744073709551615,\"replay_available\":false}";
    final ServerSentEvent event = new ServerSentEvent("stream_error", payload, null);
    final ToriiStreamException terminal =
        event
            .terminalStreamError()
            .orElseThrow(() -> new AssertionError("missing typed terminal error"));

    assertEquals("stream_lagged", terminal.code(), "terminal error code mismatch");
    assertEquals("receiver lagged", terminal.serverMessage(), "terminal message mismatch");
    assertEquals(
        BigInteger.ONE.shiftLeft(64).subtract(BigInteger.ONE),
        terminal.droppedMessages(),
        "terminal dropped-message count mismatch");
    assertEquals(false, terminal.replayAvailable(), "terminal replay flag mismatch");
    assertEquals(payload, terminal.rawData(), "terminal raw payload mismatch");
    if (new ServerSentEvent("message", "{}", null).terminalStreamError().isPresent()) {
      throw new AssertionError("ordinary event must not project to a terminal error");
    }
  }

  private static void listenerProjectionPropagatesUnwrappedTypedTerminalFailure()
      throws Exception {
    final String body =
        "event: stream_error\n"
            + "data: {\"code\":\"stream_source_closed\",\"message\":\"source closed\","
            + "\"dropped_messages\":null,\"replay_available\":false}\n\n";
    final AtomicReference<Throwable> observedError = new AtomicReference<>();
    final CountDownLatch errorLatch = new CountDownLatch(1);
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com"))
            .setTransportExecutor(
                request ->
                    CompletableFuture.completedFuture(
                        TransportResponse.builder()
                            .setStatusCode(200)
                            .setBody(body.getBytes(StandardCharsets.UTF_8))
                            .build()))
            .build();
    final ToriiEventStream stream =
        client.openSseStream(
            "/v1/events/sse",
            ToriiEventStreamOptions.defaultOptions(),
            new ToriiEventStreamListener() {
              @Override
              public void onEvent(final ServerSentEvent event) {
                event.terminalStreamError().ifPresent(error -> {
                  throw error;
                });
              }

              @Override
              public void onError(final Throwable error) {
                observedError.set(error);
                errorLatch.countDown();
              }
            });

    try {
      stream.completion().get(1, TimeUnit.SECONDS);
      throw new AssertionError("terminal stream error must fail completion");
    } catch (final ExecutionException expected) {
      if (!(expected.getCause() instanceof ToriiStreamException)) {
        throw new AssertionError("completion must preserve typed terminal failure", expected);
      }
    }
    if (!errorLatch.await(1, TimeUnit.SECONDS)) {
      throw new AssertionError("listener did not receive terminal failure");
    }
    if (!(observedError.get() instanceof ToriiStreamException terminal)) {
      throw new AssertionError("listener must receive typed terminal failure");
    }
    assertEquals(
        "stream_source_closed", terminal.code(), "listener terminal error code mismatch");
  }

  private static void malformedTerminalStreamErrorsFailClosed() {
    final List<String> malformedPayloads =
        List.of(
            "not-json",
            "[]",
            "{}",
            "{\"code\":\"stream_lagged\",\"code\":\"other\",\"message\":\"lagged\",\"dropped_messages\":1,\"replay_available\":false}",
            "{\"code\":\"stream_lagged\",\"message\":\"lagged\",\"dropped_messages\":1,\"replay_available\":false,\"extra\":true}",
            "{\"code\":\" stream_lagged\",\"message\":\"lagged\",\"dropped_messages\":1,\"replay_available\":false}",
            "{\"code\":\"stream lagged\",\"message\":\"lagged\",\"dropped_messages\":1,\"replay_available\":false}",
            "{\"code\":\"stream_lagged\",\"message\":\" lagged\",\"dropped_messages\":1,\"replay_available\":false}",
            "{\"code\":\"stream_lagged\",\"message\":\"\\uD800\",\"dropped_messages\":1,\"replay_available\":false}",
            "{\"code\":\"stream_lagged\",\"message\":\"lagged\",\"dropped_messages\":-1,\"replay_available\":false}",
            "{\"code\":\"stream_lagged\",\"message\":\"lagged\",\"dropped_messages\":1.0,\"replay_available\":false}",
            "{\"code\":\"stream_lagged\",\"message\":\"lagged\",\"dropped_messages\":18446744073709551616,\"replay_available\":false}",
            "{\"code\":\"stream_lagged\",\"message\":\"lagged\",\"dropped_messages\":1,\"replay_available\":null}");

    for (final String payload : malformedPayloads) {
      final ServerSentEvent event = new ServerSentEvent("stream_error", payload, null);
      try {
        event.terminalStreamError();
      } catch (final ToriiStreamProtocolException expected) {
        assertEquals(payload, expected.rawData(), "malformed raw payload mismatch");
        if (expected.reason().isEmpty()) {
          throw new AssertionError("malformed terminal reason must not be empty");
        }
        continue;
      }
      throw new AssertionError("Expected malformed terminal stream error rejection: " + payload);
    }
  }

  private static void sseRejectsLabelsOutsideVerifierRegistryBeforeRequest() {
    final AtomicBoolean requestSent = new AtomicBoolean(false);
    final TransportExecutor executor =
        request -> {
          requestSent.set(true);
          return okSseResponse();
        };
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .build();

    for (final String filter :
        List.of(
            "{\"VerifyingKey\":{\"id_matcher\":{\"backend\":\"halo2/ipa/orchard\",\"name\":\"vk\"},\"event_set\":{\"Registered\":true}}}",
            "{\"VerifyingKey\":{\"id_matcher\":{\"backend\":\" pipa-r/pasta\",\"name\":\"vk\"},\"event_set\":{\"Registered\":true}}}",
            "{\"Proof\":{\"id_matcher\":{\"backend\":\"mock/dev\",\"hash_hex\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"},\"event_set\":{\"Verified\":true}}}",
            "{\"Proof\":{\"id_matcher\":{\"backend\":\"groth16/bls12-377\",\"hash_hex\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"},\"event_set\":{\"Verified\":true}}}")) {
      try {
        client.openSseStream("/v1/events/sse", eventFilterOptions(filter), event -> {});
      } catch (final IllegalArgumentException expected) {
        if (!expected.getMessage().contains("unsupported verifier-registry label")) {
          throw new AssertionError("unexpected backend rejection message: " + expected.getMessage());
        }
        assertEquals(false, requestSent.get(), "request must not be sent for rejected filters");
        continue;
      }
      throw new AssertionError("Expected out-of-registry backend filter rejection");
    }
  }

  private static void sseRejectsMalformedVerifyingKeyEventNamesBeforeRequest() {
    final AtomicBoolean requestSent = new AtomicBoolean(false);
    final TransportExecutor executor =
        request -> {
          requestSent.set(true);
          return okSseResponse();
        };
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .build();

    for (final String nameJson :
        List.of(
            "\"\"",
            "\"   \"",
            "\"\\t\"",
            "\"\\n\"",
            "\"vk:main\"",
            "42")) {
      final String filter =
          "{\"VerifyingKey\":{\"id_matcher\":{\"backend\":\"pipa-r/pasta\",\"name\":"
              + nameJson
              + "},\"event_set\":{\"Registered\":true}}}";
      try {
        client.openSseStream("/v1/events/sse", eventFilterOptions(filter), event -> {});
      } catch (final IllegalArgumentException expected) {
        final String message = expected.getMessage();
        if (!message.contains("non-empty string")
            && !message.contains("must be a string")
            && !message.contains("must not contain ':'")) {
          throw new AssertionError("unexpected name rejection message: " + message);
        }
        assertEquals(false, requestSent.get(), "request must not be sent for rejected filters");
        continue;
      }
      throw new AssertionError("Expected malformed verifying key name filter rejection");
    }
  }

  private static void sseRejectsMalformedProofEventHashesBeforeRequest() {
    final AtomicBoolean requestSent = new AtomicBoolean(false);
    final TransportExecutor executor =
        request -> {
          requestSent.set(true);
          return okSseResponse();
        };
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .build();

    for (final String hashJson :
        List.of(
            "\"\"",
            "\"abc\"",
            "\"" + "z".repeat(64) + "\"",
            "\"0x0x" + "a".repeat(64) + "\"",
            "42")) {
      final String filter =
          "{\"Proof\":{\"id_matcher\":{\"backend\":\"pipa-r/pasta\",\"hash_hex\":"
              + hashJson
              + "},\"event_set\":{\"Verified\":true}}}";
      try {
        client.openSseStream("/v1/events/sse", eventFilterOptions(filter), event -> {});
      } catch (final IllegalArgumentException expected) {
        final String message = expected.getMessage();
        if (!message.contains("32-byte hex string") && !message.contains("must be a string")) {
          throw new AssertionError("unexpected hash rejection message: " + message);
        }
        assertEquals(false, requestSent.get(), "request must not be sent for rejected filters");
        continue;
      }
      throw new AssertionError("Expected malformed proof hash filter rejection");
    }
  }

  private static void sseRejectsPathQueryEventFiltersBeforeRequest() {
    final AtomicBoolean requestSent = new AtomicBoolean(false);
    final TransportExecutor executor =
        request -> {
          requestSent.set(true);
          return okSseResponse();
        };
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .build();
    final String filter =
        "{\"Proof\":{\"id_matcher\":{\"backend\":\"halo2/ipa/orchard\",\"hash_hex\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"},\"event_set\":{\"Verified\":true}}}";
    final String path =
        "/v1/events/sse?filter=" + URLEncoder.encode(filter, StandardCharsets.UTF_8);

    try {
      client.openSseStream(path, ToriiEventStreamOptions.defaultOptions(), event -> {});
    } catch (final IllegalArgumentException expected) {
      if (!expected.getMessage().contains("unsupported verifier-registry label")) {
        throw new AssertionError("unexpected path-query rejection message: " + expected.getMessage());
      }
      assertEquals(false, requestSent.get(), "request must not be sent for rejected path filters");
      return;
    }
    throw new AssertionError("Expected path-query event filter rejection");
  }

  private static void sseCanonicalizesVerifyingKeyNameFiltersBeforeRequest() throws Exception {
    final TransportRequest[] recorded = new TransportRequest[1];
    final TransportExecutor executor =
        request -> {
          recorded[0] = request;
          return okSseResponse();
        };
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .build();
    final String filter =
        "{\"VerifyingKey\":{\"id_matcher\":{\"backend\":\"pipa-r/pasta\",\"name\":\" vk_main \"},\"event_set\":{\"Registered\":true}}}";

    client
        .openSseStream("/v1/events/sse", eventFilterOptions(filter), event -> {})
        .completion()
        .get(1, TimeUnit.SECONDS);

    if (recorded[0] == null) {
      throw new AssertionError("expected canonicalized request to be sent");
    }
    final String normalizedFilter = queryParameter(recorded[0].uri().getRawQuery(), "filter");
    if (!normalizedFilter.contains("\"name\":\"vk_main\"")) {
      throw new AssertionError("verifying key name filter was not canonicalized: " + normalizedFilter);
    }
  }

  private static void sseCanonicalizesProofHashFiltersBeforeRequest() throws Exception {
    final TransportRequest[] recorded = new TransportRequest[1];
    final TransportExecutor executor =
        request -> {
          recorded[0] = request;
          return okSseResponse();
        };
    final ToriiEventStreamClient client =
        ToriiEventStreamClient.builder()
            .setBaseUri(URI.create("http://example.com/base"))
            .setTransportExecutor(executor)
            .build();
    final String hash = "A".repeat(64);
    final String proofHash = "B".repeat(64);
    final String filter =
        "{\"Proof\":{\"id_matcher\":{\"backend\":\"pipa-r/pasta\",\"hash_hex\":\"0x"
            + hash
            + "\",\"proof_hash_hex\":\""
            + proofHash
            + "\"},\"event_set\":{\"Verified\":true}}}";

    client
        .openSseStream("/v1/events/sse", eventFilterOptions(filter), event -> {})
        .completion()
        .get(1, TimeUnit.SECONDS);

    if (recorded[0] == null) {
      throw new AssertionError("expected canonicalized request to be sent");
    }
    final String normalizedFilter = queryParameter(recorded[0].uri().getRawQuery(), "filter");
    if (!normalizedFilter.contains("\"hash_hex\":\"" + "a".repeat(64) + "\"")
        || !normalizedFilter.contains("\"proof_hash_hex\":\"" + "b".repeat(64) + "\"")) {
      throw new AssertionError("proof hash filters were not canonicalized: " + normalizedFilter);
    }
  }

  private static void assertEquals(
      final Object expected, final Object actual, final String message) {
    if (expected == null ? actual != null : !expected.equals(actual)) {
      throw new AssertionError(message + " (expected=" + expected + ", actual=" + actual + ")");
    }
  }

  private static ToriiEventStreamOptions eventFilterOptions(final String filter) {
    return ToriiEventStreamOptions.builder().putQueryParameter("filter", filter).build();
  }

  private static CompletableFuture<TransportResponse> okSseResponse() {
    return CompletableFuture.completedFuture(
        TransportResponse.builder()
            .setStatusCode(200)
            .setBody(": keepalive\n\n".getBytes(StandardCharsets.UTF_8))
            .setMessage("OK")
            .addHeader("Content-Type", "text/event-stream")
            .build());
  }

  private static String queryParameter(final String rawQuery, final String name) {
    for (final String segment : rawQuery.split("&")) {
      final int equals = segment.indexOf('=');
      final String rawName = equals >= 0 ? segment.substring(0, equals) : segment;
      if (!URLDecoder.decode(rawName, StandardCharsets.UTF_8).equals(name)) {
        continue;
      }
      final String rawValue = equals >= 0 ? segment.substring(equals + 1) : "";
      return URLDecoder.decode(rawValue.replace("+", " "), StandardCharsets.UTF_8);
    }
    throw new AssertionError("missing query parameter " + name);
  }

  private interface SseHandler {
    void handle(OutputEmitter emitter) throws Exception;
  }

  private static final class SseServer implements AutoCloseable {
    private final HttpServer server;
    private final URI baseUri;
    private final SseHandler handler;

    private SseServer(final HttpServer server, final URI baseUri, final SseHandler handler) {
      this.server = server;
      this.baseUri = baseUri;
      this.handler = handler;
    }

    static SseServer start(final SseHandler handler) throws IOException {
      final HttpServer server = HttpServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
      final InetSocketAddress address = server.getAddress();
      final URI baseUri =
          URI.create(
              "http://" + address.getHostString() + ":" + Integer.toUnsignedString(address.getPort()));
      final SseServer wrapper = new SseServer(server, baseUri, handler);
      server.createContext("/v1/events/sse", wrapper::handleExchange);
      server.start();
      return wrapper;
    }

    URI baseUri() {
      return baseUri;
    }

    private void handleExchange(final HttpExchange exchange) throws IOException {
      final Headers headers = exchange.getResponseHeaders();
      headers.set("Content-Type", "text/event-stream");
      headers.set("Cache-Control", "no-cache");
      exchange.sendResponseHeaders(200, 0);
      try (OutputStream output = exchange.getResponseBody()) {
        handler.handle(new OutputEmitter(output));
      } catch (final Exception ex) {
        throw new IOException(ex);
      }
    }

    @Override
    public void close() {
      server.stop(0);
    }
  }

  private static final class OutputEmitter {
    private final OutputStream output;

    OutputEmitter(final OutputStream output) {
      this.output = output;
    }

    void send(final String payload) throws IOException {
      output.write(payload.getBytes(StandardCharsets.UTF_8));
      output.flush();
    }
  }

  private static final class RecordingListener implements ToriiEventStreamListener {
    final List<ServerSentEvent> events = new ArrayList<>();
    final List<Duration> retryHints = new ArrayList<>();
    final List<Throwable> errors = new ArrayList<>();
    private final CountDownLatch latch;
    private final AtomicBoolean closed = new AtomicBoolean(false);

    RecordingListener(final int expectedEvents) {
      this.latch = new CountDownLatch(expectedEvents);
    }

    @Override
    public void onEvent(final ServerSentEvent event) {
      events.add(event);
      latch.countDown();
    }

    @Override
    public void onRetryHint(final Duration duration) {
      retryHints.add(duration);
    }

    @Override
    public void onClosed() {
      closed.set(true);
    }

    @Override
    public void onError(final Throwable error) {
      errors.add(error);
    }

    boolean await(final long timeout, final TimeUnit unit) throws InterruptedException {
      return latch.await(timeout, unit);
    }
  }

  private static final class RecordingObserver implements ClientObserver {
    int requestCount = 0;
    int responseCount = 0;
    int failureCount = 0;
    java.util.Optional<TransportRequest> lastRequest = java.util.Optional.empty();
    java.util.Optional<ClientResponse> lastResponse = java.util.Optional.empty();
    java.util.Optional<Throwable> lastFailure = java.util.Optional.empty();

    @Override
    public void onRequest(final TransportRequest request) {
      requestCount++;
      lastRequest = java.util.Optional.of(request);
    }

    @Override
    public void onResponse(final TransportRequest request, final ClientResponse response) {
      responseCount++;
      lastResponse = java.util.Optional.of(response);
    }

    @Override
    public void onFailure(final TransportRequest request, final Throwable error) {
      failureCount++;
      lastFailure = java.util.Optional.ofNullable(error);
    }

    @Override
    public String toString() {
      return "RecordingObserver{"
          + "requestCount="
          + requestCount
          + ", responseCount="
          + responseCount
          + ", failureCount="
          + failureCount
          + '}';
    }
  }
}
