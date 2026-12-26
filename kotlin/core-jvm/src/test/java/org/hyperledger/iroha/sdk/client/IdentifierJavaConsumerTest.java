package org.hyperledger.iroha.sdk.client;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.ByteArrayOutputStream;
import java.net.URI;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.Locale;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import kotlin.Pair;
import org.hyperledger.iroha.sdk.address.AccountAddress;
import org.hyperledger.iroha.sdk.address.PublicKeyCodecKt;
import org.hyperledger.iroha.sdk.client.transport.RequestReplayPolicy;
import org.hyperledger.iroha.sdk.client.transport.TransportRequest;
import org.hyperledger.iroha.sdk.client.transport.TransportResponse;
import org.hyperledger.iroha.sdk.core.model.NetworkId;
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge;
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm;
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys;
import org.junit.jupiter.api.Test;

/** Java consumers use Kotlin's identifier and RAM-LFE requests, parsers and receipt verifier. */
final class IdentifierJavaConsumerTest {
  private static final NetworkId NETWORK =
      NetworkId.parse("hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0");
  private static final NetworkId OTHER_NETWORK =
      NetworkId.parse("hash:0E5751C026E543B2E8AB2EB06099DAA1D1E5DF47778F7787FAAB45CDF12FE3A9#6A22");
  private static final String CLASSICAL_KEY =
      "ed25519:ed01203B6A27BCCEB6A42D62A3A8D02A6F0D73653215771DE243A63AC048A18B59DA29";
  private static final String BACKEND = "hkdf-sha3-512-prf-v1";
  private static final String PROGRAM = "identifier_lookup_retail";
  private static final String NONCE = repeat("12", 32);
  private static final String OWNER = account(0x34);
  private static final String BENEFICIARY = account(0x33);

  @Test
  void policyListIsReadFromItsRoute() {
    StubExecutor executor = new StubExecutor(200, identifierPoliciesJson());
    IdentifierPolicyListResponse response = transport(executor).listIdentifierPolicies().join();

    assertEquals(1L, response.total);
    assertEquals(1, response.items.size());
    IdentifierPolicySummary item = response.items.get(0);
    assertEquals("phone#retail", item.policyId);
    assertEquals(PROGRAM, item.programId);
    assertEquals(BENEFICIARY, item.owner);
    assertTrue(item.active);
    assertEquals(IdentifierNormalization.PHONE_E164, item.normalization);
    assertEquals("bfv-v1", item.inputEncryption);
    assertEquals("ABCD", item.inputEncryptionPublicParameters);
    assertNotNull(item.inputEncryptionPublicParametersDecoded);
    assertEquals(64L, item.inputEncryptionPublicParametersDecoded.parameters.polynomialDegree);
    assertEquals(12, item.inputEncryptionPublicParametersDecoded.parameters.decompositionBaseLog);
    assertEquals("u64-v1", item.inputEncryptionPublicParametersDecoded.noritoLengthEncoding);
    assertNotNull(item.proofVerifier);
    assertEquals("pipa-r/pasta", item.proofVerifier.proofBackend);
    executor.assertGet("https://torii.example/v1/identifier-policies");
  }

  @Test
  void policyListRequiresExplicitBindings() {
    String canonical = identifierPoliciesJson();
    for (String[] field : new String[][] {
        {"program_id", PROGRAM}, {"output_opening_public_key", CLASSICAL_KEY}}) {
      String member = "\"" + field[0] + "\":\"" + field[1] + "\",";
      String path = "identifier policy list.items[0]." + field[0];
      assertPolicyRefused(path, canonical, member, "");
      for (String invalid : new String[] {
          "null", "7", "\"\"", "\" padded\"", "\"padded \"", "\"embedded space\""}) {
        assertPolicyRefused(path, canonical, member, "\"" + field[0] + "\":" + invalid + ",");
      }
    }
  }

  @Test
  void ramLfePolicyListIsReadFromItsRouteAndRequiresItsOpeningKey() {
    StubExecutor executor = new StubExecutor(200, programPoliciesJson());
    RamLfeProgramPolicyListResponse response = transport(executor).listRamLfeProgramPolicies().join();

    assertEquals(1L, response.total);
    assertEquals(1, response.items.size());
    RamLfeProgramPolicySummary item = response.items.get(0);
    assertEquals(PROGRAM, item.programId);
    assertEquals(BENEFICIARY, item.owner);
    assertTrue(item.active);
    assertEquals("signed", item.verificationMode);
    assertEquals("bfv-v1", item.inputEncryption);
    assertNotNull(item.inputEncryptionPublicParametersDecoded);
    assertEquals(64L, item.inputEncryptionPublicParametersDecoded.parameters.polynomialDegree);
    assertNotNull(item.proofVerifier);
    assertEquals("pipa-r/pasta", item.proofVerifier.proofBackend);
    executor.assertGet("https://torii.example/v1/ram-lfe/program-policies");

    String missing = replace(programPoliciesJson(),
        "\"output_opening_public_key\":\"" + CLASSICAL_KEY + "\",", "");
    IllegalStateException error = assertThrows(IllegalStateException.class,
        () -> RamLfeJsonParser.parsePolicyList(utf8(missing)));
    assertTrue(error.getMessage().contains(
        "ram-lfe program policy list.items[0].output_opening_public_key"));
  }

  @Test
  void ownerPreparesResolvesAndClaimsWithTheOriginalInput() {
    IdentifierResolutionReceipt signed = signedReceipt(payload(NETWORK, "66"));
    IdentifierResolveRequest claim = IdentifierResolveRequest.claim(
        "email#retail", "private@example.org", NONCE, signed.payload.opening);
    String body = receiptJson(signed.payload, "\"kind\":\"signed\",\"signature\":\""
        + modelSignature(signed) + "\"");

    StubExecutor resolve = new StubExecutor(200, body);
    IdentifierResolutionReceipt resolved = transport(resolve).resolveIdentifier(claim, auth()).join();
    assertReceipt(signed, resolved);
    resolve.assertPost("https://torii.example/v1/identifiers/resolve");
    resolve.assertAccount(OWNER);
    assertOwnerBody(resolve.body(), "claim", true);

    // The path names the beneficiary; the policy owner who signs may be a different account.
    StubExecutor issue = new StubExecutor(200, body);
    IdentifierResolutionReceipt issued =
        transport(issue).issueIdentifierClaimReceipt(BENEFICIARY, claim, auth()).join();
    assertReceipt(signed, issued);
    issue.assertPost(claimReceiptUri());
    issue.assertAccount(OWNER);
    assertOwnerBody(issue.body(), "claim", true);

    StubExecutor absent = new StubExecutor(404, "");
    HttpClientTransport missing = transport(absent);
    assertNull(missing.resolveIdentifier(claim, auth()).join());
    assertNull(missing.issueIdentifierClaimReceipt(BENEFICIARY, claim, auth()).join());
    IdentifierResolveRequest prepare =
        IdentifierResolveRequest.prepare("email#retail", "private@example.org", NONCE);
    assertNull(missing.prepareIdentifierClaim(BENEFICIARY, prepare, auth()).join());
    absent.assertPost(claimReceiptUri());
    assertOwnerBody(absent.body(), "prepare", false);

    int dispatched = absent.requests;
    assertThrows(IllegalArgumentException.class, () -> missing.resolveIdentifier(prepare, auth()));
    assertThrows(IllegalArgumentException.class,
        () -> missing.issueIdentifierClaimReceipt(BENEFICIARY, prepare, auth()));
    assertThrows(IllegalArgumentException.class,
        () -> IdentifierResolveRequest.prepare("email#retail", "private@example.org", "abcd"));
    assertThrows(IllegalArgumentException.class,
        () -> IdentifierResolveRequest.prepare("  ", "private@example.org", NONCE));
    assertEquals(dispatched, absent.requests);
  }

  @Test
  void claimLookupReturnsEmptyWhenTheReceiptIsUnknown() {
    String hash = repeat("55", 32);
    StubExecutor executor = new StubExecutor(404, "");
    assertFalse(transport(executor).getIdentifierClaimByReceiptHash(hash).join().isPresent());
    executor.assertGet("https://torii.example/v1/identifiers/receipts/" + hash);

    StubExecutor found = new StubExecutor(200, "{\"policy_id\":\"email#retail\",\"opaque_id\":\"opaque:"
        + repeat("11", 32) + "\",\"receipt_hash\":\"" + hash + "\",\"uaid\":\"" + uaid()
        + "\",\"account_id\":\"" + BENEFICIARY + "\",\"verified_at_ms\":42,\"expires_at_ms\":142}");
    IdentifierClaimRecord claim = transport(found).getIdentifierClaimByReceiptHash(hash).join().get();
    assertEquals("email#retail", claim.policyId);
    assertEquals(hash, claim.receiptHash);
    assertEquals(BENEFICIARY, claim.accountId);
    assertEquals(42L, claim.verifiedAtMs);
    assertEquals(Long.valueOf(142L), claim.expiresAtMs);
  }

  @Test
  void ramLfeExecutesAndVerifiesThroughItsRoutes() {
    RamLfeExecuteRequest request = RamLfeExecuteRequest.ownerInput("private@example.org", NONCE);
    String uri = "https://torii.example/v1/ram-lfe/programs/" + PROGRAM + "/execute";

    StubExecutor execute =
        new StubExecutor(200, HttpClientTransportTestSupportKt.ramLfeExecuteResponseJson());
    RamLfeExecuteResponse response =
        transport(execute).executeRamLfeProgram(PROGRAM, request, auth()).join();
    assertEquals(PROGRAM, response.programId);
    assertEquals("signed", response.verificationMode);
    assertTrue(response.receipt.containsKey("payload"));
    execute.assertPost(uri);
    Map<?, ?> sent = execute.body();
    assertEquals(new HashSet<Object>(Arrays.asList("normalized_input", "input_nonce")), sent.keySet());
    assertEquals("private@example.org", sent.get("normalized_input"));
    assertEquals(NONCE, sent.get("input_nonce"));

    StubExecutor absent = new StubExecutor(404, "");
    assertNull(transport(absent).executeRamLfeProgram(PROGRAM, request, auth()).join());
    absent.assertPost(uri);

    Map<String, Object> receipt = new LinkedHashMap<>();
    receipt.put("payload", Collections.singletonMap("program_id", PROGRAM));
    receipt.put("attestation", Collections.singletonMap("kind", "signed"));
    StubExecutor verify =
        new StubExecutor(200, HttpClientTransportTestSupportKt.ramLfeReceiptVerifyResponseJson());
    RamLfeReceiptVerifyResponse verified =
        transport(verify).verifyRamLfeReceipt(receipt, "abcd", auth()).join();
    assertTrue(verified.valid);
    assertEquals(PROGRAM, verified.programId);
    assertEquals(Boolean.TRUE, verified.outputHashMatches);
    verify.assertPost("https://torii.example/v1/ram-lfe/receipts/verify");
    assertEquals(receipt, verify.body().get("receipt"));
    assertEquals("abcd", verify.body().get("output_hex"));
  }

  @Test
  void genuineExecutionVectorVerifiesOnlyUnderItsResolver() {
    RamLfeExecuteResponse response = RamLfeJsonParser.parseExecuteResponse(
        utf8(HttpClientTransportTestSupportKt.ramLfeExecuteResponseJson()));
    String resolver =
        (String) HttpClientTransportTestSupportKt.currentOwnerExecuteFixture().get("resolver_public_key");
    assertTrue(response.verifyResolverSignature(programPolicy(resolver)));
    assertFalse(response.verifyResolverSignature(programPolicy(encodedKey(keypair(0x42)))));
  }

  @Test
  void signedReceiptVerifiesOnlyForItsNetworkPolicyAndResolver() {
    IdentifierResolutionReceipt receipt = signedReceipt(payload(NETWORK, "66"));
    IdentifierPolicySummary policy = identifierPolicy("email#retail", encodedKey(keypair(0x42)));
    assertTrue(IdentifierReceiptVerifier.verifyResolverSignature(receipt, policy, NETWORK));
    assertTrue(receipt.verifyResolverAttestation(policy, NETWORK));

    // Neither the caller's network nor a receipt re-labelled for another network is accepted.
    assertThrows(IllegalArgumentException.class,
        () -> receipt.verifyResolverAttestation(policy, OTHER_NETWORK));
    IdentifierResolutionReceipt relabelled =
        new IdentifierResolutionReceipt(payload(OTHER_NETWORK, "66"), receipt.attestation, null);
    assertThrows(IllegalArgumentException.class,
        () -> relabelled.verifyResolverAttestation(policy, NETWORK));
    assertFalse(relabelled.verifyResolverAttestation(policy, OTHER_NETWORK));

    assertFalse(new IdentifierResolutionReceipt(payload(NETWORK, "68"), receipt.attestation, null)
        .verifyResolverAttestation(policy, NETWORK));
    assertFalse(receipt.verifyResolverAttestation(
        identifierPolicy("email#retail", encodedKey(keypair(0x43))), NETWORK));
    assertThrows(IllegalArgumentException.class, () -> receipt.verifyResolverAttestation(
        identifierPolicy("email#retail", "ed25519:ed0120" + repeat("11", 32)), NETWORK));
    assertThrows(IllegalArgumentException.class, () -> receipt.verifyResolverAttestation(
        identifierPolicy("string#retail", encodedKey(keypair(0x42))), NETWORK));
    for (IdentifierReceiptAttestation attestation : new IdentifierReceiptAttestation[] {
        new IdentifierReceiptAttestation("proof", null, "pipa-r/pasta", "AQID"),
        new IdentifierReceiptAttestation("signed", "abc", null, null)}) {
      assertThrows(IllegalArgumentException.class,
          () -> new IdentifierResolutionReceipt(receipt.payload, attestation, null)
              .verifyResolverAttestation(policy, NETWORK));
    }
  }

  @Test
  void receiptParserRefusesTimestampsOutsideItsRangeAndEveryProof() {
    IdentifierResolutionReceipt receipt = signedReceipt(payload(NETWORK, "66"));
    String signed = "\"kind\":\"signed\",\"signature\":\"" + modelSignature(receipt) + "\"";
    String canonical = receiptJson(receipt.payload, signed);
    assertReceipt(receipt, IdentifierJsonParser.parseResolutionReceipt(utf8(canonical)));
    for (String[] change : new String[][] {
        {"\"executed_at_ms\":42", "\"executed_at_ms\":-1", "execution.executed_at_ms"},
        {"\"executed_at_ms\":42", "\"executed_at_ms\":\"9223372036854775808\"",
            "execution.executed_at_ms"},
        {"\"opened_at_ms\":42", "\"opened_at_ms\":-1", "opening.payload.opened_at_ms"},
        {"\"opened_at_ms\":42,\"expires_at_ms\":142", "\"opened_at_ms\":42,\"expires_at_ms\":-1",
            "opening.payload.expires_at_ms"}}) {
      assertReceiptRefused(change[2], replace(canonical, change[0], change[1]));
    }
    // Torii signs every receipt, so even a well-formed proof is refused.
    String proof = "\"kind\":\"proof\",\"proof_backend\":\"pipa-r/pasta\",\"proof_b64\":\"AQID\"";
    assertReceiptRefused("requires signed HKDF metadata", receiptJson(receipt.payload, proof));
    for (String[] change : new String[][] {
        {"\"pipa-r/pasta\"", "\" pipa-r/pasta\"", "attestation.proof_backend"},
        {"\"pipa-r/pasta\"", "\"pipa-r/pasta \"", "attestation.proof_backend"},
        {"\"AQID\"", "\" AQID\"", "attestation.proof_b64"},
        {"\"AQID\"", "\"AQID \"", "attestation.proof_b64"},
        {"\"AQID\"", "\"@@@\"", "attestation.proof_b64"}}) {
      assertReceiptRefused(
          change[2], receiptJson(receipt.payload, replace(proof, change[0], change[1])));
    }
  }

  @Test
  void responseListsAreCopiedAndCannotBeChanged() {
    IdentifierPolicySummary policy = identifierPolicy("email#retail", CLASSICAL_KEY);
    RamLfeProgramPolicySummary program = programPolicy(CLASSICAL_KEY);
    for (int size = 1; size <= 2; size++) {
      List<IdentifierPolicySummary> policies = new ArrayList<>(Collections.nCopies(size, policy));
      List<RamLfeProgramPolicySummary> programs = new ArrayList<>(Collections.nCopies(size, program));
      List<Long> polynomial = new ArrayList<>(Collections.nCopies(size, 11L));
      IdentifierPolicyListResponse listed = new IdentifierPolicyListResponse(size, policies);
      RamLfeProgramPolicyListResponse listedPrograms =
          new RamLfeProgramPolicyListResponse(size, programs);
      IdentifierBfvPublicParameters.PublicKey key =
          new IdentifierBfvPublicParameters.PublicKey(polynomial, polynomial);
      policies.clear();
      programs.clear();
      polynomial.clear();
      assertEquals(Collections.nCopies(size, policy), listed.items);
      assertEquals(Collections.nCopies(size, program), listedPrograms.items);
      assertEquals(Collections.nCopies(size, 11L), key.b);
      assertEquals(Collections.nCopies(size, 11L), key.a);
      assertThrows(UnsupportedOperationException.class, () -> listed.items.add(policy));
      assertThrows(UnsupportedOperationException.class, () -> listedPrograms.items.add(program));
      assertThrows(UnsupportedOperationException.class, () -> key.b.add(23L));
      assertThrows(UnsupportedOperationException.class, () -> key.a.add(23L));
    }
  }

  @Test
  void normalizationCanonicalizesEveryInputKind() {
    assertEquals("+15551234567",
        IdentifierNormalization.PHONE_E164.normalize(" +1 (555) 123-4567 ", "phone"));
    assertEquals("alice.example@example.com",
        IdentifierNormalization.EMAIL_ADDRESS.normalize(" Alice.Example@Example.COM ", "email"));
    assertEquals("GB82WEST1234",
        IdentifierNormalization.ACCOUNT_NUMBER.normalize(" gb82-west-1234 ", "account"));
    assertEquals("\u0001\u0002", IdentifierNormalization.EXACT.normalize("\u0001\u0002", "input"));
    assertThrows(IllegalArgumentException.class,
        () -> IdentifierNormalization.EXACT.normalize(" \t\n", "input"));
  }

  private static void assertPolicyRefused(
      String path, String canonical, String target, String replacement) {
    String changed = replace(canonical, target, replacement);
    IllegalStateException error = assertThrows(IllegalStateException.class,
        () -> IdentifierJsonParser.parsePolicyList(utf8(changed)), replacement);
    assertTrue(error.getMessage().contains(path), error.getMessage());
  }

  private static void assertReceiptRefused(String reason, String json) {
    RuntimeException error = assertThrows(RuntimeException.class,
        () -> IdentifierJsonParser.parseResolutionReceipt(utf8(json)), json);
    assertTrue(error.getMessage().contains(reason), error.getMessage());
  }

  private static void assertReceipt(
      IdentifierResolutionReceipt expected, IdentifierResolutionReceipt actual) {
    assertEquals(expected.payload.policyId, actual.payload.policyId);
    assertEquals(expected.payload.opaqueId, actual.payload.opaqueId);
    assertEquals(expected.payload.receiptHash, actual.payload.receiptHash);
    assertEquals(expected.payload.uaid, actual.payload.uaid);
    assertEquals(expected.payload.accountId, actual.payload.accountId);
    assertEquals(42L, actual.payload.execution.executedAtMs);
    assertEquals(Long.valueOf(142L), actual.payload.execution.expiresAtMs);
    assertTrue(actual.verifyResolverAttestation(
        identifierPolicy("email#retail", encodedKey(keypair(0x42))), NETWORK));
  }

  private static void assertOwnerBody(Map<?, ?> body, String phase, boolean opening) {
    assertEquals(phase, body.get("phase"));
    assertEquals("email#retail", body.get("policy_id"));
    assertEquals("private@example.org", body.get("normalized_input"));
    assertEquals(NONCE, body.get("input_nonce"));
    assertEquals(opening, body.containsKey("output_opening"));
    assertFalse(body.containsKey("encrypted_input"));
  }

  /** A fixed nonce signs one request, so every call takes its own authentication. */
  private static ToriiCanonicalRequestAuth auth() {
    return HttpClientTransportTestSupportKt.applicationAuth(OWNER);
  }

  /** Torii writes a signature as uppercase hex. */
  private static String modelSignature(IdentifierResolutionReceipt receipt) {
    return receipt.attestation.signature.toUpperCase(Locale.ROOT);
  }

  private static HttpClientTransport transport(StubExecutor executor) {
    return new HttpClientTransport(executor, ClientConfig.builder()
        .setBaseUri(URI.create("https://torii.example"))
        .setLocalSigningContext(new LocalSigningContext(NETWORK))
        .build());
  }

  private static String claimReceiptUri() {
    try {
      return "https://torii.example/v1/accounts/" + URLEncoder.encode(BENEFICIARY, "UTF-8")
          + "/identifiers/claim-receipt";
    } catch (java.io.UnsupportedEncodingException impossible) {
      throw new IllegalStateException(impossible);
    }
  }

  private static IdentifierResolutionPayload payload(NetworkId network, String outputByte) {
    RamLfeOutputOpening opening = new RamLfeOutputOpening(
        new RamLfeOutputOpeningPayload(PROGRAM, repeat("11", 32), repeat("23", 32),
            repeat("33", 32), repeat("45", 32), repeat("55", 32), 42L, 142L),
        repeat("aa", 4627));
    IdentifierResolutionExecutionPayload execution = new IdentifierResolutionExecutionPayload(
        PROGRAM, repeat("45", 32), BACKEND, "signed", repeat("55", 32),
        repeat(outputByte, 31) + "67", repeat("77", 32), repeat("89", 32), repeat("99", 32),
        repeat("ab", 32), 42L, 142L);
    return new IdentifierResolutionPayload(network, "email#retail", execution, opening,
        "opaque:" + repeat("11", 32), repeat("23", 32), uaid(), BENEFICIARY);
  }

  /** Signs the published statement: its domain, a NUL and the canonical payload bytes. */
  private static IdentifierResolutionReceipt signedReceipt(IdentifierResolutionPayload payload) {
    ByteArrayOutputStream message = new ByteArrayOutputStream();
    byte[] domain = "iroha.identifier.resolution.v1\0".getBytes(StandardCharsets.US_ASCII);
    message.write(domain, 0, domain.length);
    byte[] encoded = IdentifierReceiptCanonicalEncoder.encodePayload(payload);
    message.write(encoded, 0, encoded.length);
    byte[] signature = NativeSignerBridge.signDetached(
        SigningAlgorithm.ML_DSA_87, keypair(0x42).getFirst(), message.toByteArray());
    return new IdentifierResolutionReceipt(
        payload, new IdentifierReceiptAttestation("signed", hex(signature), null, null), null);
  }

  private static Pair<byte[], byte[]> keypair(int seed) {
    byte[] bytes = new byte[32];
    Arrays.fill(bytes, (byte) seed);
    return NativeSignerBridge.keypairFromSeed(SigningAlgorithm.ML_DSA_87, bytes);
  }

  private static String encodedKey(Pair<byte[], byte[]> pair) {
    return PublicKeyCodecKt.encodePublicKeyMultihash(0x10, pair.getSecond());
  }

  private static IdentifierPolicySummary identifierPolicy(String policyId, String resolver) {
    return new IdentifierPolicySummary(policyId, PROGRAM, "owner", true,
        IdentifierNormalization.EMAIL_ADDRESS, resolver, BACKEND, null, null, null, null, resolver);
  }

  private static RamLfeProgramPolicySummary programPolicy(String resolver) {
    return new RamLfeProgramPolicySummary(PROGRAM, "owner", true, resolver, BACKEND, "signed",
        null, null, null, null, resolver);
  }

  private static String receiptJson(IdentifierResolutionPayload payload, String attestation) {
    IdentifierResolutionExecutionPayload execution = payload.execution;
    RamLfeOutputOpeningPayload opened = payload.opening.payload;
    return "{\"payload\":{\"network_id\":\"" + hex(payload.networkId.bytes())
        + "\",\"policy_id\":\"" + payload.policyId
        + "\",\"execution\":{\"program_id\":\"" + execution.programId
        + "\",\"program_digest\":\"" + execution.programDigest
        + "\",\"backend\":\"" + execution.backend
        + "\",\"verification_mode\":\"" + execution.verificationMode
        + "\",\"input_ciphertext_hash\":\"" + execution.inputCiphertextHash
        + "\",\"output_ciphertext_hash\":\"" + execution.outputCiphertextHash
        + "\",\"parameter_digest\":\"" + execution.parameterDigest
        + "\",\"evaluation_key_digest\":\"" + execution.evaluationKeyDigest
        + "\",\"output_hash\":\"" + execution.outputHash
        + "\",\"associated_data_hash\":\"" + execution.associatedDataHash
        + "\",\"executed_at_ms\":42,\"expires_at_ms\":142}"
        + ",\"opening\":{\"payload\":{\"program_id\":\"" + opened.programId
        + "\",\"input_ciphertext_hash\":\"" + opened.inputCiphertextHash
        + "\",\"output_ciphertext_hash\":\"" + opened.outputCiphertextHash
        + "\",\"parameter_digest\":\"" + opened.parameterDigest
        + "\",\"evaluation_key_digest\":\"" + opened.evaluationKeyDigest
        + "\",\"opened_output_hash\":\"" + opened.openedOutputHash
        + "\",\"opened_at_ms\":42,\"expires_at_ms\":142}"
        + ",\"signature\":\"" + payload.opening.signature
        + "\"},\"opaque_id\":\"" + payload.opaqueId
        + "\",\"receipt_hash\":\"" + payload.receiptHash
        + "\",\"uaid\":\"" + payload.uaid
        + "\",\"account_id\":\"" + payload.accountId
        + "\"},\"attestation\":{" + attestation + "}}";
  }

  private static String identifierPoliciesJson() {
    return "{\"total\":1,\"items\":[{\"policy_id\":\"phone#retail\",\"program_id\":\"" + PROGRAM
        + "\",\"owner\":\"" + BENEFICIARY + "\",\"active\":true,\"normalization\":\"phone_e164\","
        + "\"resolver_public_key\":\"" + CLASSICAL_KEY + "\","
        + "\"output_opening_public_key\":\"" + CLASSICAL_KEY + "\","
        + "\"backend\":\"bfv-affine-v1\"," + bfvJson(",\"norito_length_encoding\":\"u64-v1\"")
        + ",\"note\":\"retail phone policy\"}]}";
  }

  private static String programPoliciesJson() {
    return "{\"total\":1,\"items\":[{\"program_id\":\"" + PROGRAM + "\",\"owner\":\"" + BENEFICIARY
        + "\",\"active\":true,\"resolver_public_key\":\"" + CLASSICAL_KEY + "\","
        + "\"output_opening_public_key\":\"" + CLASSICAL_KEY + "\","
        + "\"backend\":\"bfv-programmed-v1\",\"verification_mode\":\"signed\"," + bfvJson("")
        + ",\"note\":\"retail programmed policy\"}]}";
  }

  private static String bfvJson(String encoding) {
    return "\"input_encryption\":\"bfv-v1\",\"input_encryption_public_parameters\":\"ABCD\","
        + "\"input_encryption_public_parameters_decoded\":{\"parameters\":{\"polynomial_degree\":64,"
        + "\"plaintext_modulus\":257,\"ciphertext_modulus\":1099511627776,"
        + "\"decomposition_base_log\":12},\"public_key\":{\"b\":[1,2,3],\"a\":[4,5,6]},"
        + "\"max_input_bytes\":32" + encoding + "},"
        + "\"proof_verifier\":{\"proof_backend\":\"pipa-r/pasta\","
        + "\"circuit_id\":\"identifier-ram-lfe-v1\",\"public_inputs_schema_hash\":\""
        + repeat("66", 32) + "\",\"verifying_key_bytes_b64\":\"AQID\"}";
  }

  private static String account(int seed) {
    try {
      return AccountAddress.fromAccount(TestEd25519Keys.publicKey(seed), "ed25519")
          .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT);
    } catch (org.hyperledger.iroha.sdk.address.AccountAddressException error) {
      throw new IllegalStateException(error);
    }
  }

  private static String uaid() {
    return "uaid:" + repeat("35", 32);
  }

  private static String replace(String text, String target, String replacement) {
    int start = text.indexOf(target);
    assertNotEquals(-1, start, target);
    return text.substring(0, start) + replacement + text.substring(start + target.length());
  }

  private static byte[] utf8(String text) {
    return text.getBytes(StandardCharsets.UTF_8);
  }

  private static String hex(byte[] bytes) {
    StringBuilder text = new StringBuilder(bytes.length * 2);
    for (byte value : bytes) {
      text.append(String.format("%02x", value & 0xFF));
    }
    return text.toString();
  }

  private static String repeat(String text, int count) {
    return String.join("", Collections.nCopies(count, text));
  }

  private static final class StubExecutor implements HttpTransportExecutor {
    private final int status;
    private final byte[] response;
    private TransportRequest last;
    private int requests;

    StubExecutor(int status, String response) {
      this.status = status;
      this.response = utf8(response);
    }

    @Override
    public CompletableFuture<TransportResponse> execute(TransportRequest request) {
      last = request;
      requests++;
      return CompletableFuture.completedFuture(new TransportResponse(
          status, response, "", Collections.<String, List<String>>emptyMap(), request.uri, false));
    }

    @Override
    public void close() {}

    Map<?, ?> body() {
      return (Map<?, ?>) JsonParser.parse(new String(last.getBody(), StandardCharsets.UTF_8));
    }

    void assertGet(String uri) {
      assertEquals("GET", last.method);
      assertEquals(uri, last.uri.toString());
      assertTrue(last.getHeaders().get("Accept").contains("application/json"));
    }

    void assertPost(String uri) {
      assertEquals("POST", last.method);
      assertEquals(uri, last.uri.toString());
      assertTrue(last.getHeaders().get("Content-Type").contains("application/json"));
      assertEquals(RequestReplayPolicy.ONE_SHOT, last.replayPolicy);
    }

    void assertAccount(String account) {
      assertEquals(1, last.getHeaders().get(CanonicalRequestSigner.HEADER_ACCOUNT).size());
      assertEquals(canonicalHex(account),
          last.getHeaders().get(CanonicalRequestSigner.HEADER_ACCOUNT).get(0));
      assertEquals(1, last.getHeaders().get(CanonicalRequestSigner.HEADER_SIGNATURE).size());
    }

    private static String canonicalHex(String account) {
      try {
        return AccountAddress.parseEncoded(account, null).canonicalHex();
      } catch (org.hyperledger.iroha.sdk.address.AccountAddressException error) {
        throw new IllegalStateException(error);
      }
    }
  }
}
