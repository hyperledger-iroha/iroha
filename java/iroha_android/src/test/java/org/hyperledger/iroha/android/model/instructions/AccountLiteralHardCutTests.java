package org.hyperledger.iroha.android.model.instructions;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.android.connect.ConnectCrypto;
import org.hyperledger.iroha.android.connect.ConnectProtocolException;
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload;
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload;
import org.hyperledger.iroha.sdk.core.model.instructions.MultisigRegisterInstruction;
import org.hyperledger.iroha.sdk.multisig.MultisigSpec;
import org.hyperledger.iroha.android.nexus.UaidPortfolioQuery;
import org.hyperledger.iroha.android.testing.TestEd25519Keys;
import org.hyperledger.iroha.android.testing.TestNetworkIds;
import org.junit.Test;

/** Regression tests for strict encoded-only account/asset literal handling. */
public final class AccountLiteralHardCutTests {

  public static void main(final String[] args) throws Exception {
    final AccountLiteralHardCutTests tests = new AccountLiteralHardCutTests();
    tests.accountBuildersRejectDomainSuffixedLiterals();
    tests.accountTargetInstructionsRejectDomainSuffixedLiterals();
    tests.uaidPortfolioQueryUsesOnlyExactAssetId();
    tests.connectApprovePreimageRejectsDomainSuffix();
    System.out.println("[IrohaAndroid] AccountLiteralHardCutTests passed.");
  }

  @Test
  public void accountBuildersRejectDomainSuffixedLiterals() throws Exception {
    final String account = sampleI105(0x11);
    final String nonCanonical = account + "@banka.dataspace";

    expectIllegalArgument(() -> GrantRoleInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(() -> RevokeRoleInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(() -> RegisterRoleInstruction.builder().setOwnerAccountId(nonCanonical));
    expectIllegalArgument(() -> CastPlainBallotInstruction.builder().setOwnerAccountId(nonCanonical));
    expectIllegalArgument(() -> TransferDomainInstruction.builder().setSourceAccountId(nonCanonical));
    expectIllegalArgument(() -> TransferDomainInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(
        () -> TransferAssetDefinitionInstruction.builder().setSourceAccountId(nonCanonical));
    expectIllegalArgument(
        () -> TransferAssetDefinitionInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(() -> TransferNftInstruction.builder().setSourceAccountId(nonCanonical));
    expectIllegalArgument(() -> TransferNftInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(() -> TransferRwaInstruction.builder().setSourceAccountId(nonCanonical));
    expectIllegalArgument(() -> TransferRwaInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(() -> ForceTransferRwaInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(() -> TransferAssetInstruction.builder().setDestinationAccountId(nonCanonical));
    expectIllegalArgument(() -> RegisterAccountInstruction.builder().setAccountId(nonCanonical));
    final MultisigMemberPayload member = new MultisigMemberPayload(1, 1, TestEd25519Keys.publicKey(0x11));
    final MultisigSpec spec =
        new MultisigSpec(MultisigPolicyPayload.of(1, 1, java.util.Collections.singletonList(member)), 1);
    expectIllegalArgument(() -> new MultisigRegisterInstruction(nonCanonical, spec));
    final java.util.Map<String, String> args = new java.util.LinkedHashMap<>(
        new MultisigRegisterInstruction(spec.accountAddress.toI105Default(), spec).getArguments());
    args.put("spec.policy.members.0.public_key", nonCanonical);
    expectIllegalArgument(() -> MultisigRegisterInstruction.fromArguments(args));
  }

  @Test
  public void accountTargetInstructionsRejectDomainSuffixedLiterals() throws Exception {
    final String account = sampleI105(0x22);
    final String nonCanonical = account + "@banka.dataspace";

    expectIllegalArgument(() -> SetKeyValueInstruction.builder().setAccountId(nonCanonical));
    expectIllegalArgument(() -> RemoveKeyValueInstruction.builder().setAccountId(nonCanonical));
    expectIllegalArgument(() -> UnregisterInstruction.builder().setAccountId(nonCanonical));
  }

  @Test
  public void uaidPortfolioQueryUsesOnlyExactAssetId() {
    final String asset = "61CtjvNd9T3THAR65GsMVHr82Bjc";
    final UaidPortfolioQuery query = UaidPortfolioQuery.builder().setAssetId(asset).build();
    final String normalizedAsset = query.toQueryParameters().get("asset_id");
    assert asset.equals(normalizedAsset) : "asset_id must be preserved";
    assert query.toQueryParameters().size() == 1 : "only asset_id may be emitted";

    expectIllegalArgument(() -> UaidPortfolioQuery.builder().setAssetId(" " + asset));
    expectIllegalArgument(() -> UaidPortfolioQuery.builder().setAssetId(asset + " "));
  }

  @Test
  public void connectApprovePreimageRejectsDomainSuffix() throws Exception {
    final byte[] sessionId = fill(0x10, 32);
    final byte[] appPublic = fill(0x20, 1184);
    final byte[] walletPublic = fill(0x30, 1088);
    final byte[] relayAuth = fill(0x55, 32);
    final String account = sampleI105(0x44);
    final byte[] accountKey =
        org.hyperledger.iroha.sdk.connect.ConnectCrypto.accountPublicKeyFrame(
            org.hyperledger.iroha.sdk.crypto.SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x44));

    final byte[] preimage =
        ConnectCrypto.buildApprovePreimage(
            TestNetworkIds.canonical(),
            sessionId,
            appPublic,
            walletPublic,
            account,
            accountKey,
            null,
            null,
            relayAuth);
    final ByteBuffer preimageReader = ByteBuffer.wrap(preimage).order(ByteOrder.LITTLE_ENDIAN);
    assert "iroha-connect|approve|v1".equals(readTaggedUtf8(preimageReader, "domain"))
        : "preimage domain mismatch";
    assert "ml-kem-768".equals(readTaggedUtf8(preimageReader, "kem")) : "KEM mismatch";
    assert Arrays.equals(TestNetworkIds.canonical().bytes(), readTagged(preimageReader, "network_id"))
        : "preimage network id mismatch";
    assert readTagged(preimageReader, "constraints").length == 32
        : "preimage constraints hash mismatch";
    assert Arrays.equals(sessionId, readTagged(preimageReader, "sid"))
        : "preimage session id mismatch";
    assert Arrays.equals(appPublic, readTagged(preimageReader, "app_pk"))
        : "preimage app key mismatch";
    assert Arrays.equals(walletPublic, readTagged(preimageReader, "wallet_ct"))
        : "preimage wallet key mismatch";
    assert account.equals(readTaggedUtf8(preimageReader, "account_id"))
        : "preimage account mismatch";
    assert Arrays.equals(accountKey, readTagged(preimageReader, "account_public_key"))
        : "preimage account key mismatch";
    assert Arrays.equals(relayAuth, readTagged(preimageReader, "relay_auth"))
        : "preimage relay auth mismatch";
    assert !preimageReader.hasRemaining() : "preimage has unexpected trailing fields";

    try {
      ConnectCrypto.buildApprovePreimage(
          TestNetworkIds.canonical(),
          sessionId,
          appPublic,
          walletPublic,
          account + "@banka.dataspace",
          accountKey,
          null,
          null,
          relayAuth);
      throw new AssertionError("expected ConnectProtocolException");
    } catch (final ConnectProtocolException expected) {
      assert expected.getMessage().contains("canonical I105 encoded")
          : "unexpected error: " + expected.getMessage();
    }
  }

  private static void expectIllegalArgument(final Runnable op) {
    try {
      op.run();
      throw new AssertionError("expected IllegalArgumentException");
    } catch (final IllegalArgumentException expected) {
      // expected
    }
  }

  private static byte[] fill(final int value, final int size) {
    final byte[] out = new byte[size];
    Arrays.fill(out, (byte) value);
    return out;
  }

  private static String readTaggedUtf8(final ByteBuffer reader, final String expectedTag) {
    return new String(readTagged(reader, expectedTag), StandardCharsets.UTF_8);
  }

  private static byte[] readTagged(final ByteBuffer reader, final String expectedTag) {
    final int tagLength = Short.toUnsignedInt(reader.getShort());
    final byte[] tagBytes = new byte[tagLength];
    reader.get(tagBytes);
    final String tag = new String(tagBytes, StandardCharsets.UTF_8);
    assert expectedTag.equals(tag) : "expected tag " + expectedTag + " got " + tag;
    final long valueLength = reader.getLong();
    assert valueLength <= Integer.MAX_VALUE : "tagged value too large";
    final byte[] value = new byte[Math.toIntExact(valueLength)];
    reader.get(value);
    return value;
  }

  private static String sampleI105(final int fill) throws Exception {
    return AccountAddress.fromAccount(TestEd25519Keys.publicKey(fill), "ed25519")
        .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT);
  }
}
