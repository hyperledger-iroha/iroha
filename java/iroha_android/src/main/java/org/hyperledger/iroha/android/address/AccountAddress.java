package org.hyperledger.iroha.android.address;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/**
 * Java facade over the canonical Kotlin {@link org.hyperledger.iroha.sdk.address.AccountAddress}.
 *
 * <p>An account ID is the 50-byte commitment of {@code specs/account_id_commitment.md}: header,
 * curve byte and BLAKE2b-384 digest. It holds no key or policy, so nothing reads one out of it: a
 * caller binds a key or policy it holds by rebuilding the ID with {@link #fromAccount} or {@link
 * #fromMultisigPolicy} and comparing {@link #canonicalBytes()}. Every parse, construction and
 * rendering runs in the Kotlin implementation, including its mandatory native validator, so this
 * class keeps no codec of its own.
 *
 * <p>TODO: delete this facade and its nested payload types once every Java consumer imports the
 * Kotlin {@code org.hyperledger.iroha.sdk.address} types (java/ retirement,
 * {@code specs/jvm_consolidation_inventory.md}).
 */
public final class AccountAddress {
  public static final int DEFAULT_I105_DISCRIMINANT =
      org.hyperledger.iroha.sdk.address.AccountAddress.DEFAULT_I105_DISCRIMINANT;

  private final org.hyperledger.iroha.sdk.address.AccountAddress account;

  private AccountAddress(final org.hyperledger.iroha.sdk.address.AccountAddress account) {
    this.account = account;
  }

  /** The 50 ID bytes. */
  public byte[] canonicalBytes() {
    return account.getCanonicalBytes();
  }

  public String canonicalHex() {
    return account.canonicalHex();
  }

  public String toI105(final int discriminant) throws AccountAddressException {
    return call(() -> account.toI105(discriminant));
  }

  /**
   * Convenience helper that surfaces canonical I105 alongside the shared warning string.
   * Follow {@code specs/sns/address_display_guidelines.md} when presenting these values.
   */
  public DisplayFormats displayFormats() throws AccountAddressException {
    return displayFormats(DEFAULT_I105_DISCRIMINANT);
  }

  /**
   * Convenience helper that surfaces canonical I105 alongside the shared warning string.
   * Follow {@code specs/sns/address_display_guidelines.md} when presenting these values.
   */
  public DisplayFormats displayFormats(final int discriminant) throws AccountAddressException {
    return new DisplayFormats(toI105(discriminant), discriminant, i105WarningMessage());
  }

  public static String i105WarningMessage() {
    return org.hyperledger.iroha.sdk.address.AccountAddress.i105WarningMessage();
  }

  /** The account {@code publicKey} controls alone, after local and native key admission. */
  public static AccountAddress fromAccount(final byte[] publicKey, final String algorithm)
      throws AccountAddressException {
    return wrap(() -> org.hyperledger.iroha.sdk.address.AccountAddress.fromAccount(publicKey, algorithm));
  }

  /** The account the multisig {@code policy} controls; member order does not matter. */
  public static AccountAddress fromMultisigPolicy(final MultisigPolicyPayload policy)
      throws AccountAddressException {
    if (policy == null) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "multisig policy must not be null");
    }
    final List<org.hyperledger.iroha.sdk.address.MultisigMemberPayload> members =
        new ArrayList<>(policy.members().size());
    for (final MultisigMemberPayload member : policy.members()) {
      members.add(
          new org.hyperledger.iroha.sdk.address.MultisigMemberPayload(
              member.curveId(), member.weight(), member.publicKey()));
    }
    final org.hyperledger.iroha.sdk.address.MultisigPolicyPayload sdkPolicy =
        org.hyperledger.iroha.sdk.address.MultisigPolicyPayload.of(
            policy.version(), policy.threshold(), members);
    return wrap(() -> org.hyperledger.iroha.sdk.address.AccountAddress.fromMultisigPolicy(sdkPolicy));
  }

  public static AccountAddress fromCanonicalBytes(final byte[] canonical)
      throws AccountAddressException {
    return wrap(() -> org.hyperledger.iroha.sdk.address.AccountAddress.fromCanonicalBytes(canonical));
  }

  public static AccountAddress fromI105(final String encoded, final Integer expectedDiscriminant)
      throws AccountAddressException {
    return wrap(
        () -> org.hyperledger.iroha.sdk.address.AccountAddress.fromI105(encoded, expectedDiscriminant));
  }

  public static AccountAddress parseEncoded(final String input, final Integer expectedPrefix)
      throws AccountAddressException {
    return wrap(
        () -> org.hyperledger.iroha.sdk.address.AccountAddress.parseEncoded(input, expectedPrefix));
  }

  /**
   * Returns the chain discriminant an I105 literal carries: the named sentinel's, or the one
   * numeric sentinel under which the literal decodes, or {@code null} when there is none.
   */
  public static Integer detectI105Discriminant(final String input) {
    if (input == null) {
      return null;
    }
    return org.hyperledger.iroha.sdk.address.AccountAddress.detectI105Discriminant(input);
  }

  /** The Kotlin {@code AccountAddressErrorCode} codes, by the same names. */
  public enum AccountAddressErrorCode {
    NATIVE_BRIDGE_UNAVAILABLE("ERR_NATIVE_BRIDGE_UNAVAILABLE"),
    DECODE_RESOURCE_LIMIT("ERR_DECODE_RESOURCE_LIMIT"),
    UNKNOWN_ALGORITHM("ERR_UNKNOWN_ALGORITHM"),
    UNSUPPORTED_IMPLEMENTATION("ERR_UNSUPPORTED_IMPLEMENTATION"),
    INVALID_HEADER_VERSION("ERR_INVALID_HEADER_VERSION"),
    INVALID_NORM_VERSION("ERR_INVALID_NORM_VERSION"),
    INVALID_I105_PREFIX("ERR_INVALID_I105_PREFIX"),
    INVALID_I105_CHAR("ERR_INVALID_I105_CHAR"),
    INVALID_I105_PREFIX_ENCODING("ERR_INVALID_I105_PREFIX_ENCODING"),
    MISSING_I105_SENTINEL("ERR_MISSING_I105_SENTINEL"),
    INVALID_LENGTH("ERR_INVALID_LENGTH"),
    CHECKSUM_MISMATCH("ERR_CHECKSUM_MISMATCH"),
    UNEXPECTED_NETWORK_PREFIX("ERR_UNEXPECTED_NETWORK_PREFIX"),
    UNKNOWN_ADDRESS_CLASS("ERR_UNKNOWN_ADDRESS_CLASS"),
    UNEXPECTED_EXTENSION_FLAG("ERR_UNEXPECTED_EXTENSION_FLAG"),
    INVALID_CURVE_BYTE("ERR_INVALID_CURVE_BYTE"),
    INVALID_PUBLIC_KEY("ERR_INVALID_PUBLIC_KEY"),
    UNKNOWN_CURVE("ERR_UNKNOWN_CURVE"),
    INVALID_MULTISIG_POLICY("ERR_INVALID_MULTISIG_POLICY"),
    UNSUPPORTED_ADDRESS_FORMAT("ERR_UNSUPPORTED_ADDRESS_FORMAT"),
    I105_TOO_SHORT("ERR_I105_TOO_SHORT");

    private final String code;

    AccountAddressErrorCode(final String code) {
      this.code = code;
    }

    public String value() {
      return code;
    }
  }

  public static final class DisplayFormats {
    public final String i105;
    public final int discriminant;
    public final String i105Warning;

    private DisplayFormats(final String i105, final int discriminant, final String i105Warning) {
      this.i105 = i105;
      this.discriminant = discriminant;
      this.i105Warning = i105Warning;
    }
  }

  public static final class MultisigPolicyPayload {
    private final int version;
    private final int threshold;
    private final List<MultisigMemberPayload> members;

    private MultisigPolicyPayload(
        final int version, final int threshold, final List<MultisigMemberPayload> members) {
      this.version = version;
      this.threshold = threshold;
      this.members = Collections.unmodifiableList(new ArrayList<>(members));
    }

    public static MultisigPolicyPayload of(
        final int version, final int threshold, final List<MultisigMemberPayload> members) {
      if (members == null) {
        throw new IllegalArgumentException("members must not be null");
      }
      return new MultisigPolicyPayload(version, threshold, members);
    }

    public int version() {
      return version;
    }

    public int threshold() {
      return threshold;
    }

    public List<MultisigMemberPayload> members() {
      return members;
    }
  }

  public static final class MultisigMemberPayload {
    private final int curveId;
    private final int weight;
    private final byte[] publicKey;

    private MultisigMemberPayload(final int curveId, final int weight, final byte[] publicKey) {
      this.curveId = curveId;
      this.weight = weight;
      this.publicKey = Arrays.copyOf(publicKey, publicKey.length);
    }

    public static MultisigMemberPayload of(
        final int curveId, final int weight, final byte[] publicKey) {
      if (publicKey == null) {
        throw new IllegalArgumentException("publicKey must not be null");
      }
      return new MultisigMemberPayload(curveId, weight, publicKey);
    }

    public int curveId() {
      return curveId;
    }

    public int weight() {
      return weight;
    }

    public byte[] publicKey() {
      return Arrays.copyOf(publicKey, publicKey.length);
    }
  }

  public static final class AccountAddressException extends Exception {

    private static final long serialVersionUID = 1L;
    private final AccountAddressErrorCode code;

    public AccountAddressException(final AccountAddressErrorCode code, final String message) {
      super(message);
      this.code = code;
    }

    public AccountAddressErrorCode getCode() {
      return code;
    }

    public String getCodeValue() {
      return code.value();
    }
  }

  @FunctionalInterface
  private interface SdkCall<T> {
    T run() throws Exception;
  }

  private static AccountAddress wrap(
      final SdkCall<org.hyperledger.iroha.sdk.address.AccountAddress> operation)
      throws AccountAddressException {
    return new AccountAddress(call(operation));
  }

  private static <T> T call(final SdkCall<T> operation) throws AccountAddressException {
    try {
      return operation.run();
    } catch (final org.hyperledger.iroha.sdk.address.AccountAddressException error) {
      final AccountAddressException translated =
          new AccountAddressException(
              AccountAddressErrorCode.valueOf(error.code.name()), String.valueOf(error.getMessage()));
      translated.initCause(error);
      throw translated;
    } catch (final RuntimeException error) {
      throw error;
    } catch (final Exception error) {
      throw new IllegalStateException(error);
    }
  }
}
