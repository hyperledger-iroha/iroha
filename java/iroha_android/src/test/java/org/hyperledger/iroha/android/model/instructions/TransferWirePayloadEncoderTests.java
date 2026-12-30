// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.android.model.instructions;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Arrays;
import java.util.Map;
import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.android.client.JsonParser;
import org.hyperledger.iroha.android.model.InstructionBox;
import org.hyperledger.iroha.android.numeric.NumericV1;
import org.hyperledger.iroha.android.client.TairaTestnetProfile;
import org.hyperledger.iroha.android.testing.TestAssetDefinitionIds;
import org.hyperledger.iroha.android.testing.TestEd25519Keys;
import org.hyperledger.iroha.norito.CRC64;
import org.hyperledger.iroha.norito.NoritoHeader;

public final class TransferWirePayloadEncoderTests {

  private static final String ACCOUNT_ID = tairaAccountId(0x11);

  private TransferWirePayloadEncoderTests() {}

  public static void main(final String[] args) throws Exception {
    encodeAssetTransferAcceptsCanonicalAssetId();
    encodeAssetTransferAcceptsDataspaceScopedAssetId();
    decodeAssetTransferRoundTripsCanonicalStrings();
    encodeAssetTransferRejectsNoncanonicalQuantities();
    decodeAssetTransferRejectsNoncanonicalQuantity();
    encodeAssetTransferAcceptsMultisigI105AssetOwner();
    decodeAccountIdRoundTripsMultisigI105();
    encodeAssetTransferRejectsMalformedAssetId();
    encodeAssetTransferRejectsNameDomainAssetId();
    encodeAssetTransferRejectsMalformedScopeSuffix();
    decodeAssetTransferRejectsUnsupportedDiscriminant();
    decodeAccountIdRejectsTrailingBytes();
    encodeAssetTransferAcceptsMlDsaI105();
    encodeAssetTransferAcceptsGostI105();
    encodeAssetTransferAcceptsSm2I105();
    System.out.println("[IrohaAndroid] TransferWirePayloadEncoder tests passed.");
  }

  private static void encodeAssetTransferAcceptsCanonicalAssetId() {
    final String definitionAddress = TestAssetDefinitionIds.PRIMARY;
    final InstructionBox box =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            definitionAddress + "#" + ACCOUNT_ID, "10", ACCOUNT_ID);

    assert wirePayloadBytes(box).length > 0 : "canonical asset ids must encode transfer payloads";
  }

  private static void encodeAssetTransferAcceptsDataspaceScopedAssetId() {
    final String definitionAddress = TestAssetDefinitionIds.PRIMARY;
    final InstructionBox box =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            definitionAddress + "#" + ACCOUNT_ID + "#dataspace:42", "10", ACCOUNT_ID);

    assert wirePayloadBytes(box).length > 0
        : "dataspace-scoped asset ids must encode transfer payloads";
    assert hex(wirePayloadBytes(box)).contains("0100000009082a00000000000000")
        : "dataspace scope must use canonical DataSpaceId payload length encoding";
  }

  private static void decodeAssetTransferRoundTripsCanonicalStrings() {
    final String definitionAddress = TestAssetDefinitionIds.PRIMARY;
    final String assetId = definitionAddress + "#" + ACCOUNT_ID + "#dataspace:42";
    final InstructionBox box =
        TransferWirePayloadEncoder.encodeAssetTransfer(assetId, "10.5", ACCOUNT_ID);

    final TransferWirePayloadEncoder.DecodedAssetTransfer decoded =
        TransferWirePayloadEncoder.decodeAssetTransferPayload(
            wirePayloadBytes(box), TairaTestnetProfile.I105_DISCRIMINANT);

    assert assetId.equals(decoded.assetId()) : "decoded asset id mismatch";
    assert "10.5".equals(decoded.amount()) : "decoded amount mismatch";
    assert ACCOUNT_ID.equals(decoded.destinationAccountId()) : "decoded destination mismatch";
    assert AccountAddress.detectI105Discriminant(decoded.destinationAccountId())
            == TairaTestnetProfile.I105_DISCRIMINANT
        : "decoded destination must retain the exact Taira discriminant";
  }

  private static void encodeAssetTransferRejectsNoncanonicalQuantities() {
    final String assetId = TestAssetDefinitionIds.PRIMARY + "#" + ACCOUNT_ID;
    for (final String amount : new String[] {" ", "+1", "01", "1e0", "-1", "1.0", "1.2300"}) {
      boolean threw = false;
      try {
        TransferWirePayloadEncoder.encodeAssetTransfer(assetId, amount, ACCOUNT_ID);
      } catch (final IllegalArgumentException expected) {
        threw = true;
      }
      assert threw : "noncanonical quantity was accepted: " + amount;
    }

    final InstructionBox typed =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            assetId, NumericV1.QuantityValue.parseCanonical("10"), ACCOUNT_ID);
    assert wirePayloadBytes(typed).length > 0 : "typed quantity must encode";
  }

  private static void decodeAssetTransferRejectsNoncanonicalQuantity() {
    final InstructionBox box =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            TestAssetDefinitionIds.PRIMARY + "#" + ACCOUNT_ID, "10", ACCOUNT_ID);
    final NoritoHeader.DecodeResult decoded = NoritoHeader.decode(wirePayloadBytes(box), null);
    decoded.header().validateChecksum(decoded.payload());
    final byte[] payload = decoded.payload().clone();
    final byte[] canonicalNumeric = {5, 1, 0, 0, 0, 10, 4, 0, 0, 0, 0};
    final int numericOffset = indexOf(payload, canonicalNumeric);
    assert numericOffset >= 0 : "canonical transfer numeric payload was not found";
    payload[numericOffset + canonicalNumeric.length - 1] = 1;

    boolean threw = false;
    try {
      TransferWirePayloadEncoder.decodeAssetTransferPayload(
          reframe(decoded.header(), payload), TairaTestnetProfile.I105_DISCRIMINANT);
    } catch (final IllegalArgumentException expected) {
      threw = true;
    }
    assert threw : "noncanonical transfer quantity wire payload must be rejected";
  }

  private static void encodeAssetTransferAcceptsMultisigI105AssetOwner() throws Exception {
    final AccountAddress.MultisigPolicyPayload policy =
        AccountAddress.MultisigPolicyPayload.of(
            1,
            2,
            Arrays.asList(
                AccountAddress.MultisigMemberPayload.of(1, 1, TestEd25519Keys.publicKey(0x00)),
                AccountAddress.MultisigMemberPayload.of(1, 1, TestEd25519Keys.publicKey(0x1F))));
    final String multisigAccountId =
        AccountAddress.fromMultisigPolicy(policy)
            .toI105(TairaTestnetProfile.I105_DISCRIMINANT);
    final String definitionAddress = TestAssetDefinitionIds.PRIMARY;

    final InstructionBox box =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            definitionAddress + "#" + multisigAccountId, "10", ACCOUNT_ID);

    assert wirePayloadBytes(box).length > 0
        : "multisig I105 asset owners must encode transfer payloads";
  }

  private static void decodeAccountIdRoundTripsMultisigI105() throws Exception {
    final AccountAddress.MultisigPolicyPayload policy =
        AccountAddress.MultisigPolicyPayload.of(
            1,
            2,
            Arrays.asList(
                AccountAddress.MultisigMemberPayload.of(1, 1, TestEd25519Keys.publicKey(0x00)),
                AccountAddress.MultisigMemberPayload.of(1, 1, TestEd25519Keys.publicKey(0x1F))));
    final String multisigAccountId =
        AccountAddress.fromMultisigPolicy(policy)
            .toI105(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] payload = TransferWirePayloadEncoder.encodeAccountIdPayload(multisigAccountId);

    assert multisigAccountId.equals(
            TransferWirePayloadEncoder.decodeAccountIdPayload(
                payload, TairaTestnetProfile.I105_DISCRIMINANT))
        : "multisig AccountId payload must decode to canonical I105";
  }

  private static void encodeAssetTransferRejectsMalformedAssetId() {
    boolean threw = false;
    try {
      TransferWirePayloadEncoder.encodeAssetTransfer("not:an-asset", "10", ACCOUNT_ID);
    } catch (final IllegalArgumentException ex) {
      threw =
          ex.getMessage() != null
              && ex.getMessage().contains("<base58-asset-definition-id>#<i105-account-id>");
    }

    assert threw : "malformed asset ids must be rejected";
  }

  private static void encodeAssetTransferRejectsNameDomainAssetId() {
    boolean threw = false;
    try {
      TransferWirePayloadEncoder.encodeAssetTransfer(
          "rose#wonderland##alice@banka.dataspace", "10", ACCOUNT_ID);
    } catch (final IllegalArgumentException ex) {
      threw =
          ex.getMessage() != null
              && ex.getMessage().contains("<base58-asset-definition-id>#<i105-account-id>");
    }

    assert threw : "name/domain asset ids must be rejected";
  }

  private static void encodeAssetTransferRejectsMalformedScopeSuffix() {
    final String definitionAddress = TestAssetDefinitionIds.PRIMARY;
    boolean threw = false;
    try {
      TransferWirePayloadEncoder.encodeAssetTransfer(
          definitionAddress + "#" + ACCOUNT_ID + "#scope:42", "10", ACCOUNT_ID);
    } catch (final IllegalArgumentException ex) {
      threw = ex.getMessage() != null && ex.getMessage().contains("dataspace:<id>");
    }

    assert threw : "malformed scope suffixes must be rejected";
  }

  private static void decodeAssetTransferRejectsUnsupportedDiscriminant() {
    final InstructionBox box =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            TestAssetDefinitionIds.PRIMARY + "#" + ACCOUNT_ID, "10", ACCOUNT_ID);
    final NoritoHeader.DecodeResult decoded = NoritoHeader.decode(wirePayloadBytes(box), null);
    decoded.header().validateChecksum(decoded.payload());
    final byte[] mutated = decoded.payload().clone();
    mutated[0] = 1;

    boolean threw = false;
    try {
      TransferWirePayloadEncoder.decodeAssetTransferPayload(
          reframe(decoded.header(), mutated), TairaTestnetProfile.I105_DISCRIMINANT);
    } catch (final IllegalArgumentException ex) {
      threw =
          ex.getMessage() != null
              && ex.getMessage().contains("Unsupported TransferBox discriminant");
    }
    assert threw : "unsupported TransferBox discriminants must be rejected";
  }

  private static void decodeAccountIdRejectsTrailingBytes() {
    final byte[] payload = TransferWirePayloadEncoder.encodeAccountIdPayload(ACCOUNT_ID);
    final byte[] withTrailing = Arrays.copyOf(payload, payload.length + 1);
    boolean threw = false;
    try {
      TransferWirePayloadEncoder.decodeAccountIdPayload(
          withTrailing, TairaTestnetProfile.I105_DISCRIMINANT);
    } catch (final IllegalArgumentException ex) {
      threw = ex.getMessage() != null && ex.getMessage().contains("Trailing bytes");
    }
    assert threw : "AccountId payloads with trailing bytes must be rejected";
  }

  private static void encodeAssetTransferAcceptsMlDsaI105() throws Exception {
    assertI105CurveAccepted("ml-dsa");
  }

  private static void encodeAssetTransferAcceptsGostI105() throws Exception {
    assertI105CurveAccepted("gost3410-2012-256-paramset-a");
  }

  private static void encodeAssetTransferAcceptsSm2I105() throws Exception {
    assertI105CurveAccepted("sm2");
  }

  /** Uses the real public key that Rust published for this algorithm. */
  private static void assertI105CurveAccepted(final String algorithm) throws Exception {
    final Map<String, Object> entry = accountFixture(algorithm);
    final AccountAddress address =
        AccountAddress.fromAccount(unhex((String) entry.get("public_key_hex")), algorithm);
    assert entry.get("canonical_address_hex").equals(hex(address.canonicalBytes()))
        : algorithm + " key must give the account commitment that Rust published";

    final String i105AccountId = address.toI105(TairaTestnetProfile.I105_DISCRIMINANT);
    final InstructionBox box =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            TestAssetDefinitionIds.PRIMARY + "#" + i105AccountId, "10", i105AccountId);

    assert wirePayloadBytes(box).length > 0
        : "I105 " + algorithm + " account ids must encode transfer payloads";
    assert i105AccountId.equals(
            TransferWirePayloadEncoder.decodeAssetTransferPayload(
                    wirePayloadBytes(box), TairaTestnetProfile.I105_DISCRIMINANT)
                .destinationAccountId())
        : algorithm + " destination must round-trip";
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> accountFixture(final String name) throws Exception {
    Path cursor = Paths.get("").toAbsolutePath();
    while (cursor != null) {
      final Path candidate = cursor.resolve("fixtures/account/multisig_wire_v1.json");
      if (Files.isRegularFile(candidate)) {
        final Map<String, Object> fixture =
            (Map<String, Object>)
                JsonParser.parse(
                    new String(Files.readAllBytes(candidate), StandardCharsets.UTF_8));
        for (final Object item : (Iterable<?>) fixture.get("positive")) {
          final Map<String, Object> entry = (Map<String, Object>) item;
          if (name.equals(entry.get("name"))) {
            return entry;
          }
        }
        throw new AssertionError("account fixture has no case " + name);
      }
      cursor = cursor.getParent();
    }
    throw new AssertionError("fixtures/account/multisig_wire_v1.json was not found");
  }

  private static byte[] unhex(final String value) {
    final byte[] bytes = new byte[value.length() / 2];
    for (int index = 0; index < bytes.length; index++) {
      bytes[index] = (byte) Integer.parseInt(value.substring(2 * index, 2 * index + 2), 16);
    }
    return bytes;
  }

  private static byte[] wirePayloadBytes(final InstructionBox box) {
    if (!(box.payload() instanceof InstructionBox.WirePayload wirePayload)) {
      throw new AssertionError("expected wire payload");
    }
    return wirePayload.payloadBytes();
  }

  private static String tairaAccountId(final int seed) {
    try {
      return AccountAddress.fromAccount(TestEd25519Keys.publicKey(seed), "ed25519")
          .toI105(TairaTestnetProfile.I105_DISCRIMINANT);
    } catch (final AccountAddress.AccountAddressException ex) {
      throw new IllegalStateException("failed to create Taira test account", ex);
    }
  }

  private static String hex(final byte[] bytes) {
    final StringBuilder builder = new StringBuilder(bytes.length * 2);
    for (final byte value : bytes) {
      builder.append(String.format("%02x", value & 0xFF));
    }
    return builder.toString();
  }

  private static int indexOf(final byte[] haystack, final byte[] needle) {
    for (int start = 0; start <= haystack.length - needle.length; start++) {
      boolean matches = true;
      for (int index = 0; index < needle.length; index++) {
        if (haystack[start + index] != needle[index]) {
          matches = false;
          break;
        }
      }
      if (matches) return start;
    }
    return -1;
  }

  private static byte[] reframe(final NoritoHeader header, final byte[] payload) {
    final NoritoHeader reframed =
        new NoritoHeader(
            header.schemaHash(),
            payload.length,
            CRC64.compute(payload),
            header.flags(),
            NoritoHeader.COMPRESSION_NONE,
            header.minor());
    final byte[] headerBytes = reframed.encode();
    final byte[] out = new byte[headerBytes.length + payload.length];
    System.arraycopy(headerBytes, 0, out, 0, headerBytes.length);
    System.arraycopy(payload, 0, out, headerBytes.length, payload.length);
    return out;
  }
}
