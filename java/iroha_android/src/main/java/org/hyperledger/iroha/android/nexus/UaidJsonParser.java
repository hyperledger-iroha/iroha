package org.hyperledger.iroha.android.nexus;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import org.hyperledger.iroha.android.client.JsonNumbers;
import org.hyperledger.iroha.android.client.JsonParser;
import org.hyperledger.iroha.android.numeric.NumericV1;
import org.hyperledger.iroha.android.nexus.UaidPortfolioResponse.UaidPortfolioAccount;
import org.hyperledger.iroha.android.nexus.UaidPortfolioResponse.UaidPortfolioAsset;
import org.hyperledger.iroha.android.nexus.UaidPortfolioResponse.UaidPortfolioDataspace;
import org.hyperledger.iroha.android.nexus.UaidPortfolioResponse.UaidPortfolioTotals;

/** Exact first-release JSON parser for UAID responses. */
public final class UaidJsonParser {

  private UaidJsonParser() {}

  public static UaidPortfolioResponse parsePortfolio(final byte[] payload) {
    final Map<String, Object> root =
        exactObject(
            parse(payload),
            "uaid portfolio",
            Set.of("uaid", "totals", "dataspaces"));
    final String uaid =
        UaidLiteral.canonicalize(
            exactString(root.get("uaid"), "uaid portfolio.uaid"),
            "uaid portfolio.uaid");
    final Map<String, Object> totalsObject =
        exactObject(
            root.get("totals"),
            "uaid portfolio.totals",
            Set.of("accounts", "positions"));
    final UaidPortfolioTotals totals =
        new UaidPortfolioTotals(
            asUnsignedLong(totalsObject.get("accounts"), "uaid portfolio.totals.accounts"),
            asUnsignedLong(totalsObject.get("positions"), "uaid portfolio.totals.positions"));
    final List<Object> dataspaceItems =
        requiredArray(root.get("dataspaces"), "uaid portfolio.dataspaces");
    final List<UaidPortfolioDataspace> dataspaces = new ArrayList<>(dataspaceItems.size());
    for (int i = 0; i < dataspaceItems.size(); i++) {
      dataspaces.add(parsePortfolioDataspace(dataspaceItems.get(i), i));
    }
    return new UaidPortfolioResponse(uaid, totals, dataspaces);
  }

  public static UaidBindingsResponse parseBindings(final byte[] payload) {
    final Map<String, Object> root =
        exactObject(
            parse(payload), "uaid bindings", Set.of("uaid", "dataspaces"));
    final String uaid =
        UaidLiteral.canonicalize(
            exactString(root.get("uaid"), "uaid bindings.uaid"),
            "uaid bindings.uaid");
    final List<Object> dataspaceItems =
        requiredArray(root.get("dataspaces"), "uaid bindings.dataspaces");
    final List<UaidBindingsResponse.UaidBindingsDataspace> dataspaces =
        new ArrayList<>(dataspaceItems.size());
    for (int i = 0; i < dataspaceItems.size(); i++) {
      final String path = "uaid bindings.dataspaces[" + i + "]";
      final Map<String, Object> entry =
          exactObject(
              dataspaceItems.get(i),
              path,
              Set.of("dataspace_id", "dataspace_alias", "accounts"));
      dataspaces.add(
          new UaidBindingsResponse.UaidBindingsDataspace(
              asUnsignedLong(entry.get("dataspace_id"), path + ".dataspace_id"),
              nullableExactString(entry.get("dataspace_alias"), path + ".dataspace_alias"),
              exactStringList(entry.get("accounts"), path + ".accounts")));
    }
    return new UaidBindingsResponse(uaid, dataspaces);
  }

  private static UaidPortfolioDataspace parsePortfolioDataspace(
      final Object value, final int index) {
    final String path = "uaid portfolio.dataspaces[" + index + "]";
    final Map<String, Object> entry =
        exactObject(
            value,
            path,
            Set.of("dataspace_id", "dataspace_alias", "accounts"));
    final List<Object> accountItems = requiredArray(entry.get("accounts"), path + ".accounts");
    final List<UaidPortfolioAccount> accounts = new ArrayList<>(accountItems.size());
    for (int i = 0; i < accountItems.size(); i++) {
      accounts.add(parsePortfolioAccount(accountItems.get(i), path + ".accounts[" + i + "]"));
    }
    return new UaidPortfolioDataspace(
        asUnsignedLong(entry.get("dataspace_id"), path + ".dataspace_id"),
        nullableExactString(entry.get("dataspace_alias"), path + ".dataspace_alias"),
        accounts);
  }

  private static UaidPortfolioAccount parsePortfolioAccount(
      final Object value, final String path) {
    final Map<String, Object> account =
        exactObject(value, path, Set.of("account_id", "label", "assets"));
    final List<Object> assetItems = requiredArray(account.get("assets"), path + ".assets");
    final List<UaidPortfolioAsset> assets = new ArrayList<>(assetItems.size());
    for (int i = 0; i < assetItems.size(); i++) {
      final String assetPath = path + ".assets[" + i + "]";
      final Map<String, Object> asset =
          exactObject(
              assetItems.get(i),
              assetPath,
              Set.of("asset_id", "asset_definition_id", "quantity"));
      assets.add(
          new UaidPortfolioAsset(
              exactString(asset.get("asset_id"), assetPath + ".asset_id"),
              exactString(
                  asset.get("asset_definition_id"), assetPath + ".asset_definition_id"),
              NumericV1.decodeQuantityJsonValue(asset.get("quantity")).toString()));
    }
    return new UaidPortfolioAccount(
        exactString(account.get("account_id"), path + ".account_id"),
        nullableExactString(account.get("label"), path + ".label"),
        assets);
  }

  private static Object parse(final byte[] payload) {
    if (payload == null || payload.length == 0) {
      throw new IllegalStateException("UAID endpoint returned an empty payload");
    }
    final String json = new String(payload, StandardCharsets.UTF_8).trim();
    if (json.isEmpty()) {
      throw new IllegalStateException("UAID endpoint returned a blank payload");
    }
    final Object parsed = JsonParser.parse(json);
    if (parsed == null) {
      throw new IllegalStateException("UAID endpoint returned null JSON");
    }
    return parsed;
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> expectObject(final Object value, final String path) {
    if (!(value instanceof Map<?, ?> map)) {
      throw new IllegalStateException(path + " must be a JSON object");
    }
    if (!map.keySet().stream().allMatch(String.class::isInstance)) {
      throw new IllegalStateException(path + " field names must be strings");
    }
    return (Map<String, Object>) map;
  }

  private static Map<String, Object> exactObject(
      final Object value, final String path, final Set<String> required) {
    return exactObject(value, path, required, Set.of());
  }

  private static Map<String, Object> exactObject(
      final Object value,
      final String path,
      final Set<String> required,
      final Set<String> optional) {
    final Map<String, Object> object = expectObject(value, path);
    final Set<String> allowed = new HashSet<>(required);
    allowed.addAll(optional);
    final Set<String> unknown = new HashSet<>(object.keySet());
    unknown.removeAll(allowed);
    if (!unknown.isEmpty()) {
      throw new IllegalStateException(path + " contains unknown fields: " + unknown);
    }
    final Set<String> missing = new HashSet<>(required);
    missing.removeAll(object.keySet());
    if (!missing.isEmpty()) {
      throw new IllegalStateException(path + " is missing required fields: " + missing);
    }
    return object;
  }

  @SuppressWarnings("unchecked")
  private static List<Object> requiredArray(final Object value, final String path) {
    if (!(value instanceof List<?> list)) {
      throw new IllegalStateException(path + " must be a JSON array");
    }
    return (List<Object>) list;
  }

  private static String asString(final Object value, final String path) {
    if (!(value instanceof String string)) {
      throw new IllegalStateException(path + " must be a string");
    }
    return string;
  }

  private static String exactString(final Object value, final String path) {
    final String string = asString(value, path);
    if (string.isEmpty()) {
      throw new IllegalStateException(path + " must not be empty");
    }
    if (!string.trim().equals(string)) {
      throw new IllegalStateException(path + " must not contain surrounding whitespace");
    }
    return string;
  }

  private static String nullableExactString(final Object value, final String path) {
    return value == null ? null : exactString(value, path);
  }

  private static long asUnsignedLong(final Object value, final String path) {
    final long parsed = JsonNumbers.asLong(value, path);
    if (parsed < 0L) {
      throw new IllegalStateException(path + " must be an unsigned integer");
    }
    return parsed;
  }

  private static List<String> exactStringList(final Object value, final String path) {
    final List<Object> items = requiredArray(value, path);
    final List<String> strings = new ArrayList<>(items.size());
    for (int i = 0; i < items.size(); i++) {
      strings.add(exactString(items.get(i), path + "[" + i + "]"));
    }
    return List.copyOf(strings);
  }

}
