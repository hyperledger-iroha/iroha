// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.core.model.instructions;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;

import org.hyperledger.iroha.sdk.address.AccountAddress;
import org.hyperledger.iroha.sdk.core.model.WirePayload;
import org.junit.jupiter.api.Test;

/** Java callers use Kotlin's registration codec for the commitment and absent controller. */
final class RegisterAccountJavaTest {
  @Test
  void registerAccountRoundTripsThroughTheSharedCodec() {
    String accountId =
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";
    WirePayload registration =
        assertInstanceOf(
            WirePayload.class,
            RegisterAccountWirePayloadEncoder.encodeRegisterAccount(accountId).getPayload());
    assertEquals("iroha.register", registration.getWireName());
    int prefix = AccountAddress.DEFAULT_I105_DISCRIMINANT;
    byte[] payload = registration.getPayloadBytes();
    assertEquals(
        accountId, RegisterAccountWirePayloadEncoder.decodeRegisterAccountPayload(payload, prefix));
    payload[payload.length - 1] ^= 1;
    assertThrows(
        IllegalArgumentException.class,
        () -> RegisterAccountWirePayloadEncoder.decodeRegisterAccountPayload(payload, prefix));
  }
}
