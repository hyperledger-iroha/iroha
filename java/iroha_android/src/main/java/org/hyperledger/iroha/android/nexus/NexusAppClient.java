package org.hyperledger.iroha.android.nexus;

import java.util.Arrays;
import java.util.Map;
import java.util.concurrent.CompletionException;
import java.util.function.Supplier;
import org.hyperledger.iroha.sdk.address.PublicKeyCodecKt;
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm;
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge;
import org.hyperledger.iroha.sdk.address.AccountAddress;
import org.hyperledger.iroha.sdk.address.AccountAddressException;
import org.hyperledger.iroha.sdk.address.SingleKeyPayload;
import org.hyperledger.iroha.android.client.ClientResponse;
import org.hyperledger.iroha.android.client.IrohaClient;
import org.hyperledger.iroha.android.client.TransactionFinality;
import org.hyperledger.iroha.sdk.crypto.Ed25519PublicKeyAdmission;
import org.hyperledger.iroha.android.crypto.IrohaHash;
import org.hyperledger.iroha.sdk.core.model.TransactionPayload;
import org.hyperledger.iroha.sdk.core.model.NetworkId;
import org.hyperledger.iroha.sdk.tx.norito.NoritoCodecAdapter;
import org.hyperledger.iroha.sdk.tx.norito.NoritoException;
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter;
import org.hyperledger.iroha.sdk.tx.AuthorityWitness;
import org.hyperledger.iroha.sdk.tx.SignedTransaction;
import org.hyperledger.iroha.sdk.tx.SignedTransactionHasher;

/** High-level SORA Nexus app facade for Connect wallet transfer flows. */
public final class NexusAppClient {

  public static final String SIGNATURE_ALGORITHM_ED25519 = "ed25519";

  private final NexusAppConfig config;
  private final NexusConnectTransport connectTransport;
  private final NoritoCodecAdapter codecAdapter;
  private final IrohaClient toriiClient;

  public NexusAppClient(final NexusAppConfig config) {
    this(
        config,
        null,
        new NoritoJavaCodecAdapter(
            java.util.Objects.requireNonNull(config, "config").chainDiscriminant()),
        null);
  }

  public NexusAppClient(
      final NexusAppConfig config,
      final NexusConnectTransport connectTransport,
      final NoritoCodecAdapter codecAdapter,
      final IrohaClient toriiClient) {
    this.config = java.util.Objects.requireNonNull(config, "config");
    this.connectTransport = connectTransport;
    this.codecAdapter =
        codecAdapter == null
            ? new NoritoJavaCodecAdapter(this.config.chainDiscriminant())
            : codecAdapter;
    this.toriiClient = toriiClient;
  }

  public NexusConnectSession startConnect() {
    return startConnect(new NexusConnectOptions());
  }

  public NexusConnectSession startConnect(final NexusConnectOptions options) {
    if (connectTransport == null) {
      throw new NexusAppError(
          "connect_transport_unavailable",
          "Connect transport is required to start a Nexus Connect session");
    }
    return connectTransport.startConnect(options == null ? new NexusConnectOptions() : options, config);
  }

  public NexusApprovedAccount awaitApproval(final NexusConnectSession session) {
    if (connectTransport == null) {
      throw new NexusAppError(
          "connect_transport_unavailable",
          "Connect transport is required to await wallet approval");
    }
    final NexusApprovedAccount approved = connectTransport.awaitApproval(session, config);
    if (approved.session() != null) {
      throw new NexusAppError(
          "approval_session_mismatch",
          "wallet approval must not replace the caller's Connect session");
    }
    if (approved.accountId().isBlank()) {
      throw new NexusAppError("approval_missing_account", "wallet approval did not include an account");
    }
    final String accountId =
        requireCanonicalAccountId(approved.accountId(), "wallet approval account");
    final String[] assertedAccounts = {
      config.authority(),
      session.approvedAccount(),
    };
    final String[] assertedContexts = {
      "configured authority", "Connect session approved account"
    };
    for (int i = 0; i < assertedAccounts.length; i++) {
      final String assertedAccount = assertedAccounts[i];
      if (assertedAccount != null) {
        requireCanonicalAccountId(assertedAccount, assertedContexts[i]);
      }
      if (assertedAccount != null && !assertedAccount.equals(accountId)) {
        throw new NexusAppError(
            "approval_account_mismatch",
            assertedContexts[i] + " does not match the wallet approval account");
      }
    }
    final byte[] publicKey =
        requireAccountSigningKey(
            accountId,
            "wallet approval account",
            approved.signingPublicKey(),
            session.signingPublicKey(),
            config.signingPublicKey()).getPublicKey();
    final NexusConnectSession approvedSession = session.withApproval(accountId, publicKey);
    return approved.withSessionAndKey(approvedSession, publicKey);
  }

  public NexusTransferDraft buildTransferDraft(final NexusTransferInput input) {
    final org.hyperledger.iroha.sdk.nexus.NexusAppConfig sdkConfig =
        new org.hyperledger.iroha.sdk.nexus.NexusAppConfig(
            NetworkId.fromBytes(config.networkId().bytes()), config.chainId(), config.chainDiscriminant(),
            config.appId(), config.relayUrl(), config.node(), config.authority(),
            config.signingPublicKey(), config.appMetadata());
    final org.hyperledger.iroha.sdk.nexus.NexusTransferInput sdkInput =
        new org.hyperledger.iroha.sdk.nexus.NexusTransferInput(
            input.sourceAssetId(), input.quantity(), input.destinationAccountId(),
            org.hyperledger.iroha.android.crypto.NativeSignerBridge.kotlinFeePayment(input.feePayment()),
            input.authority(), input.signingPublicKey(), input.creationTimeMs(), input.ttlMs(),
            input.nonce(), input.metadata());
    final org.hyperledger.iroha.sdk.nexus.NexusSignableTransaction draft;
    try {
      draft = new org.hyperledger.iroha.sdk.nexus.NexusAppClient(sdkConfig, null, codecAdapter)
          .buildTransferDraft(sdkInput).signable;
    } catch (final org.hyperledger.iroha.sdk.nexus.NexusAppError error) {
      throw new NexusAppError(error.code, error.getMessage(), error);
    }
    final NexusTransferInput normalized = input.toBuilder().authority(draft.authority)
        .signingPublicKey(draft.getSigningPublicKey()).build();
    return new NexusTransferDraft(normalized, new NexusSignableTransaction(
        draft.getPayloadBytes(), draft.payloadHashHex, draft.authority, draft.getSigningPublicKey(),
        draft.signatureAlgorithm));
  }

  public NexusWalletSignature requestSignature(
      final NexusConnectSession session, final NexusSignableTransaction signable) {
    if (connectTransport == null) {
      throw new NexusAppError(
          "connect_transport_unavailable",
          "Connect transport is required to request a wallet signature");
    }
    requireCanonicalAccountId(signable.authority(), "signable authority");
    if (config.authority() != null) {
      requireCanonicalAccountId(config.authority(), "configured authority");
    }
    if (session.approvedAccount() != null) {
      requireCanonicalAccountId(
          session.approvedAccount(), "Connect session approved account");
    }
    final String[] assertedAccounts = {config.authority(), session.approvedAccount()};
    final String[] assertedContexts = {
      "configured authority", "Connect session approved account"
    };
    for (int i = 0; i < assertedAccounts.length; i++) {
      if (assertedAccounts[i] != null && !assertedAccounts[i].equals(signable.authority())) {
        throw new NexusAppError(
            "approval_account_mismatch",
            assertedContexts[i] + " does not match the signable authority");
      }
    }
    final SingleKeyPayload controller = requireAccountSigningKey(
        signable.authority(),
        "signable authority",
        signable.signingPublicKey(),
        session.signingPublicKey(),
        config.signingPublicKey());
    final SigningAlgorithm algorithm = requireTransactionSigner(controller, signable);
    final NexusWalletSignature signature =
        connectTransport.requestSignature(session, signable, config);
    verifyWalletSignature(algorithm, signable, signature);
    return signature;
  }

  public NexusTransferReceipt finalizeAndSubmit(
      final NexusSignableTransaction signable, final NexusWalletSignature signature) {
    return finalizeAndSubmit(signable, signature, new NexusFinalizeOptions());
  }

  public NexusTransferReceipt finalizeAndSubmit(
      final NexusSignableTransaction signable,
      final NexusWalletSignature signature,
      final NexusFinalizeOptions options) {
    final SingleKeyPayload controller = requireAccountSigningKey(
        signable.authority(),
        "signable authority",
        signable.signingPublicKey(),
        config.signingPublicKey());
    final SigningAlgorithm algorithm = requireTransactionSigner(controller, signable);
    verifyWalletSignature(algorithm, signable, signature);
    final SignedTransaction signed = SignedTransaction.builder()
        .setEncodedPayload(signable.payloadBytes())
        .setSignature(signature.signature())
        .setAuthorityWitness(AuthorityWitness.single(algorithm, signable.signingPublicKey()))
        .setSchemaName(codecAdapter.schemaName())
        .build();
    final String transactionHashHex = SignedTransactionHasher.hashHex(signed);
    if (toriiClient == null) {
      throw new NexusAppError(
          "torii_client_unavailable",
          "Torii client is required to submit a signed Nexus transfer");
    }
    final ClientResponse submission =
        joinClientFuture(
            "submit_failed",
            "failed to submit signed transfer to Torii",
            () -> toriiClient.submitTransaction(signed).join());
    if (submission.hashHex().isPresent()
        && !submission.hashHex().get().equals(transactionHashHex)) {
      throw new NexusAppError(
          "transaction_hash_mismatch",
          "Torii returned transaction hash "
              + submission.hashHex().get()
              + " but local hash is "
              + transactionHashHex);
    }
    final Map<String, Object> finalStatus =
        options == null || options.waitForFinalStatus()
            ? joinClientFuture(
                "status_wait_failed",
                "failed while waiting for Torii pipeline status",
                () ->
                    toriiClient
                        .waitForTransactionStatus(
                            transactionHashHex,
                            options == null ? null : options.pipelineStatusOptions())
                        .join())
            : null;
    if (finalStatus != null) {
      try {
        TransactionFinality.requireApplied(finalStatus, transactionHashHex);
      } catch (final IllegalStateException error) {
        throw new NexusAppError(
            "status_wait_non_applied",
            "Torii status waiter returned without authoritative Applied execution finality",
            error);
      }
    }
    return new NexusTransferReceipt(transactionHashHex, signed, submission, finalStatus);
  }

  public NexusTransferReceipt transferWithWallet(
      final NexusConnectSession session, final NexusTransferInput input) {
    return transferWithWallet(session, input, new NexusFinalizeOptions());
  }

  public NexusTransferReceipt transferWithWallet(
      final NexusConnectSession session,
      final NexusTransferInput input,
      final NexusFinalizeOptions options) {
    final String[] accountInputs = {
      session.approvedAccount(), input.authority(), config.authority()
    };
    final String[] accountContexts = {
      "Connect session approved account", "transfer authority", "configured authority"
    };
    for (int i = 0; i < accountInputs.length; i++) {
      if (accountInputs[i] != null) {
        requireCanonicalAccountId(accountInputs[i], accountContexts[i]);
      }
    }
    final String authority = input.authority() != null
        ? input.authority()
        : session.approvedAccount() != null ? session.approvedAccount() : config.authority();
    if (authority == null || authority.isBlank()) {
      throw new NexusAppError("missing_authority", "transfer authority is required");
    }
    if (session.approvedAccount() != null
        && input.authority() != null
        && !session.approvedAccount().equals(input.authority())) {
      throw new NexusAppError(
          "approval_account_mismatch",
          "transfer authority does not match the approved wallet account");
    }
    final SingleKeyPayload controller =
        requireAccountSigningKey(
            authority,
            "transfer authority",
            input.signingPublicKey(),
            session.signingPublicKey(),
            config.signingPublicKey());
    final NexusTransferDraft draft =
        buildTransferDraft(input.toBuilder().authority(authority).signingPublicKey(controller.getPublicKey()).build());
    final NexusWalletSignature walletSignature = requestSignature(session, draft.signable());
    return finalizeAndSubmit(draft.signable(), walletSignature, options);
  }

  private String requireCanonicalAccountId(final String value, final String context) {
    if (!value.equals(value.trim())) {
      throw new NexusAppError(
          "invalid_account_id",
          context
              + " must be an exact canonical I105 account for chain discriminant "
              + config.chainDiscriminant());
    }
    final AccountAddress address;
    try {
      address =
          AccountAddress.parseEncoded(
              value, config.chainDiscriminant());
    } catch (final AccountAddressException error) {
      throw new NexusAppError(
          "invalid_account_id",
          context
              + " must be an exact canonical I105 account for chain discriminant "
              + config.chainDiscriminant(),
          error);
    }
    final String canonical;
    try {
      canonical = address.toI105(config.chainDiscriminant());
    } catch (final AccountAddressException error) {
      throw new NexusAppError(
          "invalid_account_id",
          context
              + " could not be rendered for chain discriminant "
              + config.chainDiscriminant(),
          error);
    }
    if (!canonical.equals(value)) {
      throw new NexusAppError(
          "invalid_account_id", context + " must use its exact canonical I105 representation");
    }
    return value;
  }

  private SingleKeyPayload requireAccountSigningKey(
      final String accountId, final String context, final byte[]... sources) {
    final AccountAddress address;
    try {
      address =
          AccountAddress.parseEncoded(
              requireCanonicalAccountId(accountId, context), config.chainDiscriminant());
    } catch (final NexusAppError error) {
      throw error;
    } catch (final AccountAddressException error) {
      throw new NexusAppError(
          "missing_signing_public_key", context + " must encode one signing-key controller", error);
    }
    final SingleKeyPayload controller;
    try {
      controller = address.singleKeyPayload();
    } catch (final AccountAddressException error) {
      throw new NexusAppError(
          "missing_signing_public_key", context + " must encode one signing-key controller", error);
    }
    if (controller == null) {
      throw new NexusAppError(
          "missing_signing_public_key", context + " must encode one signing-key controller");
    }
    final byte[] controllerKey = controller.getPublicKey();
    boolean supplied = false;
    for (final byte[] source : sources) {
      if (source == null) {
        continue;
      }
      supplied = true;
      if (controller.curveId == 0x01) {
        validateEd25519PublicKey(source);
      }
      if (!Arrays.equals(source, controllerKey)) {
        throw new NexusAppError(
            "approval_account_mismatch", "signing public key does not control " + context);
      }
    }
    if (!supplied) {
      throw new NexusAppError(
          "missing_signing_public_key", context + " did not provide a signing public key");
    }
    return controller;
  }

  private SigningAlgorithm requireTransactionSigner(
      final SingleKeyPayload controller, final NexusSignableTransaction signable) {
    final String label = PublicKeyCodecKt.algorithmForCurveId(controller.curveId);
    if (!signable.signatureAlgorithm().equals(label)) {
      throw new NexusAppError("unsupported_signature_algorithm", "Transaction algorithm does not match its authority");
    }
    if (!signable.payloadHashHex().equals(toHex(IrohaHash.prehash(signable.payloadBytes())))) {
      throw new NexusAppError("invalid_signature", "Transaction payload hash does not match its bytes");
    }
    final TransactionPayload payload;
    try {
      final byte[] bytes = signable.payloadBytes();
      payload = codecAdapter.decodeTransaction(bytes);
      if (!Arrays.equals(codecAdapter.encodeTransaction(payload), bytes)) {
        throw new NexusAppError("invalid_signature", "Wallet transaction payload is not canonical");
      }
    } catch (final NoritoException error) {
      throw new NexusAppError("invalid_signature", "Wallet transaction payload is malformed", error);
    }
    if (!payload.getAuthority().equals(signable.authority()) || !payload.getNetworkId().equals(NetworkId.fromBytes(config.networkId().bytes()))
        || (config.authority() != null && !config.authority().equals(payload.getAuthority()))) {
      throw new NexusAppError("approval_account_mismatch", "Transaction payload does not match the authorized account and network");
    }
    return SigningAlgorithm.fromAlgorithmName(label);
  }

  private static void validateEd25519PublicKey(final byte[] publicKey) {
    if (!Ed25519PublicKeyAdmission.isValid(publicKey)) {
      throw new NexusAppError(
          "invalid_signing_public_key",
          "Ed25519 signing public key must be a canonical point in the prime-order subgroup");
    }
  }

  private static void verifyWalletSignature(
      final SigningAlgorithm algorithm, final NexusSignableTransaction signable,
      final NexusWalletSignature signature) {
    if (!algorithm.getWireName().equals(signature.algorithm())) {
      throw new NexusAppError("unsupported_signature_algorithm", "Wallet signature algorithm does not match the transaction authority");
    }
    if (signature.signature().length == 0 || !NativeSignerBridge.verifyDetached(
        algorithm, signable.signingPublicKey(), IrohaHash.prehash(signable.payloadBytes()), signature.signature())) {
      throw new NexusAppError("invalid_signature", "Wallet signature does not verify for this transaction payload and authority");
    }
  }

  private static <T> T joinClientFuture(
      final String code, final String message, final Supplier<T> supplier) {
    try {
      return supplier.get();
    } catch (final CompletionException ex) {
      final Throwable cause = ex.getCause() == null ? ex : ex.getCause();
      throw new NexusAppError(code, message + ": " + cause.getMessage(), cause);
    } catch (final RuntimeException ex) {
      throw new NexusAppError(code, message + ": " + ex.getMessage(), ex);
    }
  }

  private static String toHex(final byte[] data) {
    final StringBuilder builder = new StringBuilder(data.length * 2);
    for (final byte b : data) {
      builder.append(String.format("%02x", b));
    }
    return builder.toString();
  }
}
