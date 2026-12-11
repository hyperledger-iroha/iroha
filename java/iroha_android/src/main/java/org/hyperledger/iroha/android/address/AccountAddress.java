package org.hyperledger.iroha.android.address;

import java.io.ByteArrayOutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.Objects;
import java.util.Optional;

import org.hyperledger.iroha.sdk.crypto.Ed25519PublicKeyAdmission;
import org.hyperledger.iroha.android.crypto.MlDsaPublicKeyAdmission;

public final class AccountAddress {
  public static final int DEFAULT_I105_DISCRIMINANT = 753;

  private static final int I105_DISCRIMINANT_MAX = 0xFFFF;
  private static final int MAX_I105_NUMERIC_SENTINEL_DIGITS = 5;
  private static final int I105_CHECKSUM_LEN = 6;
  private static final int BECH32M_CONST = 0x2bc830a3;
  private static final int HEADER_VERSION_V1 = 0;
  private static final int HEADER_NORM_VERSION_V1 = 1;
  private static final int CONTROLLER_SINGLE_KEY_TAG = 0x00;
  private static final int CONTROLLER_MULTISIG_TAG = 0x01;
  private static final int CONTROLLER_SINGLE_KEY_EXTENDED_TAG = 0x02;
  private static final String I105_SENTINEL_SORA = "sora";
  private static final String I105_SENTINEL_TEST = "test";
  private static final String I105_SENTINEL_DEV = "dev";
  private static final String I105_SENTINEL_NUMERIC_PREFIX = "n";
  private static final String I105_WARNING =
      "i105 addresses use the canonical I105 alphabet: Base58 plus the 47 half-width katakana from the Iroha poem. "
          + "Render and validate them with the intended chain discriminant.";

  private static final String[] BASE58_ALPHABET = {
      "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F", "G", "H", "J",
      "K", "L", "M", "N", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "a", "b", "c",
      "d", "e", "f", "g", "h", "i", "j", "k", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v",
      "w", "x", "y", "z"
  };
  private static final String[] IROHA_POEM_KANA_HALFWIDTH = {
      "ｲ", "ﾛ", "ﾊ", "ﾆ", "ﾎ", "ﾍ", "ﾄ", "ﾁ", "ﾘ", "ﾇ", "ﾙ", "ｦ", "ﾜ", "ｶ", "ﾖ", "ﾀ",
      "ﾚ", "ｿ", "ﾂ", "ﾈ", "ﾅ", "ﾗ", "ﾑ", "ｳ", "ヰ", "ﾉ", "ｵ", "ｸ", "ﾔ", "ﾏ", "ｹ", "ﾌ",
      "ｺ", "ｴ", "ﾃ", "ｱ", "ｻ", "ｷ", "ﾕ", "ﾒ", "ﾐ", "ｼ", "ヱ", "ﾋ", "ﾓ", "ｾ", "ｽ"
  };

  private static final String[] I105_ALPHABET;
  private static final int I105_BASE;

  private static volatile boolean allowMlDsa;
  private static volatile boolean allowBls;
  private static volatile boolean allowGost;
  private static volatile boolean allowSm2;

  static {
    configureCurveSupport(CurveSupportConfig.ed25519Only());
    I105_ALPHABET = new String[BASE58_ALPHABET.length + IROHA_POEM_KANA_HALFWIDTH.length];
    System.arraycopy(BASE58_ALPHABET, 0, I105_ALPHABET, 0, BASE58_ALPHABET.length);
    System.arraycopy(
        IROHA_POEM_KANA_HALFWIDTH,
        0,
        I105_ALPHABET,
        BASE58_ALPHABET.length,
        IROHA_POEM_KANA_HALFWIDTH.length);
    I105_BASE = I105_ALPHABET.length;
  }

  private final byte[] canonicalBytes;

  private AccountAddress(final byte[] canonicalBytes) {
    this.canonicalBytes = canonicalBytes;
  }

  public byte[] canonicalBytes() {
    return Arrays.copyOf(canonicalBytes, canonicalBytes.length);
  }

  public String canonicalHex() {
    return "0x" + bytesToHex(canonicalBytes);
  }

  public String toI105(final int discriminant) throws AccountAddressException {
    return encodeI105(canonicalBytes, discriminant);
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
    final String i105 = toI105(discriminant);
    return new DisplayFormats(i105, discriminant, I105_WARNING);
  }

  /**
   * Returns the single-key controller payload when this address encodes a single-key controller.
   *
   * <p>Multisig addresses return {@link Optional#empty()}.
   */
  public Optional<SingleKeyPayload> singleKeyPayload() throws AccountAddressException {
    parseCanonical(canonicalBytes);
    return extractSingleKeyPayload(canonicalBytes, false);
  }

  /**
   * Returns the single-key controller payload without rejecting disabled-but-known curves.
   */
  public Optional<SingleKeyPayload> singleKeyPayloadIgnoringCurveSupport()
      throws AccountAddressException {
    parseCanonical(canonicalBytes, true);
    return extractSingleKeyPayload(canonicalBytes, true);
  }

  /**
   * Returns the multisig policy payload when this address encodes a multisig controller.
   *
   * <p>Single-key addresses return {@link Optional#empty()}.
   */
  public Optional<MultisigPolicyPayload> multisigPolicyPayload() throws AccountAddressException {
    parseCanonical(canonicalBytes);
    return extractMultisigPayload(canonicalBytes, false);
  }

  /**
   * Returns the multisig policy payload without rejecting disabled-but-known curves.
   */
  public Optional<MultisigPolicyPayload> multisigPolicyPayloadIgnoringCurveSupport()
      throws AccountAddressException {
    parseCanonical(canonicalBytes, true);
    return extractMultisigPayload(canonicalBytes, true);
  }

  public static String i105WarningMessage() {
    return I105_WARNING;
  }

  public static AccountAddress fromAccount(
      final byte[] publicKey,
      final String algorithm) throws AccountAddressException {
    final int curveId = curveIdForAlgorithm(algorithm) & 0xFF;
    validateControllerPublicKey(curveId, publicKey);
    if (publicKey.length > 0xFFFF) {
      throw new AccountAddressException(
          AccountAddressErrorCode.KEY_PAYLOAD_TOO_LONG, "key payload too long: " + publicKey.length);
    }
    final byte header = encodeHeader((byte) 0, (byte) 0, (byte) 1);

    final ByteArrayOutputStream out = new ByteArrayOutputStream();
    out.write(header);
    if (publicKey.length <= 0xFF) {
      out.write(CONTROLLER_SINGLE_KEY_TAG);
      out.write(curveId);
      out.write(publicKey.length);
    } else {
      out.write(CONTROLLER_SINGLE_KEY_EXTENDED_TAG);
      out.write(curveId);
      out.write((publicKey.length >>> 8) & 0xFF);
      out.write(publicKey.length & 0xFF);
    }
    out.write(publicKey, 0, publicKey.length);

    return fromCanonicalBytes(out.toByteArray());
  }

  /**
   * Constructs a multisig account address from the provided policy payload.
   */
  public static AccountAddress fromMultisigPolicy(final MultisigPolicyPayload policy)
      throws AccountAddressException {
    if (policy == null) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "multisig policy must not be null");
    }

    final List<MultisigMemberPayload> members = policy.members();
    if (members.isEmpty()) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: zero members");
    }
    if (members.size() > 0xFFFF) {
      throw new AccountAddressException(
          AccountAddressErrorCode.MULTISIG_MEMBER_OVERFLOW,
          "InvalidMultisigPolicy: too many members (" + members.size() + ")");
    }

    long totalWeight = 0L;
    for (final MultisigMemberPayload member : members) {
      if (member.weight() <= 0) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: non-positive weight");
      }
      if (member.weight() > 0xFFFF) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: weight too large");
      }
      ensureCurveEnabled(member.curveId(), "curve id " + member.curveId());
      final byte[] memberPublicKey = member.publicKey();
      validateControllerPublicKey(member.curveId(), memberPublicKey);
      if (memberPublicKey.length == 0) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: invalid key length");
      }
      if (memberPublicKey.length > 0xFFFF) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: key too long");
      }
      totalWeight += member.weight();
    }
    if (policy.threshold() <= 0) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: ZeroThreshold");
    }
    if (totalWeight < policy.threshold()) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
          "InvalidMultisigPolicy: threshold exceeds total weight");
    }

    final byte header = encodeHeader((byte) 0, (byte) 1, (byte) 1);
    final ByteArrayOutputStream out = new ByteArrayOutputStream();
    out.write(header);

    out.write(CONTROLLER_MULTISIG_TAG);
    out.write(policy.version() & 0xFF);
    out.write((policy.threshold() >> 8) & 0xFF);
    out.write(policy.threshold() & 0xFF);
    out.write((members.size() >> 8) & 0xFF);
    out.write(members.size() & 0xFF);

    for (final MultisigMemberPayload member : members) {
      final int curveId = member.curveId() & 0xFF;
      final int weight = member.weight();
      final byte[] keyBytes = member.publicKey();
      out.write(curveId);
      out.write((weight >> 8) & 0xFF);
      out.write(weight & 0xFF);
      out.write((keyBytes.length >> 8) & 0xFF);
      out.write(keyBytes.length & 0xFF);
      out.write(keyBytes, 0, keyBytes.length);
    }

    return fromCanonicalBytes(out.toByteArray());
  }

  public static AccountAddress fromCanonicalBytes(final byte[] canonical) throws AccountAddressException {
    final byte[] copy = Arrays.copyOf(canonical, canonical.length);
    parseCanonical(copy);
    return new AccountAddress(copy);
  }

  public static AccountAddress fromI105(final String encoded, final Integer expectedDiscriminant)
      throws AccountAddressException {
    final I105Decoded decoded = decodeI105(encoded, expectedDiscriminant, false);
    final AccountAddress address = fromCanonicalBytes(decoded.canonical);
    ensureCanonicalI105Literal(encoded.trim(), decoded.discriminant, address);
    return address;
  }

  public static AccountAddress parseEncoded(final String input, final Integer expectedPrefix)
      throws AccountAddressException {
    final String trimmed = input.trim();
    if (trimmed.isEmpty()) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "address string is empty");
    }
    if (trimmed.contains("@")) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
          "account address literals must not include @domain; use canonical I105 form");
    }
    if (trimmed.startsWith("0x") || trimmed.startsWith("0X")) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
          "canonical hex account addresses are not accepted; use canonical I105 form");
    }
    return fromI105(trimmed, expectedPrefix);
  }

  /**
   * Returns the chain discriminant an I105 literal carries: the named sentinel's, or the one
   * numeric sentinel under which the literal decodes, or {@code null} when there is none.
   */
  public static Integer detectI105Discriminant(final String input) {
    if (input == null) {
      return null;
    }
    final String literal = input.trim();
    final Integer named = namedI105Discriminant(literal);
    if (named != null) {
      return named;
    }
    try {
      return decodeI105WithEmbeddedDiscriminant(literal, true).discriminant;
    } catch (final AccountAddressException ignored) {
      return null;
    }
  }

  /**
   * Parses a canonical I105 address while tolerating known curves that are currently disabled in
   * the runtime configuration.
   */
  public static AccountAddress parseEncodedIgnoringCurveSupport(
      final String input, final Integer expectedPrefix) throws AccountAddressException {
    final String trimmed = input.trim();
    if (trimmed.isEmpty()) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_LENGTH, "address string is empty");
    }
    if (trimmed.contains("@")) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
          "account address literals must not include @domain; use canonical I105 form");
    }
    if (trimmed.startsWith("0x") || trimmed.startsWith("0X")) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
          "canonical hex account addresses are not accepted; use canonical I105 form");
    }
    final I105Decoded decoded = decodeI105(trimmed, expectedPrefix, true);
    final byte[] canonical = decoded.canonical;
    parseCanonical(canonical, true);
    final AccountAddress address = new AccountAddress(canonical);
    ensureCanonicalI105Literal(trimmed, decoded.discriminant, address);
    return address;
  }

  public enum AccountAddressErrorCode {
    UNSUPPORTED_ALGORITHM("ERR_UNSUPPORTED_ALGORITHM"),
    KEY_PAYLOAD_TOO_LONG("ERR_KEY_PAYLOAD_TOO_LONG"),
    INVALID_HEADER_VERSION("ERR_INVALID_HEADER_VERSION"),
    INVALID_NORM_VERSION("ERR_INVALID_NORM_VERSION"),
    INVALID_I105_PREFIX("ERR_INVALID_I105_PREFIX"),
    INVALID_LENGTH("ERR_INVALID_LENGTH"),
    CHECKSUM_MISMATCH("ERR_CHECKSUM_MISMATCH"),
    UNEXPECTED_NETWORK_PREFIX("ERR_UNEXPECTED_NETWORK_PREFIX"),
    UNKNOWN_ADDRESS_CLASS("ERR_UNKNOWN_ADDRESS_CLASS"),
    UNEXPECTED_EXTENSION_FLAG("ERR_UNEXPECTED_EXTENSION_FLAG"),
    UNKNOWN_CONTROLLER_TAG("ERR_UNKNOWN_CONTROLLER_TAG"),
    INVALID_PUBLIC_KEY("ERR_INVALID_PUBLIC_KEY"),
    UNKNOWN_CURVE("ERR_UNKNOWN_CURVE"),
    MISSING_I105_SENTINEL("ERR_MISSING_I105_SENTINEL"),
    INVALID_I105_BASE("ERR_INVALID_I105_BASE"),
    INVALID_I105_DIGIT("ERR_INVALID_I105_DIGIT"),
    INVALID_I105_CHAR("ERR_INVALID_I105_CHAR"),
    I105_TOO_SHORT("ERR_I105_TOO_SHORT"),
    UNEXPECTED_TRAILING_BYTES("ERR_UNEXPECTED_TRAILING_BYTES"),
    MULTISIG_MEMBER_OVERFLOW("ERR_MULTISIG_MEMBER_OVERFLOW"),
    INVALID_MULTISIG_POLICY("ERR_INVALID_MULTISIG_POLICY"),
    UNSUPPORTED_ADDRESS_FORMAT("ERR_UNSUPPORTED_ADDRESS_FORMAT");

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

    private DisplayFormats(
        final String i105,
        final int discriminant,
        final String i105Warning) {
      this.i105 = i105;
      this.discriminant = discriminant;
      this.i105Warning = i105Warning;
    }
  }

  public static final class SingleKeyPayload {
    private final int curveId;
    private final byte[] publicKey;

    private SingleKeyPayload(final int curveId, final byte[] publicKey) {
      this.curveId = curveId;
      this.publicKey = Arrays.copyOf(publicKey, publicKey.length);
    }

    public int curveId() {
      return curveId;
    }

    public byte[] publicKey() {
      return Arrays.copyOf(publicKey, publicKey.length);
    }
  }

  public static final class MultisigPolicyPayload {
    private final int version;
    private final int threshold;
    private final List<MultisigMemberPayload> members;

    private MultisigPolicyPayload(
        final int version,
        final int threshold,
        final List<MultisigMemberPayload> members) {
      this.version = version;
      this.threshold = threshold;
      this.members = Collections.unmodifiableList(new ArrayList<>(members));
    }

    public static MultisigPolicyPayload of(
        final int version,
        final int threshold,
        final List<MultisigMemberPayload> members) {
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
        final int curveId,
        final int weight,
        final byte[] publicKey) {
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

  // -- Canonical decoding helpers --

  private static void parseCanonical(final byte[] canonical) throws AccountAddressException {
    parseCanonical(canonical, false);
  }

  private static void parseCanonical(final byte[] canonical, final boolean ignoreCurveSupport)
      throws AccountAddressException {
    if (canonical.length < 4) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    final byte header = canonical[0];
    final int addressClass = decodeHeader(header);
    int cursor = 1;

    if (cursor >= canonical.length) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    final byte controllerTag = canonical[cursor++];
    if (((controllerTag == CONTROLLER_SINGLE_KEY_TAG
                || controllerTag == CONTROLLER_SINGLE_KEY_EXTENDED_TAG)
            && addressClass != 0)
        || (controllerTag == CONTROLLER_MULTISIG_TAG && addressClass != 1)) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
          "address class does not match controller tag: " + controllerTag);
    }
    switch (controllerTag) {
      case CONTROLLER_SINGLE_KEY_TAG: {
        if (cursor + 2 > canonical.length) {
          throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
        }
        final int curveId = canonical[cursor++] & 0xFF;
        if (!ignoreCurveSupport) {
          ensureCurveEnabled(curveId, "curve id " + curveId);
        }
        final int keyLen = canonical[cursor++] & 0xFF;
        final int end = cursor + keyLen;
        if (end > canonical.length) {
          throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
        }
        validateControllerPublicKey(curveId, Arrays.copyOfRange(canonical, cursor, end));
        if (end != canonical.length) {
          throw new AccountAddressException(
              AccountAddressErrorCode.UNEXPECTED_TRAILING_BYTES, "unexpected trailing bytes in canonical payload");
        }
        break;
      }
      case CONTROLLER_SINGLE_KEY_EXTENDED_TAG: {
        if (cursor + 3 > canonical.length) {
          throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
        }
        final int curveId = canonical[cursor++] & 0xFF;
        if (!ignoreCurveSupport) {
          ensureCurveEnabled(curveId, "curve id " + curveId);
        }
        final int keyLen =
            ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
        cursor += 2;
        if (keyLen <= 0xFF) {
          throw new AccountAddressException(
              AccountAddressErrorCode.INVALID_LENGTH,
              "extended single-key length must exceed 255 bytes");
        }
        final int end = cursor + keyLen;
        if (end > canonical.length) {
          throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
        }
        validateControllerPublicKey(curveId, Arrays.copyOfRange(canonical, cursor, end));
        if (end != canonical.length) {
          throw new AccountAddressException(
              AccountAddressErrorCode.UNEXPECTED_TRAILING_BYTES, "unexpected trailing bytes in canonical payload");
        }
        break;
      }
      case CONTROLLER_MULTISIG_TAG: {
        if (cursor + 5 > canonical.length) {
          throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
        }
        cursor++; // version (currently unused, but enforced for length)
        final int threshold =
            ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
        cursor += 2;
        final int memberCount =
            ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
        cursor += 2;
        if (memberCount == 0) {
          throw new AccountAddressException(
              AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: zero members");
        }
        long totalWeight = 0L;
        for (int i = 0; i < memberCount; i++) {
          if (cursor + 5 > canonical.length) {
            throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
          }
          final int curveId = canonical[cursor++] & 0xFF;
          if (!ignoreCurveSupport) {
            ensureCurveEnabled(curveId, "curve id " + curveId);
          }
          final int weight =
              ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
          cursor += 2;
          if (weight <= 0) {
            throw new AccountAddressException(
                AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: non-positive weight");
          }
          final int keyLen =
              ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
          cursor += 2;
          if (keyLen <= 0) {
            validateControllerPublicKey(curveId, new byte[0]);
            throw new AccountAddressException(
                AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: invalid key length");
          }
          if (cursor + keyLen > canonical.length) {
            throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
          }
          validateControllerPublicKey(
              curveId, Arrays.copyOfRange(canonical, cursor, cursor + keyLen));
          cursor += keyLen;
          totalWeight += weight;
        }
        if (threshold <= 0) {
          throw new AccountAddressException(
              AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: ZeroThreshold");
        }
        if (totalWeight < threshold) {
          throw new AccountAddressException(
              AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: threshold exceeds total weight");
        }
        if (cursor != canonical.length) {
          if (cursor > canonical.length) {
            throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
          }
          throw new AccountAddressException(
              AccountAddressErrorCode.UNEXPECTED_TRAILING_BYTES, "unexpected trailing bytes in canonical payload");
        }
        break;
      }
      default:
        throw new AccountAddressException(
            AccountAddressErrorCode.UNKNOWN_CONTROLLER_TAG, "unknown controller tag: " + controllerTag);
    }
  }

  private static void validateControllerPublicKey(final int curveId, final byte[] publicKey)
      throws AccountAddressException {
    if (curveId == 0x01 && !Ed25519PublicKeyAdmission.isValid(publicKey)) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_PUBLIC_KEY,
          "invalid Ed25519 public key: expected a canonical point in the prime-order subgroup");
    }
    if (curveId == 0x02 && !MlDsaPublicKeyAdmission.isValid(publicKey)) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_PUBLIC_KEY,
          "invalid ML-DSA-65 public key: expected 1952 bytes with nonzero material");
    }
  }

  private static Optional<SingleKeyPayload> extractSingleKeyPayload(
      final byte[] canonical, final boolean ignoreCurveSupport) throws AccountAddressException {
    if (canonical.length < 4) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    int cursor = 0;
    final byte header = canonical[cursor++];
    decodeHeader(header);

    if (cursor >= canonical.length) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    final byte controllerTag = canonical[cursor++];
    if (controllerTag != CONTROLLER_SINGLE_KEY_TAG
        && controllerTag != CONTROLLER_SINGLE_KEY_EXTENDED_TAG) {
      return Optional.empty();
    }
    final int lengthBytes =
        controllerTag == CONTROLLER_SINGLE_KEY_EXTENDED_TAG ? 2 : 1;
    if (cursor + 1 + lengthBytes > canonical.length) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    final int curveId = canonical[cursor++] & 0xFF;
    if (!ignoreCurveSupport) {
      ensureCurveEnabled(curveId, "curve id " + curveId);
    }
    final int keyLen;
    if (controllerTag == CONTROLLER_SINGLE_KEY_EXTENDED_TAG) {
      keyLen = ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
      cursor += 2;
      if (keyLen <= 0xFF) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_LENGTH,
            "extended single-key length must exceed 255 bytes");
      }
    } else {
      keyLen = canonical[cursor++] & 0xFF;
    }
    final int end = cursor + keyLen;
    if (end > canonical.length) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    if (end != canonical.length) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNEXPECTED_TRAILING_BYTES, "unexpected trailing bytes in canonical payload");
    }
    final byte[] key = Arrays.copyOfRange(canonical, cursor, end);
    return Optional.of(new SingleKeyPayload(curveId, key));
  }

  private static Optional<MultisigPolicyPayload> extractMultisigPayload(
      final byte[] canonical, final boolean ignoreCurveSupport) throws AccountAddressException {
    if (canonical.length < 4) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    int cursor = 0;
    final byte header = canonical[cursor++];
    decodeHeader(header);

    if (cursor >= canonical.length) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    final byte controllerTag = canonical[cursor++];
    if (controllerTag != 0x01) {
      return Optional.empty();
    }
    if (cursor + 5 > canonical.length) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
    }
    final int version = canonical[cursor++] & 0xFF;
    final int threshold =
        ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
    cursor += 2;
    final int memberCount =
        ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
    cursor += 2;
    if (memberCount == 0) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: zero members");
    }

    final List<MultisigMemberPayload> members = new ArrayList<>(memberCount);
    for (int i = 0; i < memberCount; i++) {
      if (cursor + 5 > canonical.length) {
        throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
      }
      final int curveId = canonical[cursor++] & 0xFF;
      if (!ignoreCurveSupport) {
        ensureCurveEnabled(curveId, "curve id " + curveId);
      }
      final int weight =
          ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
      cursor += 2;
      final int keyLen =
          ((canonical[cursor] & 0xFF) << 8) | (canonical[cursor + 1] & 0xFF);
      cursor += 2;
      if (keyLen <= 0) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_MULTISIG_POLICY, "InvalidMultisigPolicy: invalid key length");
      }
      if (cursor + keyLen > canonical.length) {
        throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
      }
      final byte[] key = Arrays.copyOfRange(canonical, cursor, cursor + keyLen);
      cursor += keyLen;
      validateControllerPublicKey(curveId, key);
      members.add(new MultisigMemberPayload(curveId, weight, key));
    }
    if (cursor != canonical.length) {
      if (cursor > canonical.length) {
        throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid canonical length");
      }
      throw new AccountAddressException(
          AccountAddressErrorCode.UNEXPECTED_TRAILING_BYTES, "unexpected trailing bytes in canonical payload");
    }
    return Optional.of(new MultisigPolicyPayload(version, threshold, members));
  }

  private static byte encodeHeader(final byte version, final byte classId, final byte normVersion)
      throws AccountAddressException {
    if (version < 0 || version > 0b111) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_HEADER_VERSION, "invalid address header version: " + version);
    }
    if (normVersion < 0 || normVersion > 0b11) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_NORM_VERSION, "invalid normalization version: " + normVersion);
    }
    return (byte) (((version & 0b111) << 5) | ((classId & 0b11) << 3) | ((normVersion & 0b11) << 1));
  }

  private static int decodeHeader(final byte header) throws AccountAddressException {
    final int version = (header >> 5) & 0b111;
    final int classBits = (header >> 3) & 0b11;
    final int normVersion = (header >> 1) & 0b11;
    final int extFlag = header & 0x01;
    if (version != HEADER_VERSION_V1) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_HEADER_VERSION,
          "unsupported address header version: " + version);
    }
    if (normVersion != HEADER_NORM_VERSION_V1) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_NORM_VERSION,
          "unsupported normalization version: " + normVersion);
    }
    if (extFlag != 0) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNEXPECTED_EXTENSION_FLAG, "address header reserves extension flag but it was set");
    }
    if (classBits != 0 && classBits != 1) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNKNOWN_ADDRESS_CLASS, "unknown address class: " + classBits);
    }
    return classBits;
  }

  // -- Encoding helpers --

  private static byte curveIdForAlgorithm(final String algorithm) throws AccountAddressException {
    if (algorithm.isEmpty()
        || !algorithm.equals(algorithm.trim())
        || !isPrintableAscii(algorithm)) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNSUPPORTED_ALGORITHM, "unsupported signing algorithm: " + algorithm);
    }
    final String normalized = algorithm.toLowerCase(Locale.ROOT);
    final int curveId;
    switch (normalized) {
      case "ed25519":
      case "ed":
        curveId = 0x01;
        break;
      case "ml-dsa":
      case "mldsa":
      case "ml_dsa":
      case "mldsa65":
      case "ml-dsa-65":
      case "ml_dsa_65":
      case "ml_dsa-65":
        curveId = 0x02;
        break;
      case "bls_normal":
      case "bls-normal":
      case "blsnormal":
      case "bls12-381-g1":
        curveId = 0x03;
        break;
      case "secp256k1":
      case "secp-256k1":
      case "secp":
        curveId = 0x04;
        break;
      case "bls_small":
      case "bls-small":
      case "blssmall":
      case "bls12-381-g2":
        curveId = 0x05;
        break;
      case "gost256a":
      case "gost-256-a":
      case "gost3410-2012-256-paramset-a":
        curveId = 0x0A;
        break;
      case "gost256b":
      case "gost-256-b":
      case "gost3410-2012-256-paramset-b":
        curveId = 0x0B;
        break;
      case "gost256c":
      case "gost-256-c":
      case "gost3410-2012-256-paramset-c":
        curveId = 0x0C;
        break;
      case "gost512a":
      case "gost-512-a":
      case "gost3410-2012-512-paramset-a":
        curveId = 0x0D;
        break;
      case "gost512b":
      case "gost-512-b":
      case "gost3410-2012-512-paramset-b":
        curveId = 0x0E;
        break;
      case "sm2":
      case "sm-2":
        curveId = 0x0F;
        break;
      default:
        throw new AccountAddressException(
            AccountAddressErrorCode.UNSUPPORTED_ALGORITHM, "unsupported signing algorithm: " + algorithm);
    }
    ensureCurveEnabled(curveId, "signing algorithm: " + normalized);
    return (byte) curveId;
  }

  private static boolean isPrintableAscii(final String value) {
    for (int i = 0; i < value.length(); i++) {
      final char ch = value.charAt(i);
      if (ch < 0x20 || ch > 0x7E) {
        return false;
      }
    }
    return true;
  }

  public static void configureCurveSupport(final CurveSupportConfig config) {
    final CurveSupportConfig effective = Objects.requireNonNull(config, "config");
    allowMlDsa = effective.allowMlDsa;
    allowBls = effective.allowBls;
    allowGost = effective.allowGost;
    allowSm2 = effective.allowSm2;
  }

  private static void ensureCurveEnabled(final int curveId, final String context)
      throws AccountAddressException {
    if (!isCurveEnabled(curveId)) {
      final boolean known = isKnownCurveId(curveId);
      final AccountAddressErrorCode code =
          known ? AccountAddressErrorCode.UNSUPPORTED_ALGORITHM : AccountAddressErrorCode.UNKNOWN_CURVE;
      final String reason =
          known ? context + " disabled by configuration: " + curveName(curveId) : "unknown curve id: " + curveName(curveId);
      throw new AccountAddressException(code, reason);
    }
  }

  private static boolean isCurveEnabled(final int curveId) {
    final int id = curveId & 0xFF;
    switch (id) {
      case 0x01:
        return true;
      case 0x02:
        return allowMlDsa;
      case 0x03:
      case 0x05:
        return allowBls;
      case 0x04:
        return true;
      case 0x0A:
      case 0x0B:
      case 0x0C:
      case 0x0D:
      case 0x0E:
        return allowGost;
      case 0x0F:
        return allowSm2;
      default:
        return false;
    }
  }

  private static boolean isKnownCurveId(final int curveId) {
    switch (curveId & 0xFF) {
      case 0x01:
      case 0x02:
      case 0x03:
      case 0x04:
      case 0x05:
      case 0x0A:
      case 0x0B:
      case 0x0C:
      case 0x0D:
      case 0x0E:
      case 0x0F:
        return true;
      default:
        return false;
    }
  }

  private static String curveName(final int curveId) {
    switch (curveId & 0xFF) {
      case 0x01:
        return "ed25519";
      case 0x02:
        return "ml-dsa";
      case 0x03:
        return "bls_normal";
      case 0x04:
        return "secp256k1";
      case 0x05:
        return "bls_small";
      case 0x0A:
        return "gost256a";
      case 0x0B:
        return "gost256b";
      case 0x0C:
        return "gost256c";
      case 0x0D:
        return "gost512a";
      case 0x0E:
        return "gost512b";
      case 0x0F:
        return "sm2";
      default:
        return "0x" + Integer.toHexString(curveId & 0xFF);
    }
  }

  private static String encodeI105(final byte[] canonical, final int discriminant)
      throws AccountAddressException {
    final int normalizedDiscriminant = normalizeI105Discriminant(discriminant, "i105 discriminant");
    final int[] digits = encodeBaseN(canonical, I105_BASE);
    final int[] checksum = i105ChecksumDigits(canonical);
    final StringBuilder sb = new StringBuilder();
    sb.append(i105SentinelForDiscriminant(normalizedDiscriminant));
    for (final int digit : digits) {
      sb.append(I105_ALPHABET[digit]);
    }
    for (final int digit : checksum) {
      sb.append(I105_ALPHABET[digit]);
    }
    return sb.toString();
  }

  /**
   * Decodes an I105 literal as Rust's {@code decode_i105_literal} ({@code
   * account/address/decode.rs}) does: a literal that decodes under its own sentinel must carry
   * {@code expectedDiscriminant}, and a literal that does not decode is diagnosed under the
   * expected sentinel when it starts with it (the payload's own decode error replaces the first
   * diagnosis).
   */
  private static I105Decoded decodeI105(
      final String encoded, final Integer expectedDiscriminant, final boolean ignoreCurveSupport)
      throws AccountAddressException {
    final Integer expected =
        expectedDiscriminant == null
            ? null
            : Integer.valueOf(
                normalizeI105Discriminant(
                    expectedDiscriminant.intValue(), "expected i105 discriminant"));
    final I105Decoded decoded;
    try {
      decoded = decodeI105WithEmbeddedDiscriminant(encoded, ignoreCurveSupport);
    } catch (final AccountAddressException error) {
      if (expected != null) {
        final String sentinel = i105SentinelForDiscriminant(expected.intValue());
        if (encoded.startsWith(sentinel)) {
          decodeI105Payload(encoded.substring(sentinel.length()));
        }
      }
      throw error;
    }
    if (expected != null && decoded.discriminant != expected.intValue()) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNEXPECTED_NETWORK_PREFIX,
          "unexpected i105 discriminant: expected " + expected + ", found " + decoded.discriminant);
    }
    return decoded;
  }

  /**
   * Decodes an I105 literal under the sentinel it carries, as Rust's {@code
   * decode_i105_literal_with_embedded_discriminant} does. The payload alphabet starts with the
   * digits 1 to 9, so a numeric sentinel's digits can run into the payload: every canonical
   * reading of one to five digits is tried (shortest first), each is checksummed, parsed and
   * re-encoded, and exactly one may spell the literal. Without one, the error is the first parse
   * or spelling error, else the first payload error, else a missing sentinel.
   */
  private static I105Decoded decodeI105WithEmbeddedDiscriminant(
      final String encoded, final boolean ignoreCurveSupport) throws AccountAddressException {
    final Integer named = namedI105Discriminant(encoded);
    if (named != null) {
      final String sentinel = i105SentinelForDiscriminant(named.intValue());
      return new I105Decoded(
          named.intValue(), decodeI105Payload(encoded.substring(sentinel.length())));
    }
    if (!encoded.startsWith(I105_SENTINEL_NUMERIC_PREFIX)) {
      throw missingI105Sentinel();
    }
    final String rest = encoded.substring(I105_SENTINEL_NUMERIC_PREFIX.length());
    I105Decoded decoded = null;
    AccountAddressException payloadError = null;
    AccountAddressException structuralError = null;
    for (int digits = 1; digits <= MAX_I105_NUMERIC_SENTINEL_DIGITS; digits++) {
      final Integer discriminant = numericI105SentinelCandidate(rest, digits);
      if (discriminant == null) {
        continue;
      }
      final byte[] canonical;
      try {
        canonical = decodeI105Payload(rest.substring(digits));
      } catch (final AccountAddressException error) {
        if (payloadError == null) {
          payloadError = error;
        }
        continue;
      }
      try {
        final byte[] parsed = Arrays.copyOf(canonical, canonical.length);
        parseCanonical(parsed, ignoreCurveSupport);
        ensureCanonicalI105Literal(encoded, discriminant.intValue(), new AccountAddress(parsed));
      } catch (final AccountAddressException error) {
        if (structuralError == null) {
          structuralError = error;
        }
        continue;
      }
      if (decoded != null) {
        throw new AccountAddressException(
            AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
            "i105 literal decodes under more than one numeric sentinel");
      }
      decoded = new I105Decoded(discriminant.intValue(), canonical);
    }
    if (decoded != null) {
      return decoded;
    }
    if (structuralError != null) {
      throw structuralError;
    }
    if (payloadError != null) {
      throw payloadError;
    }
    throw missingI105Sentinel();
  }

  /**
   * The discriminant of a canonical numeric sentinel of {@code digits} decimal digits at the start
   * of {@code rest}, as Rust's {@code numeric_i105_sentinel_candidate} reads it: at most {@code
   * u16}, no leading zero, and not a named chain spelled as a number.
   */
  private static Integer numericI105SentinelCandidate(final String rest, final int digits) {
    if (rest.length() < digits) {
      return null;
    }
    for (int index = 0; index < digits; index++) {
      final char symbol = rest.charAt(index);
      if (symbol < '0' || symbol > '9') {
        return null;
      }
    }
    final String text = rest.substring(0, digits);
    final int discriminant = Integer.parseInt(text);
    if (discriminant > I105_DISCRIMINANT_MAX) {
      return null;
    }
    if (!i105SentinelForDiscriminant(discriminant).equals(I105_SENTINEL_NUMERIC_PREFIX + text)) {
      return null;
    }
    return Integer.valueOf(discriminant);
  }

  private static Integer namedI105Discriminant(final String encoded) {
    if (encoded.startsWith(I105_SENTINEL_SORA)) {
      return Integer.valueOf(DEFAULT_I105_DISCRIMINANT);
    }
    if (encoded.startsWith(I105_SENTINEL_TEST)) {
      return Integer.valueOf(0x0171);
    }
    if (encoded.startsWith(I105_SENTINEL_DEV)) {
      return Integer.valueOf(0x0000);
    }
    return null;
  }

  private static AccountAddressException missingI105Sentinel() {
    return new AccountAddressException(
        AccountAddressErrorCode.MISSING_I105_SENTINEL,
        "i105 address is missing the expected chain-discriminant sentinel");
  }

  private static byte[] decodeI105Payload(final String payload) throws AccountAddressException {
    final List<Integer> digits = new ArrayList<>();
    for (int index = 0; index < payload.length(); index++) {
      final String candidate = String.valueOf(payload.charAt(index));
      final Integer digit = lookupI105Digit(candidate);
      if (digit == null) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_I105_CHAR,
            "invalid i105 alphabet symbol: " + payload.charAt(index));
      }
      digits.add(digit);
    }
    if (digits.size() <= I105_CHECKSUM_LEN) {
      throw new AccountAddressException(
          AccountAddressErrorCode.I105_TOO_SHORT, "i105 address is too short");
    }
    final int splitAt = digits.size() - I105_CHECKSUM_LEN;
    final int[] dataDigits = new int[splitAt];
    for (int i = 0; i < splitAt; i++) {
      dataDigits[i] = digits.get(i);
    }
    final int[] checksumDigits = new int[I105_CHECKSUM_LEN];
    for (int i = 0; i < I105_CHECKSUM_LEN; i++) {
      checksumDigits[i] = digits.get(splitAt + i);
    }
    final byte[] canonical = decodeBaseN(dataDigits, I105_BASE);
    if (!Arrays.equals(checksumDigits, i105ChecksumDigits(canonical))) {
      throw new AccountAddressException(
          AccountAddressErrorCode.CHECKSUM_MISMATCH, "i105 checksum mismatch");
    }
    return canonical;
  }

  private static Integer lookupI105Digit(final String symbol) {
    for (int i = 0; i < I105_ALPHABET.length; i++) {
      if (I105_ALPHABET[i].equals(symbol)) {
        return Integer.valueOf(i);
      }
    }
    return null;
  }

  private static int normalizeI105Discriminant(final int discriminant, final String context)
      throws AccountAddressException {
    if (discriminant < 0 || discriminant > I105_DISCRIMINANT_MAX) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_I105_PREFIX,
          context + " out of range: " + discriminant);
    }
    return discriminant;
  }

  private static String i105SentinelForDiscriminant(final int discriminant) {
    switch (discriminant) {
      case DEFAULT_I105_DISCRIMINANT:
        return I105_SENTINEL_SORA;
      case 0x0171:
        return I105_SENTINEL_TEST;
      case 0x0000:
        return I105_SENTINEL_DEV;
      default:
        return I105_SENTINEL_NUMERIC_PREFIX + discriminant;
    }
  }

  private static int[] encodeBaseN(final byte[] input, final int base) throws AccountAddressException {
    if (base < 2) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_I105_BASE,
          "invalid base for encoding");
    }
    if (input.length == 0) {
      return new int[] { 0 };
    }
    final int[] value = new int[input.length];
    for (int i = 0; i < input.length; i++) {
      value[i] = input[i] & 0xFF;
    }
    int leadingZeros = 0;
    while (leadingZeros < value.length && value[leadingZeros] == 0) {
      leadingZeros++;
    }
    final List<Integer> digits = new ArrayList<>();
    int start = leadingZeros;
    while (start < value.length) {
      int remainder = 0;
      for (int i = start; i < value.length; i++) {
        final int acc = (remainder << 8) | value[i];
        value[i] = acc / base;
        remainder = acc % base;
      }
      digits.add(remainder);
      while (start < value.length && value[start] == 0) {
        start++;
      }
    }
    for (int i = 0; i < leadingZeros; i++) {
      digits.add(0);
    }
    if (digits.isEmpty()) {
      digits.add(0);
    }
    Collections.reverse(digits);
    final int[] result = new int[digits.size()];
    for (int i = 0; i < digits.size(); i++) {
      result[i] = digits.get(i);
    }
    return result;
  }

  private static byte[] decodeBaseN(final int[] digits, final int base) throws AccountAddressException {
    if (base < 2) {
      throw new AccountAddressException(
          AccountAddressErrorCode.INVALID_I105_BASE,
          "invalid base for decoding");
    }
    if (digits.length == 0) {
      throw new AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "invalid length for address payload");
    }
    for (final int digit : digits) {
      if (digit < 0 || digit >= base) {
        throw new AccountAddressException(
            AccountAddressErrorCode.INVALID_I105_DIGIT,
            "invalid digit " + digit + " for base " + base);
      }
    }
    final int[] value = Arrays.copyOf(digits, digits.length);
    int leadingZeros = 0;
    while (leadingZeros < value.length && value[leadingZeros] == 0) {
      leadingZeros++;
    }
    final List<Byte> bytes = new ArrayList<>();
    int start = leadingZeros;
    while (start < value.length) {
      int remainder = 0;
      for (int i = start; i < value.length; i++) {
        final int acc = remainder * base + value[i];
        value[i] = acc / 256;
        remainder = acc % 256;
      }
      bytes.add((byte) remainder);
      while (start < value.length && value[start] == 0) {
        start++;
      }
    }
    for (int i = 0; i < leadingZeros; i++) {
      bytes.add((byte) 0);
    }
    if (bytes.isEmpty()) {
      bytes.add((byte) 0);
    }
    Collections.reverse(bytes);
    final byte[] result = new byte[bytes.size()];
    for (int i = 0; i < bytes.size(); i++) {
      result[i] = bytes.get(i);
    }
    return result;
  }

  private static int[] convertToBase32(final byte[] data) {
    int acc = 0;
    int bits = 0;
    final List<Integer> out = new ArrayList<>();
    for (final byte datum : data) {
      acc = (acc << 8) | (datum & 0xFF);
      bits += 8;
      while (bits >= 5) {
        bits -= 5;
        out.add((acc >> bits) & 0x1F);
      }
    }
    if (bits > 0) {
      out.add((acc << (5 - bits)) & 0x1F);
    }
    final int[] result = new int[out.size()];
    for (int i = 0; i < out.size(); i++) {
      result[i] = out.get(i);
    }
    return result;
  }

  private static int bech32Polymod(final int[] values) {
    final int[] generators = {
        0x3b6a57b2,
        0x26508e6d,
        0x1ea119fa,
        0x3d4233dd,
        0x2a1462b3
    };
    int chk = 1;
    for (final int value : values) {
      final int top = chk >>> 25;
      chk = ((chk & 0x1ff_ffff) << 5) ^ value;
      for (int i = 0; i < generators.length; i++) {
        if (((top >>> i) & 1) == 1) {
          chk ^= generators[i];
        }
      }
    }
    return chk;
  }

  private static int[] expandHrp(final String hrp) {
    final int[] result = new int[hrp.length() * 2 + 1];
    int cursor = 0;
    for (int i = 0; i < hrp.length(); i++) {
      result[cursor++] = hrp.charAt(i) >>> 5;
    }
    result[cursor++] = 0;
    for (int i = 0; i < hrp.length(); i++) {
      result[cursor++] = hrp.charAt(i) & 0x1F;
    }
    return result;
  }

  private static int[] bech32mChecksum(final int[] data) {
    final int[] hrp = expandHrp("snx");
    final int[] values = new int[hrp.length + data.length + I105_CHECKSUM_LEN];
    System.arraycopy(hrp, 0, values, 0, hrp.length);
    System.arraycopy(data, 0, values, hrp.length, data.length);
    final int polymod = bech32Polymod(values) ^ BECH32M_CONST;
    final int[] result = new int[I105_CHECKSUM_LEN];
    for (int i = 0; i < I105_CHECKSUM_LEN; i++) {
      result[i] = (polymod >>> (5 * (I105_CHECKSUM_LEN - 1 - i))) & 0x1F;
    }
    return result;
  }

  private static int[] i105ChecksumDigits(final byte[] canonical) {
    return bech32mChecksum(convertToBase32(canonical));
  }

  private static final class I105Decoded {
    private final int discriminant;
    private final byte[] canonical;

    private I105Decoded(final int discriminant, final byte[] canonical) {
      this.discriminant = discriminant;
      this.canonical = canonical;
    }
  }

  private static void ensureCanonicalI105Literal(
      final String literal, final int discriminant, final AccountAddress address)
      throws AccountAddressException {
    final String canonical = address.toI105(discriminant);
    if (!canonical.equals(literal)) {
      throw new AccountAddressException(
          AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
          "account address literals must use canonical I105 form");
    }
  }

  private static String bytesToHex(final byte[] bytes) {
    final StringBuilder sb = new StringBuilder(bytes.length * 2);
    for (final byte b : bytes) {
      sb.append(String.format("%02x", b & 0xFF));
    }
    return sb.toString();
  }

  public static final class CurveSupportConfig {
    public final boolean allowMlDsa;
    public final boolean allowBls;
    public final boolean allowGost;
    public final boolean allowSm2;

    private CurveSupportConfig(
        final boolean allowMlDsa,
        final boolean allowBls,
        final boolean allowGost,
        final boolean allowSm2) {
      this.allowMlDsa = allowMlDsa;
      this.allowBls = allowBls;
      this.allowGost = allowGost;
      this.allowSm2 = allowSm2;
    }

    public static CurveSupportConfig ed25519Only() {
      return new CurveSupportConfig(false, false, false, false);
    }

    public static Builder builder() {
      return new Builder();
    }

    public static final class Builder {
      private boolean allowMlDsa;
      private boolean allowBls;
      private boolean allowGost;
      private boolean allowSm2;

      public Builder allowMlDsa(final boolean value) {
        this.allowMlDsa = value;
        return this;
      }

      public Builder allowBls(final boolean value) {
        this.allowBls = value;
        return this;
      }

      public Builder allowGost(final boolean value) {
        this.allowGost = value;
        return this;
      }

      public Builder allowSm2(final boolean value) {
        this.allowSm2 = value;
        return this;
      }

      public CurveSupportConfig build() {
        return new CurveSupportConfig(allowMlDsa, allowBls, allowGost, allowSm2);
      }
    }
  }
}
