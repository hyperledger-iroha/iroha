package org.hyperledger.iroha.android.client;

import java.util.Objects;

/**
 * Canonical request signing material for authenticated Torii endpoints: the account identity, the
 * signature provider and the signer's public key.
 *
 * <p>The provider only signs, so the caller supplies the key: the signer's canonical public-key
 * bytes without an algorithm tag. Every request sends it in {@link
 * org.hyperledger.iroha.sdk.client.CanonicalRequestSigner#HEADER_PUBLIC_KEY}, which Torii requires
 * next to every signature ({@code specs/account_id_commitment.md} section 6.3). It is never read
 * from the account id, and the signed message does not contain it.
 */
public final class ToriiCanonicalRequestAuth {

  private final String accountId;
  private final CanonicalRequestSignatureProvider signatureProvider;
  private final Long timestampMs;
  private final String nonce;
  private final byte[] publicKey;

  public ToriiCanonicalRequestAuth(
      final String accountId,
      final CanonicalRequestSignatureProvider signatureProvider,
      final byte[] publicKey) {
    this(accountId, signatureProvider, null, null, publicKey);
  }

  public ToriiCanonicalRequestAuth(
      final String accountId,
      final CanonicalRequestSignatureProvider signatureProvider,
      final Long timestampMs,
      final String nonce,
      final byte[] publicKey) {
    this.accountId = Objects.requireNonNull(accountId, "accountId");
    this.signatureProvider = Objects.requireNonNull(signatureProvider, "signatureProvider");
    this.timestampMs = timestampMs;
    this.nonce = nonce;
    this.publicKey = Objects.requireNonNull(publicKey, "publicKey").clone();
    // The canonical Kotlin owner checks the key's length once, here.
    org.hyperledger.iroha.sdk.client.CanonicalRequestSigner.publicKeyHeaderValue(this.publicKey);
  }

  public String accountId() {
    return accountId;
  }

  public byte[] sign(final byte[] message) {
    final byte[] signature = signatureProvider.sign(Objects.requireNonNull(message, "message"));
    if (signature == null || signature.length == 0) {
      throw new IllegalStateException("canonical request signature is empty");
    }
    return signature;
  }

  /** A copy of the signer's canonical public-key bytes. */
  public byte[] publicKey() {
    return publicKey.clone();
  }

  public Long timestampMs() {
    return timestampMs;
  }

  public String nonce() {
    return nonce;
  }
}
