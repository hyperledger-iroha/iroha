package org.hyperledger.iroha.android.subscriptions;

import java.nio.charset.StandardCharsets;
import java.util.Map;
import org.hyperledger.iroha.android.client.JsonNumbers;
import org.hyperledger.iroha.android.client.JsonParser;
import org.hyperledger.iroha.sdk.subscriptions.SubscriptionRecord;

/** JSON parser for subscription Torii endpoints. */
public final class SubscriptionJsonParser {

  private SubscriptionJsonParser() {}

  public static SubscriptionPlanCreateResponse parsePlanCreateResponse(final byte[] payload) {
    final Map<String, Object> object = expectObject(parse(payload), "root");
    final boolean ok = asBoolean(object.get("ok"), "ok");
    final String planId = asString(object.get("plan_id"), "plan_id");
    final String txHashHex = transactionHash(object.get("tx_hash_hex"), "tx_hash_hex");
    return new SubscriptionPlanCreateResponse(ok, planId, txHashHex);
  }

  public static SubscriptionCreateResponse parseSubscriptionCreateResponse(final byte[] payload) {
    final Map<String, Object> object = expectObject(parse(payload), "root");
    final boolean ok = asBoolean(object.get("ok"), "ok");
    final String subscriptionId = asString(object.get("subscription_id"), "subscription_id");
    final String billingTriggerId =
        asString(object.get("billing_trigger_id"), "billing_trigger_id");
    final String usageTriggerId =
        asOptionalString(object.get("usage_trigger_id"), "usage_trigger_id");
    final long firstChargeMs =
        asNonNegativeLong(object.get("first_charge_ms"), "first_charge_ms");
    final String txHashHex = transactionHash(object.get("tx_hash_hex"), "tx_hash_hex");
    return new SubscriptionCreateResponse(
        ok, subscriptionId, billingTriggerId, usageTriggerId, firstChargeMs, txHashHex);
  }

  public static SubscriptionRecord parseSubscriptionRecord(final byte[] payload) {
    return parseSubscriptionRecord(parse(payload), "root");
  }

  public static SubscriptionActionResponse parseActionResponse(final byte[] payload) {
    final Map<String, Object> object = expectObject(parse(payload), "root");
    final boolean ok = asBoolean(object.get("ok"), "ok");
    final String subscriptionId = asString(object.get("subscription_id"), "subscription_id");
    final String txHashHex = transactionHash(object.get("tx_hash_hex"), "tx_hash_hex");
    return new SubscriptionActionResponse(ok, subscriptionId, txHashHex);
  }

  private static Object parse(final byte[] payload) {
    final String json = new String(payload, StandardCharsets.UTF_8).trim();
    if (json.isEmpty()) {
      throw new IllegalStateException("Empty JSON payload");
    }
    return JsonParser.parse(json);
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> expectObject(final Object value, final String path) {
    if (!(value instanceof Map)) {
      throw new IllegalStateException(path + " is not a JSON object");
    }
    return (Map<String, Object>) value;
  }

  private static String asString(final Object value, final String path) {
    if (value instanceof String string) {
      return string;
    }
    throw new IllegalStateException(path + " must be a string");
  }

  private static String transactionHash(final Object value, final String path) {
    final String literal = asString(value, path);
    if (!literal.matches("[0-9a-f]{63}[13579bdf]")) {
      throw new IllegalStateException(
          path + " must match [0-9a-f]{63}[13579bdf] with the Iroha HashOf marker");
    }
    return literal;
  }

  private static String asOptionalString(final Object value, final String path) {
    if (value == null) {
      return null;
    }
    if (value instanceof String string) {
      return string;
    }
    throw new IllegalStateException(path + " must be a string when present");
  }

  private static boolean asBoolean(final Object value, final String path) {
    if (!(value instanceof Boolean bool)) {
      throw new IllegalStateException(path + " is missing");
    }
    return bool.booleanValue();
  }

  private static long asLong(final Object value, final String path) {
    return JsonNumbers.asLongAllowingIntegralFloat(value, path);
  }

  private static long asNonNegativeLong(final Object value, final String path) {
    final long parsed = asLong(value, path);
    if (parsed < 0L) {
      throw new IllegalStateException(path + " must be non-negative");
    }
    return parsed;
  }

  private static SubscriptionRecord parseSubscriptionRecord(
      final Object value, final String path) {
    final Map<String, Object> entry = expectObject(value, path);
    final String subscriptionId = asString(entry.get("subscription_id"), path + ".subscription_id");
    final Map<String, Object> subscription =
        expectObject(entry.get("subscription"), path + ".subscription");
    final Map<String, Object> invoice =
        asOptionalObject(entry.get("invoice"), path + ".invoice");
    final Map<String, Object> plan = asOptionalObject(entry.get("plan"), path + ".plan");
    return new SubscriptionRecord(subscriptionId, subscription, invoice, plan);
  }

  private static Map<String, Object> asOptionalObject(final Object value, final String path) {
    if (value == null) {
      return null;
    }
    return expectObject(value, path);
  }
}
