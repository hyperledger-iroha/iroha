package org.hyperledger.iroha.android.connect;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Objects;
import org.bouncycastle.crypto.InvalidCipherTextException;
import org.bouncycastle.crypto.digests.SHA256Digest;
import org.bouncycastle.crypto.modes.ChaCha20Poly1305;
import org.bouncycastle.crypto.params.AEADParameters;
import org.bouncycastle.crypto.params.KeyParameter;
import org.hyperledger.iroha.android.model.NetworkId;

/** Cryptographic helpers for the wallet-role Connect session. */
public final class ConnectCrypto {

  private static final int KEY_LENGTH = 32;
  private static final int NONCE_LENGTH = 12;
  private static final int AEAD_TAG_BITS = 128;
  private static final byte[] RELAY_AUTH_DOMAIN =
      "iroha-connect|relay-auth|v1".getBytes(StandardCharsets.UTF_8);

  private ConnectCrypto() {}

  public static final class KeyPair {
    private final byte[] publicKey;
    private final byte[] privateKey;

    private KeyPair(final byte[] publicKey, final byte[] privateKey) {
      this.publicKey = publicKey;
      this.privateKey = privateKey;
    }

    public byte[] publicKey() {
      return publicKey.clone();
    }

    public byte[] privateKey() {
      return privateKey.clone();
    }
  }

  public static final class DirectionKeys {
    private final byte[] appToWallet;
    private final byte[] walletToApp;

    private DirectionKeys(final byte[] appToWallet, final byte[] walletToApp) {
      this.appToWallet = appToWallet;
      this.walletToApp = walletToApp;
    }

    public byte[] appToWallet() {
      return appToWallet.clone();
    }

    public byte[] walletToApp() {
      return walletToApp.clone();
    }

    public byte[] keyForDirection(final ConnectDirection direction) {
      if (direction == ConnectDirection.APP_TO_WALLET) {
        return appToWallet();
      }
      return walletToApp();
    }
  }

  /** Generate the app's ephemeral ML-KEM-768 key pair with the Kotlin SDK. */
  public static KeyPair generateKeyPair() {
    final org.hyperledger.iroha.sdk.connect.ConnectCrypto.KeyPair pair = org.hyperledger.iroha.sdk.connect.ConnectCrypto.generateKeyPair();
    return new KeyPair(pair.publicKey(), pair.privateKey());
  }

  static <T> T checked(final CheckedCall<T> call) throws ConnectProtocolException {
    try {
      return call.run();
    } catch (org.hyperledger.iroha.sdk.connect.ConnectProtocolException ex) {
      throw new ConnectProtocolException(ex.getMessage(), ex);
    }
  }

  interface CheckedCall<T> {
    T run() throws org.hyperledger.iroha.sdk.connect.ConnectProtocolException;
  }

  public static byte[] deriveSessionId(final NetworkId networkId, final byte[] appPublicKey, final byte[] nonce)
      throws ConnectProtocolException {
    return checked(() -> org.hyperledger.iroha.sdk.connect.ConnectCrypto.deriveSessionId(org.hyperledger.iroha.sdk.core.model.NetworkId.fromBytes(networkId.bytes()), appPublicKey, nonce));
  }

  /** Encapsulate on the wallet and retain the ciphertext beside its traffic keys. */
  public static kotlin.Pair<byte[], org.hyperledger.iroha.sdk.connect.ConnectCrypto.DirectionKeys> encapsulate(
      final byte[] appPublicKey, final byte[] sessionId) throws ConnectProtocolException {
    return checked(() -> org.hyperledger.iroha.sdk.connect.ConnectCrypto.encapsulate(appPublicKey, sessionId));
  }

  public static DirectionKeys decapsulate(final byte[] privateKey, final byte[] walletCiphertext, final byte[] sessionId)
      throws ConnectProtocolException {
    final org.hyperledger.iroha.sdk.connect.ConnectCrypto.DirectionKeys keys =
        checked(() -> org.hyperledger.iroha.sdk.connect.ConnectCrypto.decapsulate(privateKey, walletCiphertext, sessionId));
    return new DirectionKeys(keys.appToWallet(), keys.walletToApp());
  }

  public static byte[] encryptEnvelope(
      final byte[] envelope,
      final byte[] key,
      final byte[] sessionId,
      final ConnectDirection direction,
      final long sequence)
      throws ConnectProtocolException {
    requireLength(key, KEY_LENGTH, "key");
    requireLength(sessionId, KEY_LENGTH, "sessionId");
    Objects.requireNonNull(direction, "direction");
    Objects.requireNonNull(envelope, "envelope");

    final byte[] nonce = nonceFromSequence(sequence);
    final byte[] aad = buildAad(sessionId, direction, sequence);
    return runAead(true, key, nonce, aad, envelope);
  }

  public static byte[] decryptCiphertext(
      final byte[] ciphertext,
      final byte[] key,
      final byte[] sessionId,
      final ConnectDirection direction,
      final long sequence)
      throws ConnectProtocolException {
    requireLength(key, KEY_LENGTH, "key");
    requireLength(sessionId, KEY_LENGTH, "sessionId");
    Objects.requireNonNull(direction, "direction");
    Objects.requireNonNull(ciphertext, "ciphertext");

    final byte[] nonce = nonceFromSequence(sequence);
    final byte[] aad = buildAad(sessionId, direction, sequence);
    return runAead(false, key, nonce, aad, ciphertext);
  }

  /**
   * Builds the approval preimage; {@code accountPublicKey} is the account's key as one canonical
   * Norito {@code PublicKey} frame that builds {@code accountId}.
   */
  public static byte[] buildApprovePreimage(
      final NetworkId networkId,
      final byte[] sessionId,
      final byte[] appPublicKey,
      final byte[] walletCiphertext,
      final String accountId,
      final byte[] accountPublicKey,
      final byte[] permissionsHash,
      final byte[] proofHash,
      final byte[] relayAuthHash)
      throws ConnectProtocolException {
    return checked(() -> org.hyperledger.iroha.sdk.connect.ConnectCrypto.buildApprovePreimage(org.hyperledger.iroha.sdk.core.model.NetworkId.fromBytes(networkId.bytes()), sessionId, appPublicKey, walletCiphertext, accountId, accountPublicKey, permissionsHash, proofHash, relayAuthHash));
  }

  /** Verifies an account-signed approval against the exact single-key account, its key and the session. */
  public static boolean verifyApprovalSignature(
      final NetworkId networkId,
      final byte[] sessionId,
      final byte[] appPublicKey,
      final byte[] walletCiphertext,
      final String accountId,
      final byte[] accountPublicKey,
      final byte[] permissionsHash,
      final byte[] proofHash,
      final byte[] relayAuthHash,
      final String algorithm,
      final byte[] signature) {
    return org.hyperledger.iroha.sdk.connect.ConnectCrypto.verifyApprovalSignature(org.hyperledger.iroha.sdk.core.model.NetworkId.fromBytes(networkId.bytes()), sessionId, appPublicKey, walletCiphertext, accountId, accountPublicKey, permissionsHash, proofHash, relayAuthHash, algorithm, signature);
  }



  public static byte[] relayAuthHash(final byte[] sessionId, final String relayToken)
      throws ConnectProtocolException {
    requireLength(sessionId, KEY_LENGTH, "sessionId");
    if (relayToken == null || relayToken.isBlank()) {
      throw new ConnectProtocolException("relayToken must not be empty");
    }
    final byte[] tokenBytes = relayToken.getBytes(StandardCharsets.UTF_8);
    final SHA256Digest digest = new SHA256Digest();
    digest.update(RELAY_AUTH_DOMAIN, 0, RELAY_AUTH_DOMAIN.length);
    digest.update(sessionId, 0, sessionId.length);
    digest.update(tokenBytes, 0, tokenBytes.length);
    final byte[] out = new byte[KEY_LENGTH];
    digest.doFinal(out, 0);
    return out;
  }

  public static byte[] nonceFromSequence(final long sequence) throws ConnectProtocolException {
    requireNonNegativeSequence(sequence);
    final byte[] nonce = new byte[NONCE_LENGTH];
    final ByteBuffer buffer = ByteBuffer.wrap(nonce).order(ByteOrder.LITTLE_ENDIAN);
    buffer.putInt(0);
    buffer.putLong(sequence);
    return nonce;
  }

  private static byte[] buildAad(
      final byte[] sessionId, final ConnectDirection direction, final long sequence) {
    final byte[] prefix = "connect:v1".getBytes(StandardCharsets.UTF_8);
    final ByteBuffer buffer = ByteBuffer.allocate(prefix.length + KEY_LENGTH + 1 + Long.BYTES + 1)
        .order(ByteOrder.LITTLE_ENDIAN);
    buffer.put(prefix);
    buffer.put(sessionId);
    buffer.put((byte) (direction == ConnectDirection.APP_TO_WALLET ? 0 : 1));
    buffer.putLong(sequence);
    buffer.put((byte) 1);
    return buffer.array();
  }

  private static byte[] runAead(
      final boolean encrypt,
      final byte[] key,
      final byte[] nonce,
      final byte[] aad,
      final byte[] input)
      throws ConnectProtocolException {
    try {
      final ChaCha20Poly1305 cipher = new ChaCha20Poly1305();
      final AEADParameters params = new AEADParameters(new KeyParameter(key), AEAD_TAG_BITS, nonce, aad);
      cipher.init(encrypt, params);
      final byte[] out = new byte[cipher.getOutputSize(input.length)];
      int written = cipher.processBytes(input, 0, input.length, out, 0);
      written += cipher.doFinal(out, written);
      return Arrays.copyOf(out, written);
    } catch (final InvalidCipherTextException ex) {
      throw new ConnectProtocolException(encrypt ? "Connect encryption failed" : "Connect decryption failed", ex);
    } catch (final RuntimeException ex) {
      throw new ConnectProtocolException("Connect AEAD failure", ex);
    }
  }


  private static void requireNonNegativeSequence(final long sequence)
      throws ConnectProtocolException {
    if (sequence < 0L) {
      throw new ConnectProtocolException("sequence must be non-negative");
    }
  }

  private static void requireLength(final byte[] value, final int expected, final String name)
      throws ConnectProtocolException {
    if (value == null || value.length != expected) {
      final int actual = value == null ? 0 : value.length;
      throw new ConnectProtocolException(name + " must contain " + expected + " bytes (got " + actual + ")");
    }
  }
}
