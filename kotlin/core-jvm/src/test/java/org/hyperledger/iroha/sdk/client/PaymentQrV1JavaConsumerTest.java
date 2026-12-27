package org.hyperledger.iroha.sdk.client;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import org.hyperledger.iroha.sdk.address.AccountIdBytes;
import org.hyperledger.iroha.sdk.core.model.NetworkId;
import org.hyperledger.iroha.sdk.testing.TestNetworkIds;
import org.junit.jupiter.api.Test;

/** Java callers use the same checked Kotlin request and preserve the exact text fields. */
final class PaymentQrV1JavaConsumerTest {
  @Test
  void decodeForReviewRequiresTheTrustedNetwork() throws Exception {
    final NetworkId network = TestNetworkIds.INSTANCE.canonical();
    final String recipient = AccountIdBytes.fromCanonicalHex(
        "0x0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10"
    ).toI105(369);
    final String asset = "53SSUt68Qn5PdKMMrViDK57X6DG2";
    final String digits = PaymentQrV1.encode(network, 369, recipient, "12.5", asset, "珈琲");
    final PaymentQrV1 request = PaymentQrV1.decode(digits, network, 369);
    assertEquals(network, request.networkId);
    assertEquals(recipient, request.accountId);
    assertEquals(asset, request.assetDefinitionId);
    assertEquals("12.5", request.amount);
    assertEquals("珈琲", request.description);
    assertThrows(IllegalArgumentException.class, () ->
        PaymentQrV1.decode(digits, TestNetworkIds.INSTANCE.fromSeed(1), 369));
  }
}
