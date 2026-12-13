// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.core.model.instructions;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Base64;
import java.util.Collections;
import java.util.Properties;
import org.hyperledger.iroha.sdk.address.AccountAddress;
import org.hyperledger.iroha.sdk.core.model.InstructionBox;
import org.hyperledger.iroha.sdk.core.model.WirePayload;
import org.junit.jupiter.api.Test;

/** Java consumers use the canonical Kotlin owner-qualified settlement API. */
final class BilateralSettlementJavaTest {
  private static final String ALICE =
      "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";
  private static final String BOB =
      "soraQﾌﾋfhﾀﾄｲRRﾋｾS3nﾈ6oﾈﾖｹ1gXﾆYﾛﾕb5ヰ5Hﾒｲ5dk3EsDﾌYwD7Wｱﾎﾑｹﾅｹﾐ6vGRN5S9R3";

  private static final String BOND = "7cgpbDVabB1g8uax9JkhGckEHwfe";
  private static final String USD = "4eaant86faGEgeH21U4qTTfpvwSb";
  private static final String EUR = "5n4HJrqdiJkuFTa2Kmx2DvXnBkos";
  private static final String REPO_INITIATOR = ALICE;
  private static final String REPO_COUNTERPARTY = BOB;
  private static final String REPO_CUSTODIAN =
      "soraQﾌｷヱ9ﾅヰｺTﾘｦbQﾉﾘﾂZRﾐZq9vヱvMZﾈMXﾘヱNf4ﾌ1ﾐ2tkgﾍﾛｽﾑｻSﾃﾃHuSoKﾓﾍﾃｻJ65FRC";

  @Test
  void javaRetainsTypedIdentityAndTheExactConsent() {
    BilateralSettlementInstructions.SettlementId id =
        new BilateralSettlementInstructions.SettlementId(ALICE, "java-payment");
    assertEquals(id, BilateralSettlementInstructions.SettlementId.parse(id.toString()));
    assertEquals(ALICE, id.getOwner());
    assertEquals("java-payment", id.getReference());
    assertThrows(
        IllegalArgumentException.class,
        () -> BilateralSettlementInstructions.SettlementId.parse("java-payment"));
    BilateralSettlementInstructions.SettlementLeg delivery =
        new BilateralSettlementInstructions.SettlementLeg(
            "7cgpbDVabB1g8uax9JkhGckEHwfe", "10", ALICE, BOB, Collections.emptyMap());
    BilateralSettlementInstructions.SettlementLeg payment =
        new BilateralSettlementInstructions.SettlementLeg(
            "4eaant86faGEgeH21U4qTTfpvwSb", "20", BOB, ALICE, Collections.emptyMap());
    BilateralSettlementInstructions.Dvp first =
        new BilateralSettlementInstructions.Dvp(
            id,
            delivery,
            payment,
            BilateralSettlementInstructions.ExecutionOrder.DELIVERY_THEN_PAYMENT,
            Collections.emptyMap());
    BilateralSettlementInstructions.Dvp resumed =
        new BilateralSettlementInstructions.Dvp(
            BilateralSettlementInstructions.SettlementId.parse(id.toString()),
            delivery,
            payment,
            BilateralSettlementInstructions.ExecutionOrder.DELIVERY_THEN_PAYMENT,
            Collections.emptyMap());
    assertEquals(id, first.getSettlementId());
    assertArrayEquals(first.canonicalInstructionBytes(), resumed.canonicalInstructionBytes());
    assertArrayEquals(first.intentHash(), resumed.intentHash());
  }

  @Test
  void dvpAndPvpMatchSharedRustCompatibleFixtures() throws Exception {
    final Properties fixtures = fixtures();
    final BilateralSettlementInstructions.Dvp dvp = dvp();
    final BilateralSettlementInstructions.Pvp pvp = pvp();

    assertWireFixture(
        dvp.toInstructionBox(), "iroha.settlement", fixtures.getProperty("dvp.payload_base64"));
    assertArrayEquals(
        hex(fixtures.getProperty("dvp.intent_hash_hex")), dvp.intentHash());
    assertEquals("ALL_OR_NOTHING", dvp.getArguments().get("atomicity"));

    assertWireFixture(
        pvp.toInstructionBox(), "iroha.settlement", fixtures.getProperty("pvp.payload_base64"));
    assertArrayEquals(
        hex(fixtures.getProperty("pvp.intent_hash_hex")), pvp.intentHash());
    assertEquals("ALL_OR_NOTHING", pvp.getArguments().get("atomicity"));
  }

  @Test
  void repoAndReverseMatchSharedRustFixturesAndConsentHashes()
      throws Exception {
    final Properties fixtures = fixtures();
    final BilateralSettlementInstructions.Repo repo = repo();

    assertWireFixture(
        repo.toInstructionBox(), "iroha.repo", fixtures.getProperty("repo.payload_base64"));
    assertEquals("daily_repo", repo.settlementId().getReference());
    assertEquals(REPO_INITIATOR, repo.settlementId().getOwner());
    assertArrayEquals(
        hex(fixtures.getProperty("repo.initiation_intent_hash_hex")),
        repo.initiationIntentHash());
    assertArrayEquals(
        hex(fixtures.getProperty("repo.maturity_intent_hash_hex")),
        repo.maturityIntentHash());
    assertWireFixture(
        new BilateralSettlementInstructions.ReverseRepo("daily_repo").toInstructionBox(),
        "iroha.repo",
        fixtures.getProperty("reverse_repo.payload_base64"));
  }

  @Test
  void constructorsRejectAmbiguousOrUnsafeEconomicTerms()
      throws Exception {
    final String sameControllerOtherDiscriminant =
        AccountAddress.fromI105(ALICE, null).toI105(1);
    assertThrows(
        IllegalArgumentException.class,
        () ->
            new BilateralSettlementInstructions.SettlementLeg(
                BOND, "1", ALICE, sameControllerOtherDiscriminant, Collections.emptyMap()));
    assertThrows(
        IllegalArgumentException.class,
        () ->
            new BilateralSettlementInstructions.SettlementLeg(
                BOND, "0", ALICE, BOB, Collections.emptyMap()));
    assertThrows(
        IllegalArgumentException.class,
        () ->
            new BilateralSettlementInstructions.Dvp(
                new BilateralSettlementInstructions.SettlementId(ALICE, "not_reciprocal"),
                new BilateralSettlementInstructions.SettlementLeg(
                    BOND, "1", ALICE, BOB, Collections.emptyMap()),
                new BilateralSettlementInstructions.SettlementLeg(
                    USD, "1", ALICE, BOB, Collections.emptyMap()),
                BilateralSettlementInstructions.ExecutionOrder.DELIVERY_THEN_PAYMENT,
                Collections.emptyMap()));
    assertThrows(
        IllegalArgumentException.class,
        () -> new BilateralSettlementInstructions.RepoGovernance(10_001, 1, false));
    assertThrows(
        IllegalArgumentException.class,
        () ->
            new BilateralSettlementInstructions.Repo(
                "repo",
                ALICE,
                BOB,
                ALICE,
                new BilateralSettlementInstructions.RepoCashLeg(USD, "1"),
                new BilateralSettlementInstructions.RepoCollateralLeg(
                    BOND, "1", Collections.emptyMap()),
                0,
                1,
                new BilateralSettlementInstructions.RepoGovernance(0, 0, false)));
  }

  private static BilateralSettlementInstructions.Dvp dvp() {
    return new BilateralSettlementInstructions.Dvp(
        new BilateralSettlementInstructions.SettlementId(ALICE, "dvp_trade_1"),
        new BilateralSettlementInstructions.SettlementLeg(
            BOND, "1000", ALICE, BOB, Collections.emptyMap()),
        new BilateralSettlementInstructions.SettlementLeg(
            USD, "1005", BOB, ALICE, Collections.emptyMap()),
        BilateralSettlementInstructions.ExecutionOrder.DELIVERY_THEN_PAYMENT,
        Collections.emptyMap());
  }

  private static BilateralSettlementInstructions.Pvp pvp() {
    return new BilateralSettlementInstructions.Pvp(
        new BilateralSettlementInstructions.SettlementId(ALICE, "pvp_fx_1"),
        new BilateralSettlementInstructions.SettlementLeg(
            USD, "1000", ALICE, BOB, Collections.emptyMap()),
        new BilateralSettlementInstructions.SettlementLeg(
            EUR, "920", BOB, ALICE, Collections.emptyMap()),
        BilateralSettlementInstructions.ExecutionOrder.PAYMENT_THEN_DELIVERY,
        Collections.emptyMap());
  }

  private static BilateralSettlementInstructions.Repo repo() {
    return new BilateralSettlementInstructions.Repo(
        "daily_repo",
        REPO_INITIATOR,
        REPO_COUNTERPARTY,
        REPO_CUSTODIAN,
        new BilateralSettlementInstructions.RepoCashLeg(USD, "1000"),
        new BilateralSettlementInstructions.RepoCollateralLeg(BOND, "1100", Collections.emptyMap()),
        250,
        1_735_086_400_000L,
        new BilateralSettlementInstructions.RepoGovernance(1_500, 86_400, false));
  }

  private static void assertWireFixture(
      final InstructionBox box, final String wireName, final String encoded) {
    final WirePayload wire = assertInstanceOf(WirePayload.class, box.getPayload());
    assertEquals(wireName, wire.getWireName());
    assertArrayEquals(Base64.getDecoder().decode(encoded), wire.getPayloadBytes());
  }

  private static Properties fixtures() throws Exception {
    Path cursor = Paths.get("").toAbsolutePath();
    while (cursor != null) {
      final Path candidate =
          cursor.resolve("fixtures/norito_rpc/bilateral_settlement_sdk_wire.properties");
      if (Files.isRegularFile(candidate)) {
        final Properties properties = new Properties();
        try (InputStream input = Files.newInputStream(candidate)) {
          properties.load(input);
        }
        return properties;
      }
      cursor = cursor.getParent();
    }
    throw new IllegalStateException("missing shared bilateral settlement wire fixture");
  }

  private static byte[] hex(final String value) {
    final byte[] bytes = new byte[value.length() / 2];
    for (int index = 0; index < bytes.length; index++) {
      bytes[index] = (byte) Integer.parseInt(value.substring(index * 2, index * 2 + 2), 16);
    }
    return bytes;
  }
}
