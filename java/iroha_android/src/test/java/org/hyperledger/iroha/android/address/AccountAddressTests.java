package org.hyperledger.iroha.android.address;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import org.hyperledger.iroha.android.testing.SimpleJson;

/**
 * Java consumer tests of the {@link AccountAddress} facade over the canonical Kotlin account ID
 * commitment ({@code specs/account_id_commitment.md}), against {@code
 * fixtures/account/id_commitment_vectors.json}. The Kotlin suites {@code AccountAddressTest} and
 * {@code AccountAddressNativeTest} own the implementation coverage; this suite checks that the
 * facade carries the same bytes, literals and error codes to Java callers.
 *
 * <p>Parser refusals and discriminant detection run without the native library; every successful
 * construction runs the Kotlin native validator, so the round-trip checks run last and need it.
 */
public final class AccountAddressTests {
  private static final String VECTORS = "fixtures/account/id_commitment_vectors.json";
  private static final int SORA = 753;
  private static final int TEST = 369;

  private AccountAddressTests() {}

  public static void main(final String[] args) throws Exception {
    final Map<String, Object> vectors = vectors();
    errorCodesMirrorTheKotlinCodes();
    negativeVectorsAreRefusedWithTheirCodesWithoutNative(vectors);
    literalsCarryTheirDiscriminantWithoutNative(vectors);
    nonCanonicalLiteralsAreRefusedWithoutNative(vectors);
    commitmentVectorsRoundTripThroughTheFacade(vectors);
    System.out.println("[IrohaAndroid] Account address tests passed.");
  }

  private static void errorCodesMirrorTheKotlinCodes() {
    final List<String> java = new ArrayList<>();
    for (final AccountAddress.AccountAddressErrorCode code :
        AccountAddress.AccountAddressErrorCode.values()) {
      java.add(code.name() + "=" + code.value());
    }
    final List<String> kotlin = new ArrayList<>();
    for (final org.hyperledger.iroha.sdk.address.AccountAddressErrorCode code :
        org.hyperledger.iroha.sdk.address.AccountAddressErrorCode.values()) {
      kotlin.add(code.name() + "=" + code.getCode());
    }
    check(java.equals(kotlin), "Java error codes must mirror the Kotlin codes: " + java);
  }

  private static void negativeVectorsAreRefusedWithTheirCodesWithoutNative(
      final Map<String, Object> vectors) throws Exception {
    int checked = 0;
    for (final Map<String, Object> vector : list(vectors, "negative")) {
      if (!"error".equals(vector.get("outcome"))) {
        continue;
      }
      final String name = string(vector, "case_id");
      final String layer = string(vector, "layer");
      final AccountAddress.AccountAddressException error;
      if ("id_bytes".equals(layer)) {
        error = refused(() -> AccountAddress.fromCanonicalBytes(hex(string(vector, "input_hex"))));
        check(string(vector, "expected_error").equals(error.getCodeValue()), name + ": " + error.getCodeValue());
      } else if ("i105".equals(layer)) {
        final int discriminant = ((Number) vector.get("chain_discriminant")).intValue();
        error = refused(() -> AccountAddress.fromI105(string(vector, "input"), discriminant));
        check(string(vector, "expected_error").equals(error.getCodeValue()), name + ": " + error.getCodeValue());
      } else if ("hex".equals(layer)) {
        error = refused(() -> AccountAddress.parseEncoded(string(vector, "input"), null));
        check(
            error.getCode() == AccountAddress.AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
            name + ": hex is not an account literal");
      } else {
        continue;
      }
      check(error.getCode() != AccountAddress.AccountAddressErrorCode.NATIVE_BRIDGE_UNAVAILABLE, name);
      checked++;
    }
    check(checked == 13, "expected 13 refused vectors, checked " + checked);
  }

  private static void literalsCarryTheirDiscriminantWithoutNative(
      final Map<String, Object> vectors) {
    for (final Map<String, Object> vector : list(vectors, "positive")) {
      final Map<String, Object> literals = map(vector.get("i105"), string(vector, "case_id"));
      check(
          Objects.equals(SORA, AccountAddress.detectI105Discriminant(string(literals, "sora"))),
          string(vector, "case_id") + ": sora");
      check(
          Objects.equals(TEST, AccountAddress.detectI105Discriminant(string(literals, "test"))),
          string(vector, "case_id") + ": test");
    }
    check(AccountAddress.detectI105Discriminant(null) == null, "null literal");
    check(AccountAddress.detectI105Discriminant("not-an-account") == null, "foreign literal");
  }

  private static void nonCanonicalLiteralsAreRefusedWithoutNative(final Map<String, Object> vectors)
      throws Exception {
    final Map<String, Object> v1 = positive(vectors, "V1");
    final String literal = string(map(v1.get("i105"), "V1"), "sora");
    final AccountAddress.AccountAddressException fullwidthSentinel =
        refused(() -> AccountAddress.fromI105(literal.replaceFirst("sora", "ｓｏｒａ"), SORA));
    check(
        fullwidthSentinel.getCode() == AccountAddress.AccountAddressErrorCode.MISSING_I105_SENTINEL,
        "fullwidth sentinel: " + fullwidthSentinel.getCodeValue());
    final AccountAddress.AccountAddressException fullwidthKana =
        refused(() -> AccountAddress.fromI105(literal.replaceFirst("ｺ", "コ"), SORA));
    check(
        fullwidthKana.getCode() == AccountAddress.AccountAddressErrorCode.INVALID_I105_CHAR,
        "fullwidth kana: " + fullwidthKana.getCodeValue());
    final AccountAddress.AccountAddressException wrongChain =
        refused(() -> AccountAddress.fromI105(literal, TEST));
    check(
        wrongChain.getCode() == AccountAddress.AccountAddressErrorCode.UNEXPECTED_NETWORK_PREFIX,
        "wrong chain: " + wrongChain.getCodeValue());
    final AccountAddress.AccountAddressException domain =
        refused(() -> AccountAddress.parseEncoded(literal + "@wonderland", SORA));
    check(
        domain.getCode() == AccountAddress.AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
        "@domain: " + domain.getCodeValue());
    final byte[] id = hex(string(v1, "id_hex"));
    final AccountAddress.AccountAddressException trailing =
        refused(() -> AccountAddress.fromCanonicalBytes(Arrays.copyOf(id, id.length + 1)));
    check(
        trailing.getCode() == AccountAddress.AccountAddressErrorCode.INVALID_LENGTH,
        "trailing byte: " + trailing.getCodeValue());
  }

  /** Needs the native address validator: every successful construction runs it. */
  private static void commitmentVectorsRoundTripThroughTheFacade(final Map<String, Object> vectors)
      throws Exception {
    for (final Map<String, Object> vector : list(vectors, "positive")) {
      final String name = string(vector, "case_id");
      final byte[] id = hex(string(vector, "id_hex"));
      final Map<String, Object> literals = map(vector.get("i105"), name);
      final List<AccountAddress> entries = new ArrayList<>();
      entries.add(AccountAddress.fromCanonicalBytes(id));
      entries.add(AccountAddress.fromI105(string(literals, "sora"), SORA));
      entries.add(AccountAddress.fromI105(string(literals, "test"), null));
      entries.add(AccountAddress.parseEncoded(string(literals, "test"), TEST));
      for (final AccountAddress address : entries) {
        check(Arrays.equals(id, address.canonicalBytes()), name + ": ID bytes");
        check(string(vector, "canonical_hex").equals(address.canonicalHex()), name + ": hex");
        check(string(literals, "sora").equals(address.toI105(SORA)), name + ": sora literal");
        check(string(literals, "test").equals(address.toI105(TEST)), name + ": test literal");
        check(address.displayFormats().i105.equals(string(literals, "sora")), name + ": display");
      }
      final Map<String, Object> controller =
          vector.get("controller") == null ? null : map(vector.get("controller"), name);
      if (controller == null) {
        continue;
      }
      if ("single".equals(controller.get("kind"))) {
        final AccountAddress built =
            AccountAddress.fromAccount(
                hex(string(controller, "public_key_hex")), string(controller, "algorithm"));
        check(Arrays.equals(id, built.canonicalBytes()), name + ": single-key rebuild");
      } else if ("multisig".equals(controller.get("kind"))) {
        final List<AccountAddress.MultisigMemberPayload> members = new ArrayList<>();
        for (final Map<String, Object> member : list(controller, "members")) {
          members.add(
              AccountAddress.MultisigMemberPayload.of(
                  ((Number) member.get("curve_id")).intValue(),
                  ((Number) member.get("weight")).intValue(),
                  hex(string(member, "public_key_hex"))));
        }
        final List<AccountAddress.MultisigMemberPayload> reversed = new ArrayList<>(members);
        Collections.reverse(reversed);
        for (final List<AccountAddress.MultisigMemberPayload> order : List.of(members, reversed)) {
          final AccountAddress built =
              AccountAddress.fromMultisigPolicy(
                  AccountAddress.MultisigPolicyPayload.of(
                      ((Number) controller.get("version")).intValue(),
                      ((Number) controller.get("threshold")).intValue(),
                      order));
          check(Arrays.equals(id, built.canonicalBytes()), name + ": multisig rebuild");
        }
      }
    }
  }

  @FunctionalInterface
  private interface Construct {
    Object run() throws AccountAddress.AccountAddressException;
  }

  private static AccountAddress.AccountAddressException refused(final Construct construct) {
    try {
      construct.run();
    } catch (final AccountAddress.AccountAddressException error) {
      return error;
    }
    throw new AssertionError("expected an AccountAddressException");
  }

  private static void check(final boolean condition, final String message) {
    if (!condition) {
      throw new AssertionError(message);
    }
  }

  private static Map<String, Object> vectors() throws Exception {
    final String json = new String(Files.readAllBytes(resolveFixturePath(VECTORS)), StandardCharsets.UTF_8);
    final Map<String, Object> root = map(SimpleJson.parse(json), "<root>");
    check("iroha.account.id-commitment-vectors.v1".equals(root.get("schema")), "schema");
    return root;
  }

  private static Map<String, Object> positive(final Map<String, Object> vectors, final String caseId) {
    for (final Map<String, Object> vector : list(vectors, "positive")) {
      if (caseId.equals(vector.get("case_id"))) {
        return vector;
      }
    }
    throw new IllegalStateException("missing vector " + caseId);
  }

  private static Path resolveFixturePath(final String fixtureRelative) {
    Path candidate = Path.of(fixtureRelative);
    for (int depth = 0; depth < 6; depth++) {
      if (Files.exists(candidate)) {
        return candidate.normalize();
      }
      candidate = Path.of("..").resolve(candidate);
    }
    throw new IllegalStateException("Unable to locate fixture at or above: " + fixtureRelative);
  }

  private static Map<String, Object> map(final Object value, final String context) {
    if (!(value instanceof Map<?, ?> raw)) {
      throw new IllegalStateException(context + ": expected an object");
    }
    final Map<String, Object> map = new LinkedHashMap<>();
    raw.forEach((key, val) -> map.put(Objects.toString(key), val));
    return map;
  }

  private static List<Map<String, Object>> list(final Map<String, Object> owner, final String field) {
    if (!(owner.get(field) instanceof List<?> raw)) {
      throw new IllegalStateException(field + ": expected an array");
    }
    final List<Map<String, Object>> out = new ArrayList<>(raw.size());
    for (final Object entry : raw) {
      out.add(map(entry, field + "[]"));
    }
    return out;
  }

  private static String string(final Map<String, Object> owner, final String field) {
    if (!(owner.get(field) instanceof String value)) {
      throw new IllegalStateException(field + ": expected a string");
    }
    return value;
  }

  private static byte[] hex(final String text) {
    final String digits = text.startsWith("0x") ? text.substring(2) : text;
    final byte[] out = new byte[digits.length() / 2];
    for (int index = 0; index < out.length; index++) {
      out[index] = (byte) Integer.parseInt(digits.substring(2 * index, 2 * index + 2), 16);
    }
    return out;
  }
}
