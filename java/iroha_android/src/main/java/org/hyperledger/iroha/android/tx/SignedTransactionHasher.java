package org.hyperledger.iroha.android.tx;

import java.util.Arrays;
import java.util.Objects;
import org.hyperledger.iroha.android.crypto.IrohaHash;
import org.hyperledger.iroha.android.norito.NoritoException;
import org.hyperledger.iroha.android.norito.NoritoJavaCodecAdapter;

/**
 * Iroha's external transaction identity of one exact unsigned {@code TransactionPayload}.
 *
 * <p>Hashing a signed transaction is the canonical Kotlin owner's: {@link
 * org.hyperledger.iroha.sdk.tx.SignedTransactionHasher}.
 */
public final class SignedTransactionHasher {

  private SignedTransactionHasher() {}

  /**
   * Computes Iroha's canonical external transaction identity from one exact unsigned
   * {@code TransactionPayload}.
   *
   * <p>The authorization proof is deliberately absent from Iroha transaction identity. This
   * permits detached-signing clients to bind the eventual Torii {@code tx_hash_hex} before they
   * release a signature.
   */
  public static byte[] hashCanonicalTransactionPayload(final byte[] canonicalTransactionPayload) {
    Objects.requireNonNull(canonicalTransactionPayload, "canonicalTransactionPayload");
    final byte[] snapshot = canonicalTransactionPayload.clone();
    byte[] preimage = null;
    try {
      NoritoJavaCodecAdapter.validateCanonicalTransactionPayload(snapshot);
      preimage = wrapExternalEntrypoint(snapshot);
      return IrohaHash.prehash(preimage);
    } catch (final NoritoException ex) {
      throw new IllegalArgumentException(
          "transaction payload bytes are not an exact canonical encoding", ex);
    } finally {
      Arrays.fill(snapshot, (byte) 0);
      if (preimage != null) {
        Arrays.fill(preimage, (byte) 0);
      }
    }
  }

  /** Computes the canonical external transaction identity as lowercase hexadecimal. */
  public static String hashCanonicalTransactionPayloadHex(
      final byte[] canonicalTransactionPayload) {
    return toHex(hashCanonicalTransactionPayload(canonicalTransactionPayload));
  }

  private static byte[] wrapExternalEntrypoint(final byte[] canonicalTransactionPayload) {
    final byte[] lengthPrefix = encodeCompactLength(canonicalTransactionPayload.length);
    final byte[] result =
        new byte[4 + lengthPrefix.length + canonicalTransactionPayload.length];
    // u32 LE discriminant = 0 (External variant) — result[0..3] already zeroed
    System.arraycopy(lengthPrefix, 0, result, 4, lengthPrefix.length);
    System.arraycopy(
        canonicalTransactionPayload,
        0,
        result,
        4 + lengthPrefix.length,
        canonicalTransactionPayload.length);
    return result;
  }

  /** Encodes a canonical Norito {@code COMPACT_LEN} value using minimal unsigned LEB128. */
  static byte[] encodeCompactLength(final long value) {
    if (value < 0) {
      throw new IllegalArgumentException("compact length must be non-negative");
    }
    final byte[] output = new byte[10];
    long remaining = value;
    int count = 0;
    do {
      int next = (int) (remaining & 0x7F);
      remaining >>>= 7;
      if (remaining != 0) {
        next |= 0x80;
      }
      output[count++] = (byte) next;
    } while (remaining != 0);
    return java.util.Arrays.copyOf(output, count);
  }

  private static String toHex(final byte[] data) {
    final StringBuilder builder = new StringBuilder(data.length * 2);
    for (final byte b : data) {
      builder.append(String.format("%02x", b));
    }
    return builder.toString();
  }
}
