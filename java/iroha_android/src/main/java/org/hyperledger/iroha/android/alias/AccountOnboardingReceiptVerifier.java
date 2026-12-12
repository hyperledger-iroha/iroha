package org.hyperledger.iroha.android.alias;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Objects;
import java.util.Optional;
import org.bouncycastle.crypto.params.Ed25519PublicKeyParameters;
import org.bouncycastle.crypto.signers.Ed25519Signer;
import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.sdk.crypto.Ed25519PublicKeyAdmission;
import org.hyperledger.iroha.android.crypto.IrohaHash;
import org.hyperledger.iroha.android.crypto.NativeSignerBridge;
import org.hyperledger.iroha.android.crypto.SigningAlgorithm;
import org.hyperledger.iroha.android.model.NetworkId;

/** Canonical hash and onboarding-authority signature verification for stateless receipts. */
public final class AccountOnboardingReceiptVerifier {
  private static final byte[] HASH_DOMAIN =
      "iroha:account-onboarding-plan-receipt:v1\0".getBytes(StandardCharsets.UTF_8);

  private AccountOnboardingReceiptVerifier() {}

  /** Computes the exact domain-separated hash signed by the onboarding authority. */
  public static byte[] canonicalHash(final AccountOnboardingPlanBodyV1 body) {
    final byte[] encoded = AliasNoritoCodec.encodeOnboardingPlanBody(body);
    final byte[] preimage = new byte[HASH_DOMAIN.length + encoded.length];
    System.arraycopy(HASH_DOMAIN, 0, preimage, 0, HASH_DOMAIN.length);
    System.arraycopy(encoded, 0, preimage, HASH_DOMAIN.length, encoded.length);
    return IrohaHash.prehash(preimage);
  }

  /**
   * Verifies the receipt against the exact local network and authority: the pinned network and
   * authority, the body hash, the binding of the carried authority key to {@code body.authority},
   * then the signature under that key ({@code specs/account_id_commitment.md} section 6.2).
   */
  public static boolean verify(
      final AccountOnboardingPlanReceiptV1 receipt,
      final NetworkId expectedNetworkId,
      final String expectedAuthority) {
    Objects.requireNonNull(receipt, "receipt");
    if (!receipt.body().networkId().equals(Objects.requireNonNull(expectedNetworkId, "expectedNetworkId"))) {
      return false;
    }
    final String canonicalExpected;
    try {
      canonicalExpected =
          org.hyperledger.iroha.android.address.AccountIdLiteral.requireCanonicalI105Address(
              Objects.requireNonNull(expectedAuthority, "expectedAuthority"), "expectedAuthority");
    } catch (final IllegalArgumentException ignored) {
      return false;
    }
    if (!sameAccountIdentity(receipt.body().authority(), canonicalExpected)) return false;
    final byte[] carriedHash = AliasNameSupport.decodeHash(receipt.planHash());
    if (carriedHash == null
        || !MessageDigest.isEqual(carriedHash, canonicalHash(receipt.body()))) {
      return false;
    }
    return verifyAuthoritySignature(
        receipt.body().authority(), receipt.authorityPublicKey(), carriedHash, receipt.signature());
  }

  /**
   * Verifies an exact digest/message under {@code authorityPublicKey} (a canonical multihash),
   * after checking that the single-key account it builds is {@code authority}
   * ({@code specs/account_id_commitment.md} sections 5.1 and 6.2). A key that does not bind the
   * authority is refused before the signature is read. The binding and the signature check are
   * the canonical Kotlin owner's.
   */
  public static boolean verifyAuthoritySignature(
      final String authority,
      final String authorityPublicKey,
      final byte[] message,
      final String signatureHex) {
    try {
      return org.hyperledger.iroha.sdk.alias.AccountOnboardingReceiptVerifier
          .verifyAuthoritySignature(authority, authorityPublicKey, message, signatureHex);
    } catch (final RuntimeException ignored) {
      return false;
    }
  }

  /** Compares universal account identities independently of the I105 display discriminant. */
  public static boolean sameAccountIdentity(final String left, final String right) {
    try {
      final byte[] leftBytes =
          AccountAddress.fromI105(
                  org.hyperledger.iroha.android.address.AccountIdLiteral
                      .requireCanonicalI105Address(left, "left"),
                  null)
              .canonicalBytes();
      final byte[] rightBytes =
          AccountAddress.fromI105(
                  org.hyperledger.iroha.android.address.AccountIdLiteral
                      .requireCanonicalI105Address(right, "right"),
                  null)
              .canonicalBytes();
      return MessageDigest.isEqual(leftBytes, rightBytes);
    } catch (final Exception ignored) {
      return false;
    }
  }

  /**
   * Verifies a prepared transaction's own signature under the key embedded in its authority.
   *
   * <p>TODO(account-id cutover, step 6): the key comes from the transaction's carried
   * {@code authority_witness}, bound to the authority, and this read of a key out of an account
   * id is deleted.
   */
  static boolean verifyAuthoritySignature(
      final String authority, final byte[] message, final byte[] signature) {
    try {
      final AccountAddress address = AccountAddress.fromI105(authority, null);
      final Optional<AccountAddress.SingleKeyPayload> signatory =
          address.singleKeyPayloadIgnoringCurveSupport();
      if (!signatory.isPresent()) return false;
      final AccountAddress.SingleKeyPayload key = signatory.get();
      if (key.curveId() == 0x01) {
        return verifyEd25519(key.publicKey(), message, signature);
      }
      return verifyNative(key.curveId(), key.publicKey(), message, signature);
    } catch (final Exception ignored) {
      return false;
    }
  }

  /** Requires a valid receipt for the exact local network and authority. */
  public static AccountOnboardingPlanReceiptV1 requireValid(
      final AccountOnboardingPlanReceiptV1 receipt,
      final NetworkId expectedNetworkId,
      final String expectedAuthority) {
    if (!verify(receipt, expectedNetworkId, expectedAuthority)) {
      throw new IllegalArgumentException(
          "account onboarding receipt network, hash, or authority signature is invalid");
    }
    return receipt;
  }

  /** Binds a network-pinned receipt to the exact canonical request sent by the caller. */
  public static AccountOnboardingPlanReceiptV1 requireValidForRequest(
      final AccountOnboardingPlanRequestV1 request,
      final AccountOnboardingPlanReceiptV1 receipt,
      final NetworkId expectedNetworkId,
      final String expectedAuthority) {
    if (!Objects.requireNonNull(request, "request").equals(receipt.body().request())) {
      throw new IllegalArgumentException(
          "account onboarding receipt does not match the exact normalized request");
    }
    return requireValid(receipt, expectedNetworkId, expectedAuthority);
  }

  private static boolean verifyEd25519(
      final byte[] publicKey, final byte[] message, final byte[] signature) {
    if (!Ed25519PublicKeyAdmission.isValid(publicKey)) return false;
    try {
      final Ed25519Signer verifier = new Ed25519Signer();
      verifier.init(false, new Ed25519PublicKeyParameters(publicKey, 0));
      verifier.update(message, 0, message.length);
      return verifier.verifySignature(signature);
    } catch (final RuntimeException ignored) {
      return false;
    }
  }

  private static boolean verifyNative(
      final int curveId,
      final byte[] publicKey,
      final byte[] message,
      final byte[] signature) {
    final SigningAlgorithm algorithm = signingAlgorithm(curveId);
    if (algorithm == null || !NativeSignerBridge.isNativeAvailable()) return false;
    try {
      return NativeSignerBridge.verifyDetached(algorithm, publicKey, message, signature);
    } catch (final RuntimeException ignored) {
      return false;
    }
  }

  private static SigningAlgorithm signingAlgorithm(final int curveId) {
    switch (curveId) {
      case 0x02:
        return SigningAlgorithm.ML_DSA;
      case 0x03:
        return SigningAlgorithm.BLS_NORMAL;
      case 0x04:
        return SigningAlgorithm.SECP256K1;
      case 0x05:
        return SigningAlgorithm.BLS_SMALL;
      case 0x0A:
        return SigningAlgorithm.GOST_2012_256_A;
      case 0x0B:
        return SigningAlgorithm.GOST_2012_256_B;
      case 0x0C:
        return SigningAlgorithm.GOST_2012_256_C;
      case 0x0D:
        return SigningAlgorithm.GOST_2012_512_A;
      case 0x0E:
        return SigningAlgorithm.GOST_2012_512_B;
      case 0x0F:
        return SigningAlgorithm.SM2;
      default:
        return null;
    }
  }
}
