// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import org.hyperledger.iroha.sdk.client.transport.TransportRequest;
import org.hyperledger.iroha.sdk.client.transport.TransportResponse;
import org.hyperledger.iroha.sdk.explorer.ExplorerAccountQrFixtures;
import org.hyperledger.iroha.sdk.explorer.ExplorerAccountQrSnapshot;
import org.junit.jupiter.api.Test;

/** Java callers use the Kotlin account QR contract, including the zero-valued dev prefix. */
public final class ExplorerAccountQrJavaConsumerTest {
  private static final Map<String, ?> SAMPLE = ExplorerAccountQrFixtures.responseFor("V3", "dev");
  private static final String ACCOUNT = (String) SAMPLE.get("literal");
  private static final String BODY = JsonEncoder.encode(SAMPLE);

  private static HttpClientTransport transport(final String body) {
    final HttpTransportExecutor executor =
        new HttpTransportExecutor() {
          @Override
          public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
            assertEquals("GET", request.method);
            assertEquals("/api/v1/explorer/accounts/" + ACCOUNT + "/qr", request.uri.getPath());
            return CompletableFuture.completedFuture(
                new TransportResponse(
                    200,
                    body.getBytes(StandardCharsets.UTF_8),
                    "ok",
                    Collections.singletonMap("Content-Type", Collections.singletonList("application/json")),
                    request.uri,
                    false));
          }

          @Override
          public void close() {}
        };
    return new HttpClientTransport(
        executor, ClientConfig.builder().setBaseUri(URI.create("https://torii.example/api")).build());
  }

  @Test
  public void readsKotlinSnapshotAndRejectsAliases() {
    try (HttpClientTransport client = transport(BODY)) {
      final ExplorerAccountQrSnapshot qr = client.getExplorerAccountQr(ACCOUNT).join();
      assertEquals(ACCOUNT, qr.canonicalId);
      assertEquals(ACCOUNT, qr.literal);
      assertEquals(0, qr.networkPrefix);
      assertEquals(192, qr.modules);
      assertEquals(7, qr.qrVersion);
      assertEquals("M", qr.errorCorrection);
      assertEquals(SAMPLE.get("svg"), qr.svg);
      assertThrows(IllegalArgumentException.class, () -> client.getExplorerAccountQr("user@public"));
    }
  }

  @Test
  public void rejectsRetiredAddressFormatField() {
    try (HttpClientTransport client = transport(BODY.replace("{", "{\"address_format\":\"i105\","))) {
      assertThrows(CompletionException.class, () -> client.getExplorerAccountQr(ACCOUNT).join());
    }
  }
}
