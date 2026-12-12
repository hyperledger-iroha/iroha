package org.hyperledger.iroha.android.nexus;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Arrays;
import java.util.Collections;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters;
import org.bouncycastle.crypto.signers.Ed25519Signer;
import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.android.alias.AccountFaucetClaimV1;
import org.hyperledger.iroha.android.alias.AccountFaucetPolicyV1;
import org.hyperledger.iroha.android.alias.AccountFaucetPreparedTransactionV1;
import org.hyperledger.iroha.android.alias.AccountOnboardingCurrentStateV1;
import org.hyperledger.iroha.android.alias.AccountOnboardingPlanReceiptV1;
import org.hyperledger.iroha.android.alias.AccountOnboardingPlanRequestV1;
import org.hyperledger.iroha.android.alias.AccountOnboardingPrepareResponseV1;
import org.hyperledger.iroha.android.alias.AccountOnboardingPreparedTransactionV1;
import org.hyperledger.iroha.android.alias.AccountOnboardingProofRequiredPrepareResponseV1;
import org.hyperledger.iroha.android.alias.PreparedTransactionSubmitResponseV1;
import org.hyperledger.iroha.android.alias.PreparedOperationBindingV1;
import org.hyperledger.iroha.android.client.ClientResponse;
import org.hyperledger.iroha.android.client.IrohaClient;
import org.hyperledger.iroha.android.client.JsonParser;
import org.hyperledger.iroha.android.client.PipelineStatusOptions;
import org.hyperledger.iroha.android.client.ToriiCanonicalRequestAuth;
import org.hyperledger.iroha.android.crypto.IrohaHash;
import org.hyperledger.iroha.android.model.FeePaymentIntent;
import org.hyperledger.iroha.android.model.NetworkId;
import org.hyperledger.iroha.android.numeric.NumericV1;
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm;
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter;
import org.hyperledger.iroha.sdk.tx.norito.SignedTransactionEncoder;
import org.hyperledger.iroha.sdk.tx.AuthorityWitness;
import org.hyperledger.iroha.sdk.tx.SignedTransaction;
import org.hyperledger.iroha.sdk.tx.SignedTransactionHasher;
import org.junit.Test;

public final class NexusAppClientTest {

  private static final String ASSET_DEFINITION_ID = "7EAD8EFYUx1aVKZPUU1fyKvr8dF1";
  private static final byte[] SIGNING_PRIVATE_KEY_SEED = filled(0x11, 32);
  private static final byte[] PUBLIC_KEY =
      new Ed25519PrivateKeyParameters(SIGNING_PRIVATE_KEY_SEED, 0)
          .generatePublicKey()
          .getEncoded();
  private static final byte[] WALLET_SIGNATURE = fixtureExpectedBytes("wallet_signature_hex");
  private static final FeePaymentIntent TEST_FEE_PAYMENT =
      FeePaymentIntent.authority(Collections.emptyList());
  private static final NetworkId TEST_NETWORK_ID =
      NetworkId.parse(
          "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0");
  private static final String ACCOUNT_ID =
      "sorauﾛ1PｸCｶrﾑhyﾜｴﾄhｳﾔSqP2GFGﾗヱﾐｹﾇﾏzﾍｵﾐMﾇﾖﾄksJヱRRJXVB";
  private static final String DESTINATION_ACCOUNT_ID =
      "sorauﾛ1Prﾇuﾉﾉ4ﾒdﾛﾑｲﾄn5tﾆﾒrsR9ﾋ2Gｷ7gWeFzyﾁﾋﾁAHﾌTJQQ4L";

  @Test
  public void transferInputRequiresCanonicalQuantityStrings() {
    for (final String quantity : new String[] {" ", "+1", "01", "1e0", "-1", "1.0", "1.2300"}) {
      boolean threw = false;
      try {
        NexusTransferInput.builder()
            .sourceAssetId("asset")
            .quantity(quantity)
            .destinationAccountId(DESTINATION_ACCOUNT_ID)
            .feePayment(TEST_FEE_PAYMENT)
            .build();
      } catch (final IllegalArgumentException expected) {
        threw = true;
      }
      assertTrue("noncanonical quantity was accepted: " + quantity, threw);
    }

    assertEquals(
        "1.25",
        NexusTransferInput.builder()
            .sourceAssetId("asset")
            .quantity(NumericV1.QuantityValue.parseCanonical("1.25"))
            .destinationAccountId(DESTINATION_ACCOUNT_ID)
            .feePayment(TEST_FEE_PAYMENT)
            .build()
            .quantity());
  }

  @Test
  public void transferWithWalletBuildsSignsSubmitsAndWaits() {
    final FakeConnect connect = new FakeConnect();
    final FakeToriiClient torii = new FakeToriiClient();
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, "sample-app", null, null, null, PUBLIC_KEY, Collections.emptyMap()),
            connect,
            null,
            torii);

    final NexusConnectSession session =
        client.startConnect(
            new NexusConnectOptions(
                Collections.emptySet(), "sora://wallet/connect", null, Collections.emptyMap()));
    final NexusApprovedAccount approved = client.awaitApproval(session);
    assertEquals(ACCOUNT_ID, approved.accountId());
    assertNotNull(approved.session());

    final NexusTransferReceipt receipt =
        client.transferWithWallet(approved.session(), sampleInput(), new NexusFinalizeOptions());

    @SuppressWarnings("unchecked")
    final Map<String, Object> finalStatus =
        (Map<String, Object>) receipt.finalStatus().get("status");
    assertEquals("Applied", finalStatus.get("kind"));
    assertEquals(receipt.transactionHashHex(), torii.submittedHash);
    assertEquals(receipt.transactionHashHex(), SignedTransactionHasher.hashHex(receipt.signedTransaction()));
    assertArrayEquals(
        PUBLIC_KEY,
        ((AuthorityWitness.Single) receipt.signedTransaction().authorityWitness()).key());
    assertArrayEquals(connect.signature, receipt.signedTransaction().signature());
    assertNotNull(connect.lastSignable);
    assertTrue(connect.lastSignable.payloadBytes().length > 0);
    expectIllegalArgument(
        () ->
            new NexusTransferReceipt(
                "aa".repeat(32),
                receipt.signedTransaction(),
                receipt.submission(),
                receipt.finalStatus()));
    final String wrongMarkedHash =
        (receipt.transactionHashHex().charAt(0) == '0' ? "1" : "0")
            + receipt.transactionHashHex().substring(1);
    expectIllegalArgument(
        () ->
            new NexusTransferReceipt(
                wrongMarkedHash,
                receipt.signedTransaction(),
                receipt.submission(),
                receipt.finalStatus()));
  }

  @Test
  public void buildTransferDraftFailsClosedWithoutSigningPublicKey() {
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, ACCOUNT_ID, null, Collections.emptyMap()));

    final NexusAppError error =
        expectNexusError(() -> client.buildTransferDraft(sampleInput()));

    assertEquals("missing_signing_public_key", error.code());
  }

  @Test
  public void buildTransferDraftMatchesSharedFixturePayload() throws Exception {
    checkSharedTransfer(loadNexusFixture(), "ed25519");
    checkSharedTransfer(loadFixture("fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json"), "ml-dsa");
  }

  private static void checkSharedTransfer(final Map<String, Object> fixture, final String algorithm) throws Exception {
    final Map<String, Object> transfer = asMap(fixture.get("transfer_input"));
    final Map<String, Object> expected = asMap(fixture.get("expected"));
    final Map<String, Object> connect = asMap(fixture.get("connect"));
    final Map<String, Object> approval = asMap(connect.get("approval_frame"));
    final int chainDiscriminant = number(transfer, "account_chain_discriminant").intValue();
    final String authority = string(transfer, "authority");
    final String destination = string(transfer, "destination_account_id");
    final String sourceAssetId = string(transfer, "source_asset_id");
    final byte[] signingPublicKey =
        hexToBytes(string(approval, "signing_public_key_hex"));
    for (final String account :
        new String[] {
          authority,
          destination,
          sourceAssetId.substring(
              sourceAssetId.indexOf('#') + 1,
              sourceAssetId.indexOf('#', sourceAssetId.indexOf('#') + 1) < 0
                  ? sourceAssetId.length()
                  : sourceAssetId.indexOf('#', sourceAssetId.indexOf('#') + 1))
        }) {
      assertEquals(
          account,
          AccountAddress.parseEncodedIgnoringCurveSupport(account, chainDiscriminant)
              .toI105(chainDiscriminant));
    }
    @SuppressWarnings("unchecked")
    final Map<String, String> metadata =
        (Map<String, String>) (Map<?, ?>) asMap(transfer.get("metadata"));
    final NexusTransferInput fixtureInput =
        NexusTransferInput.builder()
            .sourceAssetId(sourceAssetId)
            .quantity(string(transfer, "quantity"))
            .destinationAccountId(destination)
            .feePayment(TEST_FEE_PAYMENT)
            .creationTimeMs(number(transfer, "creation_time_ms").longValue())
            .ttlMs(number(transfer, "ttl_ms").longValue())
            .nonce(number(transfer, "nonce").longValue())
            .metadata(metadata)
            .build();
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                NetworkId.parse(string(transfer, "network_id")),
                string(connect, "chain_id"),
                chainDiscriminant,
                null,
                null,
                null,
                authority,
                signingPublicKey,
                Collections.emptyMap()),
            new SignatureConnect(hexToBytes(string(expected, "wallet_signature_hex")), algorithm),
            new NoritoJavaCodecAdapter(chainDiscriminant),
            new FakeToriiClient());

    final NexusTransferDraft draft = client.buildTransferDraft(fixtureInput);
    final byte[] fixtureSignature = hexToBytes(string(expected, "wallet_signature_hex"));
    final SignedTransaction signed =
        SignedTransaction.builder()
            .setEncodedPayload(draft.signable().payloadBytes())
            .setSignature(fixtureSignature)
            .setAuthorityWitness(
                AuthorityWitness.single(SigningAlgorithm.ED25519, signingPublicKey))
            .setSchemaName(new NoritoJavaCodecAdapter(chainDiscriminant).schemaName())
            .build();

    assertEquals(string(expected, "payload_hash_hex"), draft.signable().payloadHashHex());
    assertArrayEquals(hexToBytes(string(expected, "payload_bytes_hex")), draft.signable().payloadBytes());
    assertEquals(algorithm, draft.signable().signatureAlgorithm());
    final NexusWalletSignature response = client.requestSignature(new NexusConnectSession("s1", "sora://wallet/connect"), draft.signable());
    final NexusTransferReceipt receipt = client.finalizeAndSubmit(draft.signable(), response, new NexusFinalizeOptions(false, null));
    assertEquals(string(expected, "signed_transaction_hash_hex"), SignedTransactionHasher.hashHex(signed));
    assertEquals(receipt.transactionHashHex(), SignedTransactionHasher.hashHex(signed));
    if ("ml-dsa".equals(algorithm)) {
      final Map<String, Object> other = asMap(loadNexusFixture().get("expected"));
      final NexusSignableTransaction substituted = new NexusSignableTransaction(
          hexToBytes(string(other, "payload_bytes_hex")), string(other, "payload_hash_hex"),
          authority, signingPublicKey, algorithm);
      assertEquals("approval_account_mismatch", expectNexusError(() ->
          client.requestSignature(new NexusConnectSession("s1", "sora://wallet/connect"), substituted)).code());
      assertArrayEquals(hexToBytes(string(expected, "signed_transaction_versioned_hex")),
          SignedTransactionEncoder.encodeVersioned(receipt.signedTransaction()));
      assertEquals("unsupported_signature_algorithm", expectNexusError(() -> client.finalizeAndSubmit(
          draft.signable(), new NexusWalletSignature(fixtureSignature, "ed25519"), new NexusFinalizeOptions(false, null))).code());
    } else {
      assertTrue(verifyPayloadSignature(signingPublicKey, draft.signable().payloadBytes(), fixtureSignature));
      assertEquals(Arrays.asList("Submitted", "Applied"), expected.get("status_sequence"));
    }
  }

  @Test
  public void nexusFacadeRejectsWrongChainTransferAndApprovalAccounts()
      throws Exception {
    final Map<String, Object> fixture = loadNexusFixture();
    final Map<String, Object> transfer = asMap(fixture.get("transfer_input"));
    final Map<String, Object> connect = asMap(fixture.get("connect"));
    final Map<String, Object> approval = asMap(connect.get("approval_frame"));
    final int fixtureChain = number(transfer, "account_chain_discriminant").intValue();
    final String authority = string(transfer, "authority");
    final String destination = string(transfer, "destination_account_id");
    final byte[] signingPublicKey =
        hexToBytes(string(approval, "signing_public_key_hex"));
    final String wrongChainDestination =
        AccountAddress.parseEncodedIgnoringCurveSupport(destination, fixtureChain)
            .toI105(fixtureChain + 1);
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                NetworkId.parse(string(transfer, "network_id")),
                string(connect, "chain_id"),
                fixtureChain,
                null,
                null,
                null,
                authority,
                signingPublicKey,
                Collections.emptyMap()));

    final NexusAppError transferError =
        expectNexusError(
            () ->
                client.buildTransferDraft(
                    NexusTransferInput.builder()
                        .sourceAssetId(string(transfer, "source_asset_id"))
                        .quantity(string(transfer, "quantity"))
                        .destinationAccountId(wrongChainDestination)
                        .feePayment(TEST_FEE_PAYMENT)
                        .build()));
    assertEquals("invalid_account_id", transferError.code());

    final NexusAppError scopeError =
        expectNexusError(
            () ->
                client.buildTransferDraft(
                    NexusTransferInput.builder()
                        .sourceAssetId(string(transfer, "source_asset_id") + "#dataspace:01")
                        .quantity(string(transfer, "quantity"))
                        .destinationAccountId(destination)
                        .feePayment(TEST_FEE_PAYMENT)
                        .build()));
    assertEquals("invalid_account_id", scopeError.code());

    final String wrongChainAuthority =
        AccountAddress.parseEncodedIgnoringCurveSupport(authority, fixtureChain)
            .toI105(fixtureChain + 1);
    final NexusAppClient approvalClient =
        new NexusAppClient(
            new NexusAppConfig(
                NetworkId.parse(string(transfer, "network_id")),
                string(connect, "chain_id"),
                fixtureChain),
            new ApprovalConnect(
                new NexusApprovedAccount(wrongChainAuthority, signingPublicKey)),
            null,
            null);
    final NexusAppError approvalError =
        expectNexusError(
            () ->
                approvalClient.awaitApproval(
                    new NexusConnectSession(
                        "wrong-chain", "sora://wallet/connect?session=wrong-chain")));
    assertEquals("invalid_account_id", approvalError.code());
  }

  @Test
  public void finalizeAndSubmitAcceptsExplicitEd25519SignatureAlgorithm() {
    final FakeToriiClient torii = new FakeToriiClient();
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, ACCOUNT_ID, PUBLIC_KEY, Collections.emptyMap()),
            null,
            null,
            torii);
    final NexusTransferDraft draft = client.buildTransferDraft(sampleInput());
    final NexusSignableTransaction signable =
        new NexusSignableTransaction(
            draft.signable().payloadBytes(),
            draft.signable().payloadHashHex(),
            draft.signable().authority(),
            draft.signable().signingPublicKey(),
            "ed25519");
    final byte[] walletSignature = signPayload(signable.payloadBytes());

    final NexusTransferReceipt receipt =
        client.finalizeAndSubmit(
            signable,
            new NexusWalletSignature(walletSignature, "ed25519"),
            new NexusFinalizeOptions(false, null));

    assertEquals(receipt.transactionHashHex(), torii.submittedHash);
    assertEquals(receipt.transactionHashHex(), SignedTransactionHasher.hashHex(receipt.signedTransaction()));
    assertArrayEquals(walletSignature, receipt.signedTransaction().signature());
    assertArrayEquals(
        PUBLIC_KEY,
        ((AuthorityWitness.Single) receipt.signedTransaction().authorityWitness()).key());
  }

  @Test
  public void finalizeAndSubmitRejectsUnsupportedSignatureAlgorithm() {
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, ACCOUNT_ID, PUBLIC_KEY, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient());
    final NexusTransferDraft draft = client.buildTransferDraft(sampleInput());

    for (final String algorithm :
        new String[] {
          "ed25519 ",
          " ed25519",
          "\ted25519",
          "ed25519\n",
          "ed25519\u00A0",
          "0",
          "0 ",
          " 0",
          "\t0",
          "00",
          "\uFF10",
          "secp256k1",
          "ed\t25519",
          "ed" + (char) 0 + "25519",
          "ed" + (char) 0x001F + "25519",
          "ed" + (char) 0x007F + "25519",
          "ed\u200B25519",
          "\u0435d25519",
          "ed\uFF0D25519",
          "ED25519",
          "Ed25519",
          " ED25519 ",
        }) {
      final NexusAppError error =
          expectNexusError(
              () ->
                  client.finalizeAndSubmit(
                      draft.signable(), new NexusWalletSignature(filled(0x07, 64), algorithm)));

      assertEquals("unsupported_signature_algorithm", error.code());
    }

    for (final String algorithm :
        new String[] {
          "ed25519 ",
          " ed25519",
          "0",
          "0 ",
          " 0",
          "00",
          "ED25519",
          "ed" + (char) 0 + "25519",
          "ed\u200B25519",
          "\u0435d25519",
        }) {
      final NexusAppError signableError =
          expectNexusError(
              () ->
                  client.finalizeAndSubmit(
                      new NexusSignableTransaction(
                          draft.signable().payloadBytes(),
                          draft.signable().payloadHashHex(),
                          draft.signable().authority(),
                          draft.signable().signingPublicKey(),
                          algorithm),
                      new NexusWalletSignature(WALLET_SIGNATURE, "ed25519")));

      assertEquals("unsupported_signature_algorithm", signableError.code());
    }
  }

  @Test
  public void requestSignatureRejectsUnsupportedAlgorithmsAtTransportBoundary() {
    final NexusConnectSession session =
        new NexusConnectSession(
            "session-1",
            "sora://wallet/connect?session=session-1",
            null,
            null,
            null,
            ACCOUNT_ID,
            PUBLIC_KEY,
            Collections.emptyMap());
    final NexusSignableTransaction signable = new NexusAppClient(
        new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT,
            null, null, null, ACCOUNT_ID, PUBLIC_KEY, Collections.emptyMap()))
        .buildTransferDraft(sampleInput()).signable();

    for (final String algorithm :
        new String[] {"ed25519 ", " 0", "ED25519", "ed\u200B25519"}) {
      final SignatureConnect connect = new SignatureConnect(WALLET_SIGNATURE);
      final NexusAppClient client =
          new NexusAppClient(
              new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
              connect,
              null,
              null);
      final NexusSignableTransaction badSignable =
          new NexusSignableTransaction(
              signable.payloadBytes(),
              signable.payloadHashHex(),
              signable.authority(),
              signable.signingPublicKey(),
              algorithm);

      final NexusAppError error = expectNexusError(() -> client.requestSignature(session, badSignable));

      assertEquals("unsupported_signature_algorithm", error.code());
      assertEquals(null, connect.lastSignable);
    }

    for (final String algorithm :
        new String[] {"ed25519 ", " 0", "\uFF10", "ed" + (char) 0 + "25519", "\u0435d25519"}) {
      final SignatureConnect connect = new SignatureConnect(WALLET_SIGNATURE, algorithm);
      final NexusAppClient client =
          new NexusAppClient(
              new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
              connect,
              null,
              null);

      final NexusAppError error = expectNexusError(() -> client.requestSignature(session, signable));

      assertEquals("unsupported_signature_algorithm", error.code());
      assertNotNull(connect.lastSignable);
    }
  }

  @Test
  public void awaitApprovalBindsEachSingleControllerToItsSuppliedKey() throws Exception {
    final Map<String, Object> fixture = loadFixture("fixtures/account/multisig_wire_v1.json");
    final NexusConnectSession session = new NexusConnectSession("session-1", "sora://wallet/connect");
    final NexusAppConfig config = new NexusAppConfig(TEST_NETWORK_ID, "test-chain", 753);
    for (final Object item : (Iterable<?>) fixture.get("positive")) {
      final Map<String, Object> entry = asMap(item);
      final String account = string(entry, "i105");
      if (entry.get("policy") != null) {
        if ("weighted-two".equals(entry.get("name"))) {
          final NexusAppClient client = new NexusAppClient(config,
              new ApprovalConnect(new NexusApprovedAccount(account, new byte[32])), null, null);
          assertEquals("missing_signing_public_key", expectNexusError(() -> client.awaitApproval(session)).code());
        }
        continue;
      }
      final byte[] canonical = hexToBytes(string(entry, "canonical_address_hex"));
      final byte[] key = Arrays.copyOfRange(canonical, canonical[1] == 2 ? 5 : 4, canonical.length);
      final NexusAppClient client = new NexusAppClient(config,
          new ApprovalConnect(new NexusApprovedAccount(account, key)), null, null);
      assertArrayEquals(string(entry, "name"), key, client.awaitApproval(session).signingPublicKey());
      if ("ml-dsa".equals(entry.get("name"))) {
        final byte[] replacement = key.clone();
        replacement[0] ^= 1;
        final NexusAppClient wrongKey = new NexusAppClient(config,
            new ApprovalConnect(new NexusApprovedAccount(account, replacement)), null, null);
        assertEquals("approval_account_mismatch", expectNexusError(() -> wrongKey.awaitApproval(session)).code());
      }
    }
  }

  @Test
  public void awaitApprovalRejectsMissingAccountAndSigningKey() {
    final NexusAppClient missingAccount =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            new ApprovalConnect(new NexusApprovedAccount("", null)),
            null,
            null);

    final NexusAppError missingAccountError =
        expectNexusError(
            () -> missingAccount.awaitApproval(new NexusConnectSession("session-1", "sora://wallet/connect")));
    assertEquals("approval_missing_account", missingAccountError.code());

    final NexusAppClient missingKey =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            new ApprovalConnect(new NexusApprovedAccount(ACCOUNT_ID, null)),
            null,
            null);

    final NexusAppError missingKeyError =
        expectNexusError(
            () -> missingKey.awaitApproval(new NexusConnectSession("session-1", "sora://wallet/connect")));
    assertEquals("missing_signing_public_key", missingKeyError.code());

    final NexusAppClient invalidKey =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            new ApprovalConnect(new NexusApprovedAccount(ACCOUNT_ID, filled(0x01, 31))),
            null,
            null);

    final NexusAppError invalidKeyError =
        expectNexusError(
            () -> invalidKey.awaitApproval(new NexusConnectSession("session-1", "sora://wallet/connect")));
    assertEquals("invalid_signing_public_key", invalidKeyError.code());

    final NexusAppClient mixedTorsionKey =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            new ApprovalConnect(new NexusApprovedAccount(ACCOUNT_ID, filled(0x11, 32))),
            null,
            null);

    final NexusAppError mixedTorsionError =
        expectNexusError(
            () ->
                mixedTorsionKey.awaitApproval(
                    new NexusConnectSession("session-1", "sora://wallet/connect")));
    assertEquals("invalid_signing_public_key", mixedTorsionError.code());
  }

  @Test
  public void awaitApprovalRejectsFixtureKeyAndSessionSubstitution() throws Exception {
    final Map<String, Object> fixture = loadNexusFixture();
    final Map<String, Object> connectFixture = asMap(fixture.get("connect"));
    final Map<String, Object> transferFixture = asMap(fixture.get("transfer_input"));
    final int chainDiscriminant =
        number(transferFixture, "account_chain_discriminant").intValue();
    final NexusConnectSession callerSession =
        new NexusConnectSession(
            string(connectFixture, "sid"), string(connectFixture, "wallet_launch_uri"));

    final Map<String, Object> keyCase =
        errorCase(fixture, "approval signing key mismatch");
    final Map<String, Object> keyApproval = asMap(keyCase.get("approval_frame"));
    final NexusAppClient keyClient =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID,
                string(connectFixture, "chain_id"),
                chainDiscriminant),
            new ApprovalConnect(
                new NexusApprovedAccount(
                    string(keyApproval, "account_id"),
                    hexToBytes(string(keyApproval, "signing_public_key_hex")))),
            null,
            null);
    final NexusAppError keyError =
        expectNexusError(() -> keyClient.awaitApproval(callerSession));
    assertEquals(string(keyCase, "expected_code"), keyError.code());

    final Map<String, Object> sessionCase =
        errorCase(fixture, "approval session substitution");
    final Map<String, Object> sessionApproval = asMap(sessionCase.get("approval_frame"));
    final Map<String, Object> substituted = asMap(sessionApproval.get("session"));
    final NexusAppClient sessionClient =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID,
                string(connectFixture, "chain_id"),
                chainDiscriminant),
            new ApprovalConnect(
                new NexusApprovedAccount(
                    string(sessionApproval, "account_id"),
                    hexToBytes(string(sessionApproval, "signing_public_key_hex")),
                    new NexusConnectSession(
                        string(substituted, "sid"),
                        string(substituted, "wallet_launch_uri")))),
            null,
            null);
    final NexusAppError sessionError =
        expectNexusError(() -> sessionClient.awaitApproval(callerSession));
    assertEquals(string(sessionCase, "expected_code"), sessionError.code());
    assertEquals(string(connectFixture, "sid"), callerSession.sessionId());
    assertEquals(
        string(connectFixture, "wallet_launch_uri"), callerSession.walletLaunchUri());
  }

  @Test
  public void transferWithWalletRejectsAuthorityMismatchBeforeSigning() {
    final FakeConnect connect = new FakeConnect();
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, PUBLIC_KEY, Collections.emptyMap()),
            connect,
            null,
            new FakeToriiClient());
    final NexusConnectSession session =
        new NexusConnectSession(
            "session-1",
            "sora://wallet/connect?session=session-1",
            null,
            null,
            null,
            ACCOUNT_ID,
            PUBLIC_KEY,
            Collections.emptyMap());

    final NexusAppError error =
        expectNexusError(
            () ->
                client.transferWithWallet(
                    session, sampleInput().toBuilder().authority(DESTINATION_ACCOUNT_ID).build()));

    assertEquals("approval_account_mismatch", error.code());
    assertEquals(null, connect.lastSignable);
  }

  @Test
  public void finalizeAndSubmitRejectsInvalidSignatureLength() {
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, ACCOUNT_ID, PUBLIC_KEY, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient());
    final NexusTransferDraft draft = client.buildTransferDraft(sampleInput());

    final NexusAppError error =
        expectNexusError(
            () -> client.finalizeAndSubmit(draft.signable(), new NexusWalletSignature(filled(0x07, 63), "ed25519")));

    assertEquals("invalid_signature", error.code());
  }

  @Test
  public void finalizeAndSubmitRejectsHashMismatchAndMapsSubmitStatusFailures() {
    final NexusAppClient draftClient =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, ACCOUNT_ID, PUBLIC_KEY, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient());
    final NexusTransferDraft draft = draftClient.buildTransferDraft(sampleInput());
    final NexusWalletSignature signature =
        new NexusWalletSignature(signPayload(draft.signable().payloadBytes()), "ed25519");

    final NexusAppClient mismatchClient =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient("f".repeat(64), null, null));
    final NexusAppError mismatchError =
        expectNexusError(() -> mismatchClient.finalizeAndSubmit(draft.signable(), signature));
    assertEquals("transaction_hash_mismatch", mismatchError.code());

    final NexusAppClient submitFailureClient =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient(null, new RuntimeException("down"), null));
    final NexusAppError submitError =
        expectNexusError(() -> submitFailureClient.finalizeAndSubmit(draft.signable(), signature));
    assertEquals("submit_failed", submitError.code());

    final NexusAppClient statusFailureClient =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient(null, null, new RuntimeException("timeout")));
    final NexusAppError statusError =
        expectNexusError(() -> statusFailureClient.finalizeAndSubmit(draft.signable(), signature));
    assertEquals("status_wait_failed", statusError.code());

    final NexusAppClient committedOnlyClient =
        new NexusAppClient(
            new NexusAppConfig(TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, null, null, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient(null, null, null, "Committed"));
    final NexusAppError committedOnlyError =
        expectNexusError(() -> committedOnlyClient.finalizeAndSubmit(draft.signable(), signature));
    assertEquals("status_wait_non_applied", committedOnlyError.code());
  }

  @Test
  public void finalizeAndSubmitRejectsValidSignatureBoundToDifferentPayloadBytes() {
    final FakeToriiClient torii = new FakeToriiClient();
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, ACCOUNT_ID, PUBLIC_KEY, Collections.emptyMap()),
            null,
            null,
            torii);
    final NexusTransferDraft draft = client.buildTransferDraft(sampleInput());
    final byte[] signature = signPayload(draft.signable().payloadBytes());
    final byte[] tamperedPayload = draft.signable().payloadBytes();
    tamperedPayload[tamperedPayload.length - 1] ^= 0x01;
    final NexusSignableTransaction tamperedSignable =
        new NexusSignableTransaction(
            tamperedPayload,
            draft.signable().payloadHashHex(),
            draft.signable().authority(),
            draft.signable().signingPublicKey(),
            draft.signable().signatureAlgorithm());

    final NexusAppError error =
        expectNexusError(
            () ->
                client.finalizeAndSubmit(
                    tamperedSignable, new NexusWalletSignature(signature, "ed25519")));

    assertEquals("invalid_signature", error.code());
    assertEquals(null, torii.submittedHash);
  }

  @Test
  public void finalizeAndSubmitRejectsInvalidSignatureBytes() {
    final NexusAppClient client =
        new NexusAppClient(
            new NexusAppConfig(
                TEST_NETWORK_ID, "test-chain", AccountAddress.DEFAULT_I105_DISCRIMINANT, null, null, null, ACCOUNT_ID, PUBLIC_KEY, Collections.emptyMap()),
            null,
            null,
            new FakeToriiClient());
    final NexusTransferDraft draft = client.buildTransferDraft(sampleInput());

    final NexusAppError error =
        expectNexusError(
            () -> client.finalizeAndSubmit(draft.signable(), new NexusWalletSignature(filled(0x07, 64), "ed25519")));

    assertEquals("invalid_signature", error.code());
  }

  private static NexusTransferInput sampleInput() {
    return NexusTransferInput.builder()
        .sourceAssetId(ASSET_DEFINITION_ID + "#" + ACCOUNT_ID)
        .quantity("12.34")
        .destinationAccountId(DESTINATION_ACCOUNT_ID)
        .feePayment(TEST_FEE_PAYMENT)
        .creationTimeMs(1_700_000_000_000L)
        .ttlMs(30_000L)
        .nonce(7)
        .metadata(Collections.singletonMap("purpose", "nexus-app-fixture"))
        .build();
  }

  private static Map<String, Object> loadNexusFixture() throws Exception {
    return loadFixture("fixtures/sdk/nexus_connect_transfer_v1.json");
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> loadFixture(final String path) throws Exception {
    Path cursor = Paths.get("").toAbsolutePath();
    while (cursor != null) {
      final Path candidate = cursor.resolve(path);
      if (Files.isRegularFile(candidate)) {
        return (Map<String, Object>)
            JsonParser.parse(new String(Files.readAllBytes(candidate), StandardCharsets.UTF_8));
      }
      cursor = cursor.getParent();
    }
    throw new AssertionError(path + " was not found");
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> asMap(final Object value) {
    return (Map<String, Object>) value;
  }

  private static String string(final Map<String, Object> map, final String key) {
    return (String) map.get(key);
  }

  private static Number number(final Map<String, Object> map, final String key) {
    return (Number) map.get(key);
  }

  private static Map<String, Object> errorCase(
      final Map<String, Object> fixture, final String name) {
    for (final Object candidate : (Iterable<?>) fixture.get("error_cases")) {
      final Map<String, Object> errorCase = asMap(candidate);
      if (name.equals(string(errorCase, "name"))) {
        return errorCase;
      }
    }
    throw new AssertionError("missing fixture error case: " + name);
  }

  private static byte[] fixtureExpectedBytes(final String key) {
    try {
      return hexToBytes(string(asMap(loadNexusFixture().get("expected")), key));
    } catch (final Exception ex) {
      throw new ExceptionInInitializerError(ex);
    }
  }

  private static byte[] signPayload(final byte[] payloadBytes) {
    final byte[] message = IrohaHash.prehash(payloadBytes);
    final Ed25519Signer signer = new Ed25519Signer();
    signer.init(true, new Ed25519PrivateKeyParameters(SIGNING_PRIVATE_KEY_SEED, 0));
    signer.update(message, 0, message.length);
    return signer.generateSignature();
  }

  private static boolean verifyPayloadSignature(
      final byte[] publicKey, final byte[] payloadBytes, final byte[] signature) {
    final byte[] message = IrohaHash.prehash(payloadBytes);
    final Ed25519Signer verifier = new Ed25519Signer();
    verifier.init(false, new org.bouncycastle.crypto.params.Ed25519PublicKeyParameters(publicKey, 0));
    verifier.update(message, 0, message.length);
    return verifier.verifySignature(signature);
  }

  private static byte[] hexToBytes(final String hex) {
    final byte[] bytes = new byte[hex.length() / 2];
    for (int i = 0; i < bytes.length; i++) {
      bytes[i] = (byte) Integer.parseInt(hex.substring(i * 2, i * 2 + 2), 16);
    }
    return bytes;
  }

  private static NexusAppError expectNexusError(final ThrowingRunnable runnable) {
    try {
      runnable.run();
    } catch (final NexusAppError ex) {
      return ex;
    }
    throw new AssertionError("expected NexusAppError");
  }

  private static void expectIllegalArgument(final ThrowingRunnable runnable) {
    try {
      runnable.run();
    } catch (final IllegalArgumentException expected) {
      return;
    }
    throw new AssertionError("expected IllegalArgumentException");
  }

  private static byte[] filled(final int value, final int size) {
    final byte[] bytes = new byte[size];
    Arrays.fill(bytes, (byte) value);
    return bytes;
  }

  private interface ThrowingRunnable {
    void run();
  }

  private static final class FakeConnect implements NexusConnectTransport {
    private byte[] signature;
    private NexusSignableTransaction lastSignable;

    @Override
    public NexusConnectSession startConnect(
        final NexusConnectOptions options, final NexusAppConfig config) {
      final String base =
          options.walletUriBase() == null ? "sora://wallet/connect" : options.walletUriBase();
      final String sessionId = options.sessionId() == null ? "session-1" : options.sessionId();
      return new NexusConnectSession(
          sessionId,
          base + "?session=" + sessionId,
          config.appId(),
          config.relayUrl(),
          options.node() == null ? config.node() : options.node(),
          null,
          null,
          Collections.emptyMap());
    }

    @Override
    public NexusApprovedAccount awaitApproval(
        final NexusConnectSession session, final NexusAppConfig config) {
      return new NexusApprovedAccount(ACCOUNT_ID, PUBLIC_KEY);
    }

    @Override
    public NexusWalletSignature requestSignature(
        final NexusConnectSession session,
        final NexusSignableTransaction signable,
        final NexusAppConfig config) {
      lastSignable = signable;
      assertEquals(NexusAppClient.SIGNATURE_ALGORITHM_ED25519, signable.signatureAlgorithm());
      signature = signPayload(signable.payloadBytes());
      return new NexusWalletSignature(signature, "ed25519");
    }
  }

  private static final class SignatureConnect implements NexusConnectTransport {
    private final byte[] signature;
    private final String algorithm;
    private NexusSignableTransaction lastSignable;

    private SignatureConnect(final byte[] signature) {
      this(signature, NexusAppClient.SIGNATURE_ALGORITHM_ED25519);
    }

    private SignatureConnect(final byte[] signature, final String algorithm) {
      this.signature = Arrays.copyOf(signature, signature.length);
      this.algorithm = algorithm;
    }

    @Override
    public NexusConnectSession startConnect(
        final NexusConnectOptions options, final NexusAppConfig config) {
      return new NexusConnectSession("session-1", "sora://wallet/connect?session=session-1");
    }

    @Override
    public NexusApprovedAccount awaitApproval(
        final NexusConnectSession session, final NexusAppConfig config) {
      return new NexusApprovedAccount(ACCOUNT_ID, PUBLIC_KEY);
    }

    @Override
    public NexusWalletSignature requestSignature(
        final NexusConnectSession session,
        final NexusSignableTransaction signable,
        final NexusAppConfig config) {
      lastSignable = signable;
      return new NexusWalletSignature(signature, algorithm);
    }
  }

  private static final class ApprovalConnect implements NexusConnectTransport {
    private final NexusApprovedAccount approval;

    private ApprovalConnect(final NexusApprovedAccount approval) {
      this.approval = approval;
    }

    @Override
    public NexusConnectSession startConnect(
        final NexusConnectOptions options, final NexusAppConfig config) {
      return new NexusConnectSession("session-1", "sora://wallet/connect?session=session-1");
    }

    @Override
    public NexusApprovedAccount awaitApproval(
        final NexusConnectSession session, final NexusAppConfig config) {
      return approval;
    }

    @Override
    public NexusWalletSignature requestSignature(
        final NexusConnectSession session,
        final NexusSignableTransaction signable,
        final NexusAppConfig config) {
      throw new AssertionError("signature request should not be called");
    }
  }

  private static final class FakeToriiClient implements IrohaClient {
    private final String responseHash;
    private final RuntimeException submitFailure;
    private final RuntimeException statusFailure;
    private final String statusKind;
    private String submittedHash;

    private FakeToriiClient() {
      this(null, null, null, "Applied");
    }

    private FakeToriiClient(
        final String responseHash,
        final RuntimeException submitFailure,
        final RuntimeException statusFailure) {
      this(responseHash, submitFailure, statusFailure, "Applied");
    }

    private FakeToriiClient(
        final String responseHash,
        final RuntimeException submitFailure,
        final RuntimeException statusFailure,
        final String statusKind) {
      this.responseHash = responseHash;
      this.submitFailure = submitFailure;
      this.statusFailure = statusFailure;
      this.statusKind = statusKind;
    }

    @Override
    public CompletableFuture<AccountOnboardingPlanReceiptV1> planSponsoredAccountOnboarding(
        final AccountOnboardingPlanRequestV1 request,
        final String onboardingToken,
        final String expectedAuthority,
        final NetworkId expectedNetworkId) {
      throw new AssertionError("account onboarding is not used by this test fake");
    }

    @Override
    public CompletableFuture<AccountOnboardingPrepareResponseV1>
        prepareSponsoredAccountOnboarding(
            final AccountOnboardingPlanRequestV1 request,
            final AccountOnboardingPlanReceiptV1 receipt,
            final PreparedOperationBindingV1 binding,
            final FeePaymentIntent feePayment,
            final String onboardingToken,
            final String expectedAuthority,
            final NetworkId expectedNetworkId) {
      throw new AssertionError("account onboarding is not used by this test fake");
    }

    @Override
    public CompletableFuture<AccountOnboardingCurrentStateV1>
        verifyAccountOnboardingCurrentState(
            final AccountOnboardingProofRequiredPrepareResponseV1 proofRequired,
            final AccountOnboardingPlanRequestV1 request,
            final AccountOnboardingPlanReceiptV1 receipt,
            final PreparedOperationBindingV1 binding,
            final String expectedAuthority,
            final NetworkId expectedNetworkId,
            final ToriiCanonicalRequestAuth canonicalAuth) {
      throw new AssertionError("account onboarding is not used by this test fake");
    }

    @Override
    public CompletableFuture<PreparedTransactionSubmitResponseV1>
        submitPreparedAccountOnboarding(
            final AccountOnboardingPlanRequestV1 request,
            final AccountOnboardingPreparedTransactionV1 prepared,
            final FeePaymentIntent expectedFeePayment,
            final String onboardingToken,
            final String expectedAuthority,
            final NetworkId expectedNetworkId) {
      throw new AssertionError("account onboarding is not used by this test fake");
    }

    @Override
    public CompletableFuture<AccountFaucetPreparedTransactionV1>
        prepareAccountFaucetTransaction(
            final AccountFaucetClaimV1 claim,
            final PreparedOperationBindingV1 binding,
            final FeePaymentIntent feePayment,
            final AccountFaucetPolicyV1 policy,
            final NetworkId expectedNetworkId) {
      throw new AssertionError("account faucet is not used by this test fake");
    }

    @Override
    public CompletableFuture<PreparedTransactionSubmitResponseV1>
        submitPreparedAccountFaucetTransaction(
            final AccountFaucetPreparedTransactionV1 prepared,
            final FeePaymentIntent expectedFeePayment,
            final AccountFaucetPolicyV1 policy,
            final NetworkId expectedNetworkId) {
      throw new AssertionError("account faucet is not used by this test fake");
    }

    @Override
    public CompletableFuture<ClientResponse> submitTransaction(final SignedTransaction transaction) {
      if (submitFailure != null) {
        final CompletableFuture<ClientResponse> failed = new CompletableFuture<>();
        failed.completeExceptionally(submitFailure);
        return failed;
      }
      submittedHash = SignedTransactionHasher.hashHex(transaction);
      return CompletableFuture.completedFuture(
          new ClientResponse(202, new byte[0], "accepted", responseHash == null ? submittedHash : responseHash));
    }

    @Override
    public CompletableFuture<Map<String, Object>> waitForTransactionStatus(
        final String hashHex, final PipelineStatusOptions options) {
      if (statusFailure != null) {
        final CompletableFuture<Map<String, Object>> failed = new CompletableFuture<>();
        failed.completeExceptionally(statusFailure);
        return failed;
      }
      final Map<String, Object> status =
          "Applied".equals(statusKind)
              ? Map.of("kind", statusKind, "block_height", 7)
              : Map.of("kind", statusKind);
      return CompletableFuture.completedFuture(
          Map.of(
              "hash", hashHex,
              "status", status,
              "scope", "global",
              "resolved_from", "Applied".equals(statusKind) ? "state" : "cache"));
    }
  }
}
