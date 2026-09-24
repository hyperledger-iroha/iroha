package org.hyperledger.iroha.android.client;

import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.hyperledger.iroha.android.client.transport.TransportRequest;
import org.hyperledger.iroha.android.client.transport.TransportResponse;

/** Exact-shape checks for the complete Kotodama V1 contract manifest. */
public final class ContractManifestTests {
  private static final String HASH_B = repeat('b', 64);
  private static final String HASH_D = repeat('d', 64);
  private static final String FILTER =
      "TlJUMAAAl9+YQQ4oJZjALRf6FAto0QAKAAAAAAAAANzCjydU9+jNAgIAAAAFBAAAAAA=";

  private ContractManifestTests() {}

  public static void main(final String[] args) {
    exportedStructIdentitySurvivesPublicAndDurableSchemas();
    everyPublicEntrypointRequiresAnExplicitReturnSchema();
    nominalErrorsPreserveSharedFixture();
    fullManifestPreservesExactKotodamaV1Interface();
    triggerBoundariesRejectExactAmountSourceFormOnly();
    manifestRejectsUnknownEnglishAndNoncanonicalShapes();
    retiredNumericTypeNamesAreRejectedOnlyInTypePositions();
    dynamicAccessHintsEnforceTheExactV1Policy();
    dynamicAccessHintsResolveExactDeclaredStateMaps();
    manifestEndpointValidatesPathAndParsesFullRecord();
    flatListTapeEnforcesTheExactV1DepthBoundary();
    everyReservedProjectionAndPageHasAnExactNominalName();
    everyReservedProjectionAndPageRejectsForgedStructure();
    System.out.println("[IrohaAndroid] contract manifest tests passed.");
  }

  private static void exportedStructIdentitySurvivesPublicAndDurableSchemas() {
    java.io.File directory = new java.io.File(".").getAbsoluteFile();
    while (directory != null && !new java.io.File(directory, "fixtures/kotodama/exported_structs_v1.json").isFile()) {
      directory = directory.getParentFile();
    }
    require(directory != null, "shared exported-struct fixture exists");
    final String payload;
    final java.util.Map<?, ?> vectors;
    try {
      payload = new String(java.nio.file.Files.readAllBytes(new java.io.File(directory, "fixtures/kotodama/exported_structs_v1.json").toPath()), StandardCharsets.UTF_8);
      vectors = (java.util.Map<?, ?>) JsonParser.parse(new String(java.nio.file.Files.readAllBytes(new java.io.File(directory, "fixtures/kotodama/exported_struct_names_v1.json").toPath()), StandardCharsets.UTF_8));
    } catch (java.io.IOException error) { throw new AssertionError(error); }
    final String identity = "std/math@1.0.0::Math::Receipt";
    for (final Object item : (List<?>) vectors.get("valid")) {
      final String name = (String) item;
      final ContractManifest manifest = ContractJsonParser.parseManifestRecord(payload.replace(identity, name).getBytes(StandardCharsets.UTF_8)).manifest();
      final ContractManifest.EntrypointDescriptor entrypoint = manifest.entrypoints().get(0);
      require(("struct " + name).equals(entrypoint.returnSchema().canonicalTypeName()), "exact exported return identity");
      require(("struct " + name).equals(entrypoint.argumentSchema().fields().get(0).valueType().canonicalTypeName()), "exact exported argument identity");
      require(manifest.states().get(0).typeName().contains(name + "{"), "exact exported state identity");
    }
    for (final Object item : (List<?>) vectors.get("invalid")) {
      final java.util.Map<?, ?> root = (java.util.Map<?, ?>) JsonParser.parse(payload.replace(identity, (String) item));
      final java.util.Map<?, ?> manifest = (java.util.Map<?, ?>) root.get("manifest");
      for (final String removed : new String[] {"states", "entrypoints"}) {
        final java.util.Map<Object, Object> isolated = new java.util.LinkedHashMap<>(manifest);
        isolated.remove(removed);
        expectFailure(() -> ContractJsonParser.parseManifestRecord(JsonEncoder.encode(Collections.singletonMap("manifest", isolated)).getBytes(StandardCharsets.UTF_8)));
      }
    }
  }

  private static void everyPublicEntrypointRequiresAnExplicitReturnSchema() {
    final String prefix = "{\"manifest\":{\"entrypoints\":[{\"name\":\"done\",\"kind\":{\"kind\":\"View\",\"value\":null},\"params\":[]";
    final String suffix = "}]}}";
    for (final String returns : new String[] {
      "",
      ",\"return_type\":null,\"return_schema\":null",
      ",\"return_type\":\"()\"",
      ",\"return_schema\":{\"nodes\":[{\"kind\":\"Unit\",\"value\":null}]}"
    }) {
      expectFailure(() -> ContractJsonParser.parseManifestRecord((prefix + returns + suffix).getBytes(StandardCharsets.UTF_8)));
    }
    final ContractManifest.EntrypointDescriptor unit = ContractJsonParser.parseManifestRecord(
        (prefix + ",\"return_type\":\"()\",\"return_schema\":{\"nodes\":[{\"kind\":\"Unit\",\"value\":null}]}" + suffix)
            .getBytes(StandardCharsets.UTF_8)).manifest().entrypoints().get(0);
    require("()".equals(unit.returnType()), "Unit return type is explicit");
    require(unit.returnSchema().wordCount() == 1, "Unit return consumes one zero scalar word");
  }

  private static void nominalErrorsPreserveSharedFixture() {
    java.io.File directory = new java.io.File(".").getAbsoluteFile();
    java.io.File fixture = null;
    while (directory != null) {
      final java.io.File candidate = new java.io.File(directory, "fixtures/kotodama/nominal_errors_v1.json");
      if (candidate.isFile()) { fixture = candidate; break; }
      directory = directory.getParentFile();
    }
    require(fixture != null, "shared nominal error fixture exists");
    final String payload;
    try { payload = new String(java.nio.file.Files.readAllBytes(fixture.toPath()), StandardCharsets.UTF_8); }
    catch (java.io.IOException error) { throw new AssertionError(error); }
    final ContractManifest manifest = ContractJsonParser.parseManifestRecord(payload.getBytes(StandardCharsets.UTF_8)).manifest();
    final ContractManifest.ValueTypeV1 schema = manifest.entrypoints().get(0).returnSchema();
    require(schema.wordCount() == 1, "Result uses one ABI word");
    require(schema.nodes().get(1).kind() == ContractManifest.ValueTypeNodeKindV1.UNIT, "Unit schema");
    require("不足".equals(schema.nodes().get(2).errorType().variants().get(0).name()), "Japanese variant");
    require(manifest.errorTypes().size() == 2, "enum-local code collisions are valid");
    final ContractManifest.ValueTypeV1 cursor = manifest.entrypoints().get(1).returnSchema();
    require("Option<StateCursor<int>>".equals(cursor.canonicalTypeName()), "cursor canonical schema");
    require(cursor.nodes().get(1).kind() == ContractManifest.ValueTypeNodeKindV1.STATE_CURSOR, "nominal cursor role");
    require(cursor.nodes().get(1).leafKind() == ContractManifest.ValueKindV1.INT, "exact cursor key kind");
    require("StatePage<int, bool, 8>".equals(manifest.entrypoints().get(2).returnSchema().canonicalTypeName()), "page canonical type");
    require(manifest.entrypoints().get(2).returnSchema().wordCount() == 2, "page list and cursor option words");
    try {
      ContractJsonParser.parseManifestRecord(payload.replaceFirst("CapacityExceeded", "DifferentMeaning").getBytes(StandardCharsets.UTF_8));
      throw new AssertionError("nominal schema substitution must fail");
    } catch (IllegalStateException expected) { /* Exact signed catalog mismatch. */ }
    final String stateOnlyUnknown = payload.replace(
        "\"type_name\": \"Result<(), example/vault@1.0.0::金庫::拒否>\"",
        "\"type_name\": \"Result<(), missing/vault@1.0.0::金庫::拒否>\"");
    try {
      ContractJsonParser.parseManifestRecord(stateOnlyUnknown.getBytes(StandardCharsets.UTF_8));
      throw new AssertionError("unknown nominal state error must fail even when public schemas match");
    } catch (IllegalStateException expected) {
      require(expected.getMessage().contains("error_types catalog"), "state identity requires catalog membership");
    }
    for (final String forged : new String[] {"StatePage{anything: int}", "StatePage{items: List<(int, bool), 8>, next: Option<StateCursor<bool>>}"}) {
      try {
        ContractJsonParser.parseManifestRecord(payload.replace(
            "StatePage{items: List<(int, bool), 8>, next: Option<StateCursor<int>>}", forged).getBytes(StandardCharsets.UTF_8));
        throw new AssertionError("forged reserved StatePage state type must fail");
      } catch (IllegalStateException expected) { /* Reserved state shape is exact. */ }
    }
  }

  private static void fullManifestPreservesExactKotodamaV1Interface() {
    final ContractManifestRecord record =
        ContractJsonParser.parseManifestRecord(fullResponse().getBytes(StandardCharsets.UTF_8));
    final ContractManifest manifest = record.manifest();
    require("Ledger".equals(manifest.seiyakuName()), "seiyaku_name");
    require(HASH_B.equals(manifest.codeHashHex()), "manifest code hash");
    require(HASH_D.equals(manifest.abiHashHex()), "manifest ABI hash");
    require(
        manifest.accessSetHints().dynamicReads().get(0).maxKeys() == 64,
        "dynamic read bound");
    require(
        "AccountId".equals(manifest.accessSetHints().dynamicReads().get(0).keyType()),
        "dynamic read key type");
    final ContractManifest.EntrypointDescriptor entrypoint = manifest.entrypoints().get(0);
    require(
        entrypoint.kind() == ContractManifest.EntrypointKind.KOTOAGE,
        "branded kotoage kind");
    require(entrypoint.argumentSchema().fields().get(0).valueType().wordCount() == 2, "arg words");
    require(
        "struct Transfer"
            .equals(entrypoint.argumentSchema().fields().get(0).valueType().canonicalTypeName()),
        "argument type identity");
    final ContractManifest.ValueTypeV1 tagsType =
        entrypoint.argumentSchema().fields().get(1).valueType();
    require(tagsType.nodes().size() == 2, "flat list node count");
    require(tagsType.nodes().get(0).listValue().capacity() == 64, "flat list capacity");
    require("List<Name, 64>".equals(tagsType.canonicalTypeName()), "flat list type identity");
    require(entrypoint.returnSchema().wordCount() == 1, "result handle word");
    require(
        "Result<(bool, decimal), string>".equals(entrypoint.returnSchema().canonicalTypeName()),
        "return type identity");
    require(
        entrypoint.triggers().get(0).repeats().kind()
            == ContractManifest.TriggerRepeatsKind.INDEFINITELY,
        "trigger repetition");
    require(
        "transfer".equals(entrypoint.triggers().get(0).callback().entrypoint()),
        "trigger callback");
    require(
        "StateMap<AccountId, quantity>".equals(manifest.states().get(0).typeName()),
        "state type");
    require(manifest.errorTypes().get(0).variants().get(0).code() == 1001, "error code");
    require(
        "ja".equals(manifest.kotoba().get(0).translations().get(1).language()),
        "kotoba language");
    require("ed25519:fixture".equals(manifest.provenance().signer()), "provenance signer");
  }

  private static void triggerBoundariesRejectExactAmountSourceFormOnly() {
    final String response = fullResponse();
    final String[] retired = {
      replaceFirst(response, "\"id\":\"settle\"", "\"id\":\"Amount\""),
      replaceFirst(response, "\"namespace\":null", "\"namespace\":\"Amount\"")
    };
    for (final String payload : retired) {
      expectFailure(
          () -> ContractJsonParser.parseManifestRecord(payload.getBytes(StandardCharsets.UTF_8)));
    }

    final String lowercase =
        replaceFirst(
            replaceFirst(response, "\"id\":\"settle\"", "\"id\":\"amount\""),
            "\"namespace\":null",
            "\"namespace\":\"RemoteLedger\"");
    final ContractManifest.TriggerDescriptor trigger =
        ContractJsonParser.parseManifestRecord(lowercase.getBytes(StandardCharsets.UTF_8))
            .manifest()
            .entrypoints()
            .get(0)
            .triggers()
            .get(0);
    require("amount".equals(trigger.id()), "lowercase amount trigger id");
    require(
        "RemoteLedger".equals(trigger.callback().namespace()),
        "canonical callback namespace");
  }

  private static void manifestRejectsUnknownEnglishAndNoncanonicalShapes() {
    final String response = fullResponse();
    final String[] invalid = {
      replaceFirst(response, "\"seiyaku_name\"", "\"contract_name\""),
      replaceFirst(response, "\"Kotoage\"", "\"Public\""),
      replaceFirst(response, "\"Kotoage\"", "\"View\""),
      replaceFirst(response, "\"capacity\":64", "\"capacity\":65"),
      replaceFirst(
          response,
          "\"name\":\"request\",\"ty\"",
          "\"name\":\"different\",\"ty\""),
      replaceFirst(response, "#ABA2", "#0000"),
      replaceFirst(
          response,
          "\"seiyaku_name\":\"Ledger\"",
          "\"seiyaku_name\":\"match\""),
      replaceFirst(
          response,
          "\"seiyaku_name\":\"Ledger\"",
          "\"seiyaku_name\":\"Option\""),
      replaceFirst(response, "\"seiyaku_name\":\"Ledger\"", "\"seiyaku_name\":\"Amount\""),
      replaceFirst(response, "\"seiyaku_name\":\"Ledger\"", "\"seiyaku_name\":\"amount\""),
      replaceFirst(response, "\"name\":\"transfer\",", "\"name\":\"Amount\","),
      replaceFirst(
          response,
          "\"name\":\"request\",\"type_name\"",
          "\"name\":\"Amount\",\"type_name\""),
      replaceFirst(
          response,
          "\"fields\":[\"amount\",\"memo\"]",
          "\"fields\":[\"Amount\",\"memo\"]"),
      replaceFirst(
          response,
          "\"name\":\"Balances\",\"type_name\"",
          "\"name\":\"Amount\",\"type_name\""),
      replaceFirst(
          response,
          "\"name\":\"InsufficientFunds\",\"code\"",
          "\"name\":\"Amount\",\"code\""),
      replaceFirst(
          response,
          "\"base_key\":\"state:Balances\"",
          "\"base_key\":\"state:Amount\""),
      replaceFirst(
          response,
          "\"seiyaku_name\":\"Ledger\"",
          "\"seiyaku_name\":\"__kotodama_link_private\""),
      replaceFirst(
          response,
          "\"seiyaku_name\":\"Ledger\"",
          "\"seiyaku_name\":\"state_map_get\""),
      replaceFirst(
          response,
          "\"seiyaku_name\":\"Ledger\"",
          "\"seiyaku_name\":\"__kotodama_quantity_ratio_round\""),
      replaceFirst(
          response,
          "\"seiyaku_name\":\"Ledger\"",
          "\"seiyaku_name\":\"__kotodama_decimal_to_int_trunc\""),
      replaceFirst(
          response,
          "\"seiyaku_name\":\"Ledger\"",
          "\"seiyaku_name\":\"__kotodama_decimal_to_int_round\""),
      replaceFirst(response, "\"kind\":\"Quantity\"", "\"kind\":\"Amount\""),
      replaceFirst(response, "\"kind\":\"Decimal\"", "\"kind\":\"U128\""),
      replaceFirst(
          response,
          "\"identity\":\"Ledger::TransferError\"",
          "\"identity\":\"Error<Injected>\""),
      replaceFirst(response, "\"features_bitmap\":0", "\"features_bitmap\":4"),
      replaceFirst(
          response,
          "\"dynamic_writes\":[]",
          "\"dynamic_writes\":[],\"unknown\":true"),
      replaceFirst(
          response,
          "\"repeats\":{\"Indefinitely\":null}",
          "\"repeats\":{\"kind\":\"Indefinitely\",\"value\":null}"),
      replaceFirst(
          response,
          "\"code_hash\":\"" + HASH_B + "\"",
          "\"code_hash\":\"" + repeat('f', 64) + "\"")
    };
    for (final String payload : invalid) {
      expectFailure(
          () ->
              ContractJsonParser.parseManifestRecord(
                  payload.getBytes(StandardCharsets.UTF_8)));
    }
  }

  private static void retiredNumericTypeNamesAreRejectedOnlyInTypePositions() {
    final String[] legalTypes = {
      "quantity",
      "(int, decimal)",
      "Option<Result<quantity, string>>",
      "List<Transfer{amount: quantity}, 64>",
      "StateMap<AccountId, Transfer{amount: quantity, memo: Option<string>}>",
      "List<Envelope{items: List<Transfer{amount: quantity}, 64>}, 1>",
      nestedOptionType(255),
      wideTupleType(255),
      "StateMap<AccountId, " + wideTupleType(255) + ">",
      "StateMap<AccountId, " + nestedOptionType(254) + ">"
    };
    for (final String legalType : legalTypes) {
      final String legal = statePayload(legalType);
      require(
          legalType.equals(
              ContractJsonParser.parseManifestRecord(legal.getBytes(StandardCharsets.UTF_8))
                  .manifest()
                  .states()
                  .get(0)
                  .typeName()),
          "canonical state type");
    }

    final String[] invalidHints = {
      "Amount",
      "amount",
      "Foo{Amount: quantity}",
      "Foo{Amount:quantity}",
      "StateMap<AccountId, int>",
      "Аmount"
    };
    for (final String invalidHint : invalidHints) {
      final String payload =
          replaceFirst(
              fullResponse(),
              "\"key_type\":\"AccountId\"",
              "\"key_type\":\"" + invalidHint + "\"");
      expectFailure(
          () ->
              ContractJsonParser.parseManifestRecord(
                  payload.getBytes(StandardCharsets.UTF_8)));
    }

    final String[] retiredTypes = {
      "Amount",
      "amount",
      "Amount: quantity",
      "Option<Amount>",
      "List<amount, 1>",
      "StateMap<AccountId, Amount>",
      "StateMap<AccountId, Amount: quantity>",
      "Transfer{amount: amount}",
      "Transfer{amount:: quantity}",
      "Transfer{Amount: quantity}",
      "Amount{amount: quantity}",
      "Transfer{amount: quantity, amount: int}",
      "Transfer{}",
      "Option<StateMap<AccountId, quantity>>",
      "StateMap<Json, quantity>",
      "(int)",
      "Result<int,string>",
      "List<quantity, 0>",
      "List<quantity, 65>",
      "List<quantity, 01>",
      "Transfer {amount: quantity}",
      "Transfer{amount: quantity, memo:string}",
      "Transfer{amøunt: quantity}",
      "Tránsfer{amount: quantity}",
      "Transfer{__kotodama_link_private: quantity}",
      nestedOptionType(256),
      wideTupleType(256),
      "StateMap<AccountId, " + wideTupleType(256) + ">",
      "StateMap<AccountId, " + nestedOptionType(255) + ">"
    };
    for (final String retiredType : retiredTypes) {
      final String payload = statePayload(retiredType);
      expectFailure(
          () ->
              ContractJsonParser.parseManifestRecord(
                  payload.getBytes(StandardCharsets.UTF_8)));
    }
  }

  private static void dynamicAccessHintsEnforceTheExactV1Policy() {
    final String[] keyTypes = {
      "int",
      "decimal",
      "quantity",
      "bool",
      "string",
      "bytes",
      "DataSpaceId",
      "AccountId",
      "AssetDefinitionId",
      "AssetId",
      "NftId",
      "DomainId",
      "Name"
    };
    for (final String keyType : keyTypes) {
      final String payload =
          replaceFirst(
              replaceFirst(
                  fullResponse(),
                  "StateMap<AccountId, quantity>",
                  "StateMap<" + keyType + ", quantity>"),
              "\"key_type\":\"AccountId\"",
              "\"key_type\":\"" + keyType + "\"");
      require(
          keyType.equals(parseDynamicHintPayload(payload).keyType()),
          "canonical dynamic key type " + keyType);
    }

    for (final String boundKind : new String[] {"page", "take"}) {
      final String payload =
          replaceFirst(
              fullResponse(),
              "\"bound_kind\":\"take\"",
              "\"bound_kind\":\"" + boundKind + "\"");
      require(
          boundKind.equals(parseDynamicHintPayload(payload).boundKind()),
          "canonical dynamic bound " + boundKind);
    }
    for (final String baseKey : new String[] {"state:Balances", "state:amount"}) {
      String payload =
          replaceFirst(
              fullResponse(),
              "\"base_key\":\"state:Balances\"",
              "\"base_key\":\"" + baseKey + "\"");
      if ("state:amount".equals(baseKey)) {
        payload =
            replaceFirst(
                payload,
                "\"name\":\"Balances\",\"type_name\":\"StateMap<AccountId, quantity>\"",
                "\"name\":\"amount\",\"type_name\":\"StateMap<AccountId, quantity>\"");
      }
      require(
          baseKey.equals(parseDynamicHintPayload(payload).baseKey()),
          "canonical dynamic base " + baseKey);
    }
    for (final int maxKeys : new int[] {1, 64}) {
      final String payload =
          replaceFirst(fullResponse(), "\"max_keys\":64", "\"max_keys\":" + maxKeys);
      require(
          parseDynamicHintPayload(payload).maxKeys() == maxKeys,
          "canonical dynamic maximum " + maxKeys);
    }

    final String[] invalidBaseKeys = {
      "",
      "state:",
      "state:*",
      "state:Balances.more",
      "state:Balances:Other",
      "state:state:Balances",
      "state:match",
      "state:StateMap",
      "state:__kotodama_link_Balances",
      "state: Balances",
      "state:Balances ",
      "state:Бalances",
      "states:Balances",
      "Balances",
      "state:amount.more"
    };
    for (final String baseKey : invalidBaseKeys) {
      final String payload =
          replaceFirst(
              fullResponse(),
              "\"base_key\":\"state:Balances\"",
              "\"base_key\":\"" + baseKey + "\"");
      expectFailure(() -> parseDynamicHintPayload(payload));
    }

    final String[] invalidKeyTypes = {
      "",
      "Json",
      "Int",
      "Amount",
      "amount",
      "AccountID",
      "Transfer",
      "StateMap",
      "StateMap<AccountId, quantity>",
      " AccountId",
      "AccountId ",
      "АccountId"
    };
    for (final String keyType : invalidKeyTypes) {
      final String payload =
          replaceFirst(
              fullResponse(),
              "\"key_type\":\"AccountId\"",
              "\"key_type\":\"" + keyType + "\"");
      expectFailure(() -> parseDynamicHintPayload(payload));
    }

    for (final String boundKind :
        new String[] {"", "Range", "Take", "all", "prefix", "range ", " take"}) {
      final String payload =
          replaceFirst(
              fullResponse(),
              "\"bound_kind\":\"take\"",
              "\"bound_kind\":\"" + boundKind + "\"");
      expectFailure(() -> parseDynamicHintPayload(payload));
    }
    for (final String maxKeys :
        new String[] {"0", "65", "4294967295", "-1", "1.0", "\"1\""}) {
      final String payload =
          replaceFirst(fullResponse(), "\"max_keys\":64", "\"max_keys\":" + maxKeys);
      expectFailure(() -> parseDynamicHintPayload(payload));
    }
    final String[] malformed = {
      replaceFirst(
          fullResponse(), "\"max_keys\":64", "\"max_keys\":64,\"unknown\":true"),
      replaceFirst(
          fullResponse(), "\"base_key\":\"state:Balances\"", "\"base_key\":null"),
      replaceFirst(fullResponse(), "\"key_type\":\"AccountId\"", "\"key_type\":false"),
      replaceFirst(fullResponse(), "\"bound_kind\":\"take\"", "\"bound_kind\":1"),
      replaceFirst(fullResponse(), "\"max_keys\":64", "\"max_keys\":null")
    };
    for (final String payload : malformed) {
      expectFailure(() -> parseDynamicHintPayload(payload));
    }
  }

  private static void dynamicAccessHintsResolveExactDeclaredStateMaps() {
    final String canonical = dynamicHint("state:Balances", "AccountId");
    final String[] malformed = {
      dynamicManifest(canonical + "," + canonical, "", "Balances", "StateMap<AccountId, quantity>"),
      dynamicManifest("", canonical + "," + canonical, "Balances", "StateMap<AccountId, quantity>"),
      dynamicManifest(
          dynamicHint("state:Missing", "AccountId"),
          "",
          "Balances",
          "StateMap<AccountId, quantity>"),
      dynamicManifest(canonical, "", "Balances", "quantity"),
      dynamicManifest(
          dynamicHint("state:Balances", "Name"),
          "",
          "Balances",
          "StateMap<AccountId, quantity>")
    };
    for (final String payload : malformed) {
      expectFailure(
          () ->
              ContractJsonParser.parseManifestRecord(
                  payload.getBytes(StandardCharsets.UTF_8)));
    }

    final String amount = dynamicHint("state:amount", "AccountId");
    final ContractManifest.AccessSetHints accepted =
        ContractJsonParser.parseManifestRecord(
                dynamicManifest(
                        amount,
                        amount,
                        "amount",
                        "StateMap<AccountId, quantity>")
                    .getBytes(StandardCharsets.UTF_8))
            .manifest()
            .accessSetHints();
    require(
        "state:amount".equals(accepted.dynamicReads().get(0).baseKey()),
        "state:amount dynamic read");
    require(
        "state:amount".equals(accepted.dynamicWrites().get(0).baseKey()),
        "state:amount dynamic write");
  }

  private static ContractManifest.DynamicAccessHint parseDynamicHintPayload(
      final String payload) {
    return ContractJsonParser.parseManifestRecord(payload.getBytes(StandardCharsets.UTF_8))
        .manifest()
        .accessSetHints()
        .dynamicReads()
        .get(0);
  }

  private static String dynamicHint(final String baseKey, final String keyType) {
    return "{\"base_key\":\""
        + baseKey
        + "\",\"key_type\":\""
        + keyType
        + "\",\"bound_kind\":\"take\",\"max_keys\":1}";
  }

  private static String dynamicManifest(
      final String dynamicReads,
      final String dynamicWrites,
      final String stateName,
      final String stateType) {
    return "{\"manifest\":{\"access_set_hints\":{\"read_keys\":[],\"write_keys\":[],"
        + "\"dynamic_reads\":["
        + dynamicReads
        + "],\"dynamic_writes\":["
        + dynamicWrites
        + "]},\"states\":[{\"name\":\""
        + stateName
        + "\",\"type_name\":\""
        + stateType
        + "\"}]},\"code_hash\":null,\"abi_hash\":null}";
  }

  private static String statePayload(final String typeName) {
    return "{\"manifest\":{\"states\":[{\"name\":\"Balances\",\"type_name\":\""
        + typeName
        + "\"}]},\"code_hash\":null,\"abi_hash\":null}";
  }

  private static String nestedOptionType(final int depth) {
    final StringBuilder typeName = new StringBuilder(depth * 8 + 3);
    for (int index = 0; index < depth; index++) {
      typeName.append("Option<");
    }
    typeName.append("int");
    for (int index = 0; index < depth; index++) {
      typeName.append('>');
    }
    return typeName.toString();
  }

  private static String wideTupleType(final int elements) {
    final StringBuilder typeName = new StringBuilder(elements * 5 + 2);
    typeName.append('(');
    for (int index = 0; index < elements; index++) {
      if (index > 0) {
        typeName.append(", ");
      }
      typeName.append("int");
    }
    typeName.append(')');
    return typeName.toString();
  }

  private static void manifestEndpointValidatesPathAndParsesFullRecord() {
    final ManifestExecutor executor =
        new ManifestExecutor(fullResponse().getBytes(StandardCharsets.UTF_8));
    final HttpClientTransport transport =
        HttpClientTransport.withExecutor(
            executor,
            ClientConfig.builder()
                .setBaseUri(URI.create("https://torii.example/api"))
                .build());
    final ContractManifestRecord record = transport.getContractManifest(HASH_B).join();
    require("Ledger".equals(record.manifest().seiyakuName()), "endpoint manifest");
    require(
        ("https://torii.example/api/v1/contracts/code/" + HASH_B)
            .equals(executor.lastRequest.uri().toString()),
        "endpoint path");
    final int requests = executor.requestCount;
    expectFailure(() -> transport.getContractManifest("abc"));
    expectFailure(() -> transport.getContractManifest("0x" + HASH_B));
    require(requests == executor.requestCount, "invalid hash dispatched");
  }

  private static void flatListTapeEnforcesTheExactV1DepthBoundary() {
    final String list = listNode(1);
    final String leaf = leafNode("Int");
    final List<String> validNodes = new ArrayList<>();
    final StringBuilder validName = new StringBuilder();
    for (int index = 0; index < 255; index++) {
      validNodes.add(list);
      validName.append("List<");
    }
    validNodes.add(leaf);
    validName.append("int");
    for (int index = 0; index < 255; index++) {
      validName.append(", 1>");
    }
    final ContractManifest.ValueTypeV1 schema =
        parseBoundarySchema(validNodes, validName.toString());
    require(schema.nodes().size() == 256, "maximum flat depth node count");
    require(schema.wordCount() == 1, "maximum flat depth word count");
    require(validName.toString().equals(schema.canonicalTypeName()), "maximum flat depth name");

    final List<List<String>> malformed = new ArrayList<>();
    malformed.add(Arrays.asList(list));
    malformed.add(Arrays.asList(leaf, leaf));
    malformed.add(
        Arrays.asList(
            "{\"kind\":\"List\",\"value\":{\"capacity\":1,\"element\":{\"nodes\":["
                + leaf
                + "]}}}",
            leaf));
    malformed.add(Arrays.asList(listNode(0), leaf));
    malformed.add(Arrays.asList(listNode(65), leaf));
    malformed.add(Arrays.asList(optionNode()));
    malformed.add(Arrays.asList("{\"kind\":\"Result\",\"value\":null}", leaf));
    malformed.add(Arrays.asList("{\"kind\":\"Tuple\",\"value\":2}", leaf));
    final List<String> tooDeep = new ArrayList<>();
    for (int index = 0; index < 256; index++) {
      tooDeep.add(list);
    }
    tooDeep.add(leaf);
    malformed.add(tooDeep);
    for (final List<String> nodes : malformed) {
      expectFailure(() -> parseBoundarySchema(nodes, "int"));
    }
  }

  private static void everyReservedProjectionAndPageHasAnExactNominalName() {
    final List<String> pair =
        Arrays.asList(structNode("Pair", "left", "right"), leafNode("Int"), leafNode("Bool"));
    require(
        "struct Pair".equals(parseBoundarySchema(pair, "struct Pair").canonicalTypeName()),
        "ordinary struct canonical name");

    for (final String viewName : coreViewNames()) {
      final List<String> view = coreViewNodes(viewName);
      require(
          viewName.equals(parseBoundarySchema(view, viewName).canonicalTypeName()),
          viewName + " canonical name");
      final String pageName = "QueryPage<" + viewName + ">";
      require(
          pageName.equals(parseBoundarySchema(queryPageNodes(view), pageName).canonicalTypeName()),
          pageName + " canonical name");
    }
  }

  private static void everyReservedProjectionAndPageRejectsForgedStructure() {
    assertCanonicalSchemaFailure(
        "AccountView",
        Arrays.asList(
            structNode("AccountView", "id", "metadata"),
            leafNode("AccountId"),
            leafNode("Bool")));
    assertCanonicalSchemaFailure(
        "AssetView",
        Arrays.asList(
            structNode("AssetView", "id", "amount"),
            leafNode("AssetId"),
            leafNode("Decimal")));
    assertCanonicalSchemaFailure(
        "AssetDefinitionView",
        Arrays.asList(
            structNode(
                "AssetDefinitionView",
                "id",
                "name",
                "description",
                "owned_by",
                "total_quantity",
                "numeric_scale",
                "metadata"),
            leafNode("AssetDefinitionId"),
            leafNode("String"),
            optionNode(),
            leafNode("Bool"),
            leafNode("AccountId"),
            leafNode("Quantity"),
            optionNode(),
            leafNode("Int"),
            leafNode("Json")));
    assertCanonicalSchemaFailure(
        "DomainView",
        Arrays.asList(
            structNode("DomainView", "id", "owned_by", "metadata"),
            leafNode("DomainId"),
            leafNode("DomainId"),
            leafNode("Json")));
    assertCanonicalSchemaFailure(
        "NftView",
        Arrays.asList(
            structNode("NftView", "id", "owned_by", "content"),
            leafNode("NftId"),
            leafNode("AccountId"),
            leafNode("String")));

    final List<String> definition = coreViewNodes("AssetDefinitionView");
    final List<String> retiredDefinition = new ArrayList<>();
    retiredDefinition.add(structNode(
        "AssetDefinitionView", "id", "name", "description", "owned_by", "total_quantity", "metadata"));
    retiredDefinition.addAll(definition.subList(1, 7));
    retiredDefinition.add(definition.get(9));
    final List<String> requiredPrecision = new ArrayList<>(definition);
    requiredPrecision.remove(7);
    final List<String> decimalPrecision = new ArrayList<>(definition);
    decimalPrecision.set(8, leafNode("Decimal"));
    for (final List<String> invalid : Arrays.asList(retiredDefinition, requiredPrecision, decimalPrecision)) {
      assertCanonicalSchemaFailure("AssetDefinitionView", invalid);
      assertCanonicalSchemaFailure("QueryPage<AssetDefinitionView>", queryPageNodes(invalid));
    }

    final List<String> page = queryPageNodes(coreViewNodes("AccountView"));
    final List<String> wrongCapacity = new ArrayList<>(page);
    wrongCapacity.set(1, listNode(63));
    assertCanonicalSchemaFailure("QueryPage<AccountView>", wrongCapacity);
    final List<String> wrongOffset = new ArrayList<>(page);
    wrongOffset.set(wrongOffset.size() - 1, leafNode("Bool"));
    assertCanonicalSchemaFailure("QueryPage<AccountView>", wrongOffset);
    final List<String> wrongFields = new ArrayList<>(page);
    wrongFields.set(0, structNode("QueryPage", "next_offset", "items"));
    assertCanonicalSchemaFailure("QueryPage<AccountView>", wrongFields);
    assertCanonicalSchemaFailure(
        "struct QueryPage",
        Arrays.asList(
            structNode("QueryPage", "items", "next_offset"),
            listNode(64),
            structNode("Pair", "left", "right"),
            leafNode("Int"),
            leafNode("Bool"),
            optionNode(),
            leafNode("Int")));
  }

  private static ContractManifest.ValueTypeV1 parseBoundarySchema(
      final String nodes, final String typeName) {
    final String payload =
        "{\"manifest\":{\"entrypoints\":[{\"name\":\"inspect\","
            + "\"kind\":{\"kind\":\"View\",\"value\":null},"
            + "\"params\":[{\"name\":\"value\",\"type_name\":\""
            + typeName
            + "\"}],\"argument_schema\":{\"fields\":[{\"name\":\"value\","
            + "\"ty\":{\"nodes\":["
            + nodes
            + "]}}]},\"return_type\":\"()\",\"return_schema\":{\"nodes\":[{\"kind\":\"Unit\",\"value\":null}]}}]}}";
    return ContractJsonParser.parseManifestRecord(payload.getBytes(StandardCharsets.UTF_8))
        .manifest()
        .entrypoints()
        .get(0)
        .argumentSchema()
        .fields()
        .get(0)
        .valueType();
  }

  private static ContractManifest.ValueTypeV1 parseBoundarySchema(
      final List<String> nodes, final String typeName) {
    return parseBoundarySchema(join(nodes, ","), typeName);
  }

  private static String optionNode() {
    return "{\"kind\":\"Option\",\"value\":null}";
  }

  private static String listNode(final int capacity) {
    return "{\"kind\":\"List\",\"value\":{\"capacity\":" + capacity + "}}";
  }

  private static String leafNode(final String kind) {
    return "{\"kind\":\"Leaf\",\"value\":{\"kind\":\""
        + kind
        + "\",\"value\":null}}";
  }

  private static String structNode(final String name, final String... fields) {
    final List<String> quoted = new ArrayList<>();
    for (final String field : fields) {
      quoted.add("\"" + field + "\"");
    }
    return "{\"kind\":\"Struct\",\"value\":{\"name\":\""
        + name
        + "\",\"fields\":["
        + join(quoted, ",")
        + "]}}";
  }

  private static List<String> coreViewNames() {
    return Arrays.asList(
        "AccountView", "AssetView", "AssetDefinitionView", "DomainView", "NftView");
  }

  private static List<String> coreViewNodes(final String name) {
    if ("AccountView".equals(name)) {
      return Arrays.asList(
          structNode(name, "id", "metadata"), leafNode("AccountId"), leafNode("Json"));
    }
    if ("AssetView".equals(name)) {
      return Arrays.asList(
          structNode(name, "id", "amount"), leafNode("AssetId"), leafNode("Quantity"));
    }
    if ("AssetDefinitionView".equals(name)) {
      return Arrays.asList(
          structNode(
              name, "id", "name", "description", "owned_by", "total_quantity", "numeric_scale", "metadata"),
          leafNode("AssetDefinitionId"),
          leafNode("String"),
          optionNode(),
          leafNode("String"),
          leafNode("AccountId"),
          leafNode("Quantity"),
          optionNode(),
          leafNode("Int"),
          leafNode("Json"));
    }
    if ("DomainView".equals(name)) {
      return Arrays.asList(
          structNode(name, "id", "owned_by", "metadata"),
          leafNode("DomainId"),
          leafNode("AccountId"),
          leafNode("Json"));
    }
    if ("NftView".equals(name)) {
      return Arrays.asList(
          structNode(name, "id", "owned_by", "content"),
          leafNode("NftId"),
          leafNode("AccountId"),
          leafNode("Json"));
    }
    throw new IllegalArgumentException("unsupported test view " + name);
  }

  private static List<String> queryPageNodes(final List<String> view) {
    final List<String> nodes = new ArrayList<>();
    nodes.add(structNode("QueryPage", "items", "next_offset"));
    nodes.add(listNode(64));
    nodes.addAll(view);
    nodes.add(optionNode());
    nodes.add(leafNode("Int"));
    return nodes;
  }

  private static void assertCanonicalSchemaFailure(
      final String typeName, final List<String> nodes) {
    try {
      parseBoundarySchema(nodes, typeName);
    } catch (final IllegalStateException expected) {
      require(
          expected.getMessage() != null && expected.getMessage().contains("canonical flat preorder"),
          "forged schema failed for an unrelated reason: " + expected.getMessage());
      return;
    }
    throw new AssertionError("forged reserved schema was accepted: " + typeName);
  }

  private static String join(final List<String> values, final String delimiter) {
    final StringBuilder result = new StringBuilder();
    for (int index = 0; index < values.size(); index++) {
      if (index != 0) {
        result.append(delimiter);
      }
      result.append(values.get(index));
    }
    return result.toString();
  }

  private static String fullResponse() {
    return "{"
        + "\"manifest\":{"
        + "\"seiyaku_name\":\"Ledger\","
        + "\"code_hash\":\"hash:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB#ABA2\","
        + "\"abi_hash\":\"hash:DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD#F071\","
        + "\"compiler_fingerprint\":\"kotodama_lang\",\"features_bitmap\":0,"
        + "\"access_set_hints\":{"
        + "\"read_keys\":[\"state:Balances\"],\"write_keys\":[\"state:Balances\"],"
        + "\"dynamic_reads\":[{\"base_key\":\"state:Balances\",\"key_type\":\"AccountId\","
        + "\"bound_kind\":\"take\",\"max_keys\":64}],\"dynamic_writes\":[]},"
        + "\"entrypoints\":[{\"name\":\"transfer\","
        + "\"kind\":{\"kind\":\"Kotoage\",\"value\":null},"
        + "\"params\":[{\"name\":\"request\",\"type_name\":\"struct Transfer\"},"
        + "{\"name\":\"tags\",\"type_name\":\"List<Name, 64>\"}],"
        + "\"argument_schema\":{\"fields\":["
        + "{\"name\":\"request\",\"ty\":{\"nodes\":["
        + "{\"kind\":\"Struct\",\"value\":{\"name\":\"Transfer\",\"fields\":[\"amount\",\"memo\"]}},"
        + "{\"kind\":\"Leaf\",\"value\":{\"kind\":\"Quantity\",\"value\":null}},"
        + "{\"kind\":\"Option\",\"value\":null},"
        + "{\"kind\":\"Leaf\",\"value\":{\"kind\":\"String\",\"value\":null}}]}},"
        + "{\"name\":\"tags\",\"ty\":{\"nodes\":["
        + "{\"kind\":\"List\",\"value\":{\"capacity\":64}},"
        + "{\"kind\":\"Leaf\",\"value\":{\"kind\":\"Name\",\"value\":null}}]}}]},"
        + "\"return_type\":\"Result<(bool, decimal), string>\","
        + "\"return_schema\":{\"nodes\":[{\"kind\":\"Result\",\"value\":null},"
        + "{\"kind\":\"Tuple\",\"value\":2},"
        + "{\"kind\":\"Leaf\",\"value\":{\"kind\":\"Bool\",\"value\":null}},"
        + "{\"kind\":\"Leaf\",\"value\":{\"kind\":\"Decimal\",\"value\":null}},"
        + "{\"kind\":\"Leaf\",\"value\":{\"kind\":\"String\",\"value\":null}}]},"
        + "\"permission\":\"TransferAsset\",\"read_keys\":[\"state:Balances\"],"
        + "\"write_keys\":[\"state:Balances\"],\"access_hints_complete\":true,"
        + "\"access_hints_skipped\":[],\"triggers\":[{\"id\":\"settle\","
        + "\"repeats\":{\"Indefinitely\":null},\"filter\":\""
        + FILTER
        + "\",\"authority\":null,\"metadata\":{\"purpose\":\"daily-settlement\",\"round\":7},"
        + "\"callback\":{\"namespace\":null,\"entrypoint\":\"transfer\"}}]}],"
        + "\"states\":[{\"name\":\"Balances\",\"type_name\":\"StateMap<AccountId, quantity>\"}],"
        + "\"error_types\":[{\"identity\":\"Ledger::TransferError\",\"variants\":[{\"name\":\"InsufficientFunds\",\"code\":1001}]}],"
        + "\"kotoba\":[{\"msg_id\":\"transfer.denied\",\"translations\":["
        + "{\"lang\":\"en\",\"text\":\"Transfer denied\"},{\"lang\":\"ja\",\"text\":\"送金は拒否されました\"}]}],"
        + "\"provenance\":{\"signer\":\"ed25519:fixture\",\"signature\":\"fixture-signature\"}},"
        + "\"code_hash\":\""
        + HASH_B
        + "\",\"abi_hash\":\""
        + HASH_D
        + "\"}";
  }

  private static String replaceFirst(
      final String source, final String target, final String replacement) {
    final int index = source.indexOf(target);
    require(index >= 0, "test replacement target missing: " + target);
    return source.substring(0, index) + replacement + source.substring(index + target.length());
  }

  private static String repeat(final char value, final int count) {
    final char[] chars = new char[count];
    java.util.Arrays.fill(chars, value);
    return new String(chars);
  }

  private static void expectFailure(final Runnable action) {
    boolean failed = false;
    try {
      action.run();
    } catch (final IllegalArgumentException | IllegalStateException expected) {
      failed = true;
    }
    require(failed, "invalid manifest was accepted");
  }

  private static void require(final boolean condition, final String message) {
    if (!condition) {
      throw new AssertionError(message);
    }
  }

  private static final class ManifestExecutor implements HttpTransportExecutor {
    private final byte[] payload;
    private TransportRequest lastRequest;
    private int requestCount;

    private ManifestExecutor(final byte[] payload) {
      this.payload = payload.clone();
    }

    @Override
    public CompletableFuture<TransportResponse> execute(final TransportRequest request) {
      requestCount++;
      lastRequest = request;
      return CompletableFuture.completedFuture(
          new TransportResponse(200, payload, "ok", Collections.emptyMap(), null, false));
    }
  }
}
