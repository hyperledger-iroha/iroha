package org.hyperledger.iroha.android.nexus;

import java.nio.charset.StandardCharsets;
import java.util.function.Consumer;

/** Focused exact-contract tests for UAID portfolio and binding responses. */
public final class UaidJsonParserTests {

  private static final String UAID =
      "uaid:0f4d86b20839a8ddbe8a1a3d21cf1c502d49f3f79f0fa1cd88d5f24c56c0ab11";

  private UaidJsonParserTests() {}

  public static void main(final String[] args) {
    parsesPortfolioPayload();
    rejectsRetiredPortfolioPayload();
    rejectsNoncanonicalPortfolioQuantities();
    rejectsNegativePortfolioTotalsModel();
    rejectsInvalidUaidLsb();
    rejectsNoncanonicalUaidSpellings();
    rejectsNegativeRustUnsignedFields();
    rejectsMalformedPresentStringFields();
    rejectsMissingUnknownAndPaddedFields();
    System.out.println("[IrohaAndroid] UaidJsonParserTests passed.");
  }

  private static void parsesPortfolioPayload() {
    final UaidPortfolioResponse response =
        UaidJsonParser.parsePortfolio(portfolio("\"15\"").getBytes(StandardCharsets.UTF_8));
    assert UAID.equals(response.uaid()) : "uaid mismatch";
    assert response.totals().accounts() == 1L : "accounts total mismatch";
    assert response.totals().positions() == 1L : "positions total mismatch";
    final UaidPortfolioResponse.UaidPortfolioDataspace dataspace =
        response.dataspaces().get(0);
    assert dataspace.dataspaceId() == 7L : "dataspace id mismatch";
    assert dataspace.dataspaceAlias() == null : "dataspace alias mismatch";
    final UaidPortfolioResponse.UaidPortfolioAccount account =
        dataspace.accounts().get(0);
    assert "account".equals(account.accountId()) : "account id mismatch";
    assert account.label() == null : "account label mismatch";
    final UaidPortfolioResponse.UaidPortfolioAsset asset = account.assets().get(0);
    assert "asset".equals(asset.assetId()) : "asset id mismatch";
    assert "definition".equals(asset.assetDefinitionId()) : "definition id mismatch";
    assert "15".equals(asset.quantity()) : "quantity mismatch";
  }

  private static void rejectsRetiredPortfolioPayload() {
    expectInvalidResponse(
        """
        {
          "uaid":"%s",
          "totals":{"accounts":1,"positions":1},
          "dataspaces":[{
            "dataspace_id":7,
            "dataspace_alias":null,
            "accounts":[{
              "account_id":"account",
              "label":null,
              "assets":[{"asset":"definition","scope":"global","quantity":"15"}]
            }]
          }]
        }
        """.formatted(UAID),
        UaidJsonParser::parsePortfolio);
  }

  private static void rejectsNoncanonicalPortfolioQuantities() {
    for (final String quantity :
        new String[] {"1", "\"01\"", "\"1e0\"", "\"-1\"", "\"1.0\"", "\"1.2300\""}) {
      expectInvalidResponse(portfolio(quantity), UaidJsonParser::parsePortfolio);
    }
  }

  private static void rejectsNegativePortfolioTotalsModel() {
    for (final long[] totals : new long[][] {{-1L, 0L}, {0L, -1L}}) {
      try {
        new UaidPortfolioResponse.UaidPortfolioTotals(totals[0], totals[1]);
      } catch (final IllegalArgumentException expected) {
        continue;
      }
      throw new AssertionError("negative UAID portfolio totals were accepted");
    }
  }

  private static void rejectsInvalidUaidLsb() {
    final String invalid = "uaid:" + "10".repeat(32);
    expectInvalidResponse(
        "{\"uaid\":\""
            + invalid
            + "\",\"totals\":{\"accounts\":0,\"positions\":0},\"dataspaces\":[]}",
        UaidJsonParser::parsePortfolio);
  }

  private static void rejectsNoncanonicalUaidSpellings() {
    final String digest = UAID.substring("uaid:".length());
    for (final String uaid :
        new String[] {digest, "UAID:" + digest, "uaid:" + digest.toUpperCase()}) {
      expectInvalidResponse(
          "{\"uaid\":\""
              + uaid
              + "\",\"totals\":{\"accounts\":0,\"positions\":0},\"dataspaces\":[]}",
          UaidJsonParser::parsePortfolio);
    }
  }

  private static void rejectsNegativeRustUnsignedFields() {
    expectInvalidResponse(
        "{\"uaid\":\""
            + UAID
            + "\",\"totals\":{\"accounts\":-1,\"positions\":0},\"dataspaces\":[]}",
        UaidJsonParser::parsePortfolio);
    expectInvalidResponse(
        "{\"uaid\":\""
            + UAID
            + "\",\"dataspaces\":[{\"dataspace_id\":-1,\"dataspace_alias\":null,\"accounts\":[]}]}",
        UaidJsonParser::parseBindings);
  }

  private static void rejectsMalformedPresentStringFields() {
    expectInvalidResponse(
        "{\"uaid\":\""
            + UAID
            + "\",\"totals\":{\"accounts\":0,\"positions\":0},\"dataspaces\":[{\"dataspace_id\":7,\"dataspace_alias\":9,\"accounts\":[]}]}",
        UaidJsonParser::parsePortfolio);
    expectInvalidResponse(
        "{\"uaid\":\""
            + UAID
            + "\",\"dataspaces\":[{\"dataspace_id\":7,\"dataspace_alias\":null,\"accounts\":[null]}]}",
        UaidJsonParser::parseBindings);
  }

  private static void rejectsMissingUnknownAndPaddedFields() {
    expectInvalidResponse(
        "{\"uaid\":\"" + UAID + "\",\"dataspaces\":[]}",
        UaidJsonParser::parsePortfolio);
    expectInvalidResponse(
        "{\"uaid\":\""
            + UAID
            + "\",\"totals\":{\"accounts\":0,\"positions\":0},\"dataspaces\":[],\"legacy\":true}",
        UaidJsonParser::parsePortfolio);
    expectInvalidResponse(
        "{\"uaid\":\""
            + UAID
            + "\",\"dataspaces\":[{\"dataspace_id\":7,\"accounts\":[]}]}",
        UaidJsonParser::parseBindings);
    expectInvalidResponse(
        "{\"uaid\":\""
            + UAID
            + "\",\"dataspaces\":[{\"dataspace_id\":7,\"dataspace_alias\":null,\"accounts\":[\" account\"]}]}",
        UaidJsonParser::parseBindings);
  }

  private static String portfolio(final String quantityJson) {
    return """
        {
          "uaid":"%s",
          "totals":{"accounts":1,"positions":1},
          "dataspaces":[{
            "dataspace_id":7,
            "dataspace_alias":null,
            "accounts":[{
              "account_id":"account",
              "label":null,
              "assets":[{
                "asset_id":"asset",
                "asset_definition_id":"definition",
                "quantity":%s
              }]
            }]
          }]
        }
        """.formatted(UAID, quantityJson);
  }

  private static void expectInvalidResponse(
      final String json, final Consumer<byte[]> parser) {
    try {
      parser.accept(json.getBytes(StandardCharsets.UTF_8));
    } catch (final IllegalStateException | IllegalArgumentException expected) {
      return;
    }
    throw new AssertionError("invalid UAID response field was accepted");
  }
}
